//! Dedicated provisioning through Baseten's management API.
use crate::{BasetenProvider, Dedicated, http_error, upstream, valid_id, valid_model};
use anyhow::{Context, Result, ensure};
use magicmtn_sdk::{
    InferenceDeployment, InferenceDeploymentRef, InferenceDeploymentSpec, InferenceDeploymentState,
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Configuration {
    BisLlm {
        resources: Value,
        llm_config: Value,
        #[serde(default)]
        weights: Vec<Value>,
        #[serde(default)]
        autoscaling_settings: Autoscaling,
        region: Option<String>,
        team_id: Option<String>,
        llm_version: Option<String>,
        additional_autoscaling_config: Option<Value>,
    },
    LibraryListing {
        lab_display_name: String,
        user_defined_listing_id: String,
        team_id: Option<String>,
    },
}

fn one() -> u32 {
    1
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Autoscaling {
    #[serde(default = "one")]
    min_replica: u32,
    #[serde(default = "one")]
    max_replica: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    autoscaling_window: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scale_down_delay: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    concurrency_target: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_utilization_percentage: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_in_flight_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_scale_down_rate: Option<u32>,
}
impl Default for Autoscaling {
    fn default() -> Self {
        Self {
            min_replica: 1,
            max_replica: 1,
            autoscaling_window: None,
            scale_down_delay: None,
            concurrency_target: None,
            target_utilization_percentage: None,
            target_in_flight_tokens: None,
            max_scale_down_rate: None,
        }
    }
}
impl Autoscaling {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.max_replica > 0 && self.min_replica <= self.max_replica,
            "replica bounds require 0 <= min_replica <= max_replica and max_replica > 0"
        );
        ensure!(
            self.autoscaling_window.is_none_or(|n| n > 0)
                && self.concurrency_target.is_none_or(|n| n > 0)
                && self.target_in_flight_tokens.is_none_or(|n| n > 0)
                && self
                    .target_utilization_percentage
                    .is_none_or(|n| (1..=100).contains(&n))
                && self
                    .max_scale_down_rate
                    .is_none_or(|n| (1..=50).contains(&n)),
            "invalid autoscaling settings"
        );
        Ok(())
    }
}

fn nonempty(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}
fn endpoint(team: Option<&str>, suffix: &str) -> Result<String> {
    if let Some(team) = team {
        ensure!(valid_id(team), "invalid Baseten team ID");
        Ok(format!("v1/teams/{team}/{suffix}"))
    } else {
        Ok(format!("v1/{suffix}"))
    }
}

impl BasetenProvider {
    pub(crate) async fn create_inner(
        &self,
        spec: &InferenceDeploymentSpec,
    ) -> Result<InferenceDeployment> {
        ensure!(
            nonempty(&spec.name),
            "deployment name must be nonempty text without control characters"
        );
        ensure!(
            valid_model(&spec.model),
            "model must be the served model name"
        );
        ensure!(
            serde_json::to_vec(&spec.configuration)?.len() <= crate::MAX_CONFIGURATION_BYTES,
            "deployment configuration exceeds the size limit"
        );
        if spec.configuration == json!({"kind":"hosted"})
            || (spec.configuration == json!({}) && spec.model == "zai-org/GLM-5.3-Flash")
        {
            return self.hosted_selection(&spec.model, None, true).await;
        }
        let config: Configuration = serde_json::from_value(spec.configuration.clone())
            .context("invalid Baseten provisioning configuration")?;
        let (path, body, bis_llm) = match config {
            Configuration::BisLlm {
                resources,
                mut llm_config,
                weights,
                autoscaling_settings,
                region,
                team_id,
                llm_version,
                additional_autoscaling_config,
            } => {
                ensure!(
                    resources.as_object().is_some_and(|o| !o.is_empty()),
                    "resources must be a nonempty object specifying hardware"
                );
                let engine = llm_config
                    .as_object_mut()
                    .context("llm_config must be an object")?;
                ensure!(
                    matches!(
                        engine.get("engine_backend").and_then(Value::as_str),
                        Some("vllm" | "trtllm")
                    ) || engine
                        .get("gpuTRTImage")
                        .and_then(Value::as_str)
                        .is_some_and(nonempty),
                    "llm_config requires engine_backend (vllm or trtllm) or gpuTRTImage"
                );
                for key in ["checkpoint_name", "model_name"] {
                    ensure!(
                        engine
                            .get(key)
                            .and_then(Value::as_str)
                            .is_some_and(nonempty),
                        "llm_config requires checkpoint_name and model_name"
                    );
                }
                ensure!(
                    engine
                        .get("served_model_name")
                        .is_none_or(|v| v == &spec.model),
                    "served_model_name must match spec.model"
                );
                engine.insert("served_model_name".into(), json!(spec.model));
                for weight in &weights {
                    ensure!(
                        weight.is_object()
                            && weight["source"].as_str().is_some_and(nonempty)
                            && weight["mount_location"]
                                .as_str()
                                .is_some_and(|s| s.starts_with('/') && nonempty(s)),
                        "weights require source and an absolute mount_location"
                    );
                }
                autoscaling_settings.validate()?;
                ensure!(
                    region.as_deref().is_none_or(nonempty)
                        && llm_version.as_deref().is_none_or(nonempty),
                    "invalid region or llm_version"
                );
                ensure!(
                    additional_autoscaling_config
                        .as_ref()
                        .is_none_or(Value::is_object),
                    "additional_autoscaling_config must be an object"
                );
                let path = endpoint(team_id.as_deref(), "llm_models")?;
                let mut body = json!({"name":spec.name,"resources":resources,"llm_config":llm_config,
                    "weights":weights,"autoscaling_settings":autoscaling_settings});
                if let Some(region) = region {
                    body["region"] = json!(region);
                }
                if let Some(version) = llm_version {
                    body["llm_version"] = json!(version);
                }
                if let Some(config) = additional_autoscaling_config {
                    body["additional_autoscaling_config"] = config;
                }
                (path, body, true)
            }
            Configuration::LibraryListing {
                lab_display_name,
                user_defined_listing_id,
                team_id,
            } => {
                ensure!(
                    nonempty(&lab_display_name) && nonempty(&user_defined_listing_id),
                    "library listing requires a publisher and listing ID"
                );
                (
                    endpoint(team_id.as_deref(), "models")?,
                    json!({"source":{
                    "kind":"library_listing", "lab_display_name":lab_display_name,
                    "user_defined_listing_id":user_defined_listing_id, "deployed_model_name":spec.name}}),
                    false,
                )
            }
        };
        // A single mutation, never retried. Creation can immediately provision
        // billable capacity. A caller-chosen name supports manual reconciliation.
        let (status, response, headers) = self
            .send(
                Method::POST,
                self.management_root.join(&path)?,
                Some(body),
                Duration::from_secs(60),
            )
            .await?;
        if !status.is_success() {
            return Err(http_error(status, &headers));
        }
        let model_id = if bis_llm {
            response["model_id"].as_str()
        } else {
            response["model"]["id"].as_str()
        };
        let deployment_id = if bis_llm {
            response["version_id"].as_str()
        } else {
            response["deployment"]["id"].as_str()
        };
        let (Some(model_id), Some(deployment_id)) = (model_id, deployment_id) else {
            return Err(upstream(
                "Baseten creation returned no valid resource identity; the outcome may be unknown; reconcile the chosen model name before retrying",
            ));
        };
        if !valid_id(model_id)
            || !valid_id(deployment_id)
            || (!bis_llm && response["deployment"]["model_id"].as_str() != Some(model_id))
        {
            return Err(upstream(
                "Baseten creation returned an invalid resource identity; the outcome may be unknown; reconcile the chosen model name before retrying",
            ));
        }
        let resource = InferenceDeploymentRef {
            provider_id: format!(
                "model-resources/{model_id}/deployments/{deployment_id}/served-model/{}",
                spec.model
            ),
        };
        Dedicated::parse(&resource.provider_id)?;
        Ok(InferenceDeployment {
            inference_model: resource.provider_id.clone(),
            resource,
            model: Some(spec.model.clone()),
            state: InferenceDeploymentState::Creating,
            ready_replicas: None,
        })
    }
}
