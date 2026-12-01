//! Read authorized Model APIs and existing LLM deployment configurations.
use crate::{BasetenProvider, http_error, upstream, valid_model};
use anyhow::Result;
use magicmtn_sdk::plugin::{DiscoveredModel, InferenceModel};
use reqwest::Method;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use url::Url;

impl BasetenProvider {
    async fn catalog_get(&self, url: Url) -> Result<Value> {
        let (status, body, headers) = self
            .send(Method::GET, url, None, Duration::from_secs(15))
            .await?;
        if !status.is_success() {
            return Err(http_error(status, &headers));
        }
        Ok(body)
    }

    pub(crate) async fn discover_models(&self) -> Result<Vec<DiscoveredModel>> {
        self.verify_account().await?;
        let mut models = BTreeMap::new();
        let mut cursor: Option<String> = None;
        let mut seen = BTreeSet::new();
        loop {
            let mut url = self.management_root.join("v1/model_apis")?;
            url.query_pairs_mut().append_pair("limit", "100");
            if let Some(cursor) = &cursor {
                url.query_pairs_mut().append_pair("cursor", cursor);
            }
            let page = self.catalog_get(url).await?;
            for entry in array(&page, "items")? {
                let authorized = match entry.get("team_details") {
                    Some(details) => {
                        let teams = details.as_array().ok_or_else(|| {
                            upstream("Baseten returned invalid model access metadata")
                        })?;
                        if teams
                            .iter()
                            .any(|team| resource_id(&team["team_id"]).is_err())
                        {
                            return Err(upstream("Baseten returned invalid model access metadata"));
                        }
                        !teams.is_empty()
                    }
                    None => entry["org_details"].is_object(),
                };
                if !authorized {
                    continue;
                }
                let id = entry["name"]
                    .as_str()
                    .filter(|id| {
                        valid_model(id)
                            && !id.starts_with("models/")
                            && !id.starts_with("model-resources/")
                    })
                    .ok_or_else(|| upstream("Baseten returned an invalid Model API identity"))?;
                // Invoke only through the configured hosted origin, never a URL
                // supplied by catalog data.
                if let Some(origin) = entry["invoke_url"].as_str()
                    && Url::parse(origin)
                        .ok()
                        .is_none_or(|url| url.origin() != self.hosted_root.origin())
                {
                    continue;
                }
                insert(&mut models, id.into(), entry)?;
            }
            match page["pagination"]["has_more"].as_bool() {
                Some(false) => break,
                Some(true) => {
                    let token = page["pagination"]["cursor"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 4096)
                        .ok_or_else(|| upstream("Baseten returned invalid catalog pagination"))?;
                    if seen.len() >= 32 || !seen.insert(token.to_owned()) {
                        return Err(upstream("Baseten catalog pagination exceeded its bounds"));
                    }
                    cursor = Some(token.to_owned());
                }
                None => return Err(upstream("Baseten returned invalid catalog pagination")),
            }
        }
        // Read deployment configuration through management APIs. Discovery never
        // sends a request to a serving container or wakes scaled-to-zero compute.
        let (status, inventory, headers) = self
            .send(
                Method::GET,
                self.management_root.join("v1/models")?,
                None,
                Duration::from_secs(15),
            )
            .await?;
        // An inference-only key can list its authorized Model APIs without
        // permission to enumerate dedicated workspace resources.
        if status == reqwest::StatusCode::FORBIDDEN {
            return Ok(models.into_values().collect());
        }
        if !status.is_success() {
            return Err(http_error(status, &headers));
        }
        let inventory = array(&inventory, "models")?;
        if inventory.len() > 64 {
            return Err(upstream("Baseten deployment catalog exceeds its bounds"));
        }
        let mut inspected = 0;
        for model in inventory {
            let id = resource_id(&model["id"])?;
            let deployments = self
                .catalog_get(
                    self.management_root
                        .join(&format!("v1/models/{id}/deployments"))?,
                )
                .await?;
            for deployment in array(&deployments, "deployments")? {
                if !matches!(
                    deployment["status"].as_str(),
                    Some("ACTIVE" | "SCALED_TO_ZERO")
                ) {
                    continue;
                }
                inspected += 1;
                if inspected > 64 {
                    return Err(upstream("Baseten deployment catalog exceeds its bounds"));
                }
                let deployment_id = resource_id(&deployment["id"])?;
                let mut url = self.management_root.join(&format!(
                    "v1/models/{id}/deployments/{deployment_id}/config"
                ))?;
                url.query_pairs_mut().append_pair("output_format", "json");
                let response = self.catalog_get(url).await?;
                let config = &response["config"];
                if !config.is_object() {
                    return Err(upstream(
                        "Baseten returned invalid deployment configuration",
                    ));
                }
                let bis = &config["bis_llm"]["config"];
                let trt = &config["trt_llm"];
                let served = bis
                    .get("served_model_name")
                    .or_else(|| bis.get("model_name"))
                    .or_else(|| trt["runtime"].get("served_model_name"));
                let Some(served_id) = served.and_then(Value::as_str) else {
                    continue;
                };
                if !valid_model(served_id) {
                    return Err(upstream(
                        "Baseten returned an invalid served model identity",
                    ));
                }
                let context = bis["engine_config"]
                    .get("max_model_len")
                    .or_else(|| bis["engine_config"].get("max_seq_len"))
                    .or_else(|| trt["build"].get("max_seq_len"));
                let mut metadata = serde_json::json!({"display_name": format!("{} ({deployment_id})", model["name"].as_str().unwrap_or(served_id))});
                if let Some(context) = context {
                    metadata["context_length"] = context.clone();
                }
                insert(
                    &mut models,
                    format!("models/{id}/deployments/{deployment_id}/served-model/{served_id}"),
                    &metadata,
                )?;
            }
        }
        Ok(models.into_values().collect())
    }
}

fn array<'a>(body: &'a Value, key: &str) -> Result<&'a Vec<Value>> {
    body[key]
        .as_array()
        .filter(|items| items.len() <= 4096)
        .ok_or_else(|| upstream("Baseten returned an invalid model catalog"))
}

fn resource_id(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
        .ok_or_else(|| upstream("Baseten returned an invalid resource identity"))
}

fn insert(models: &mut BTreeMap<String, DiscoveredModel>, id: String, entry: &Value) -> Result<()> {
    if entry["capabilities"]["tools"] == false || entry["capabilities"]["function_calling"] == false
    {
        return Ok(());
    }
    let context = limit(
        entry
            .get("context_length")
            .or_else(|| entry.get("max_model_len")),
        4096,
    )?;
    let output = limit(entry.get("max_output_tokens"), 1024)?.min(context);
    let name = entry["display_name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&id);
    let value = DiscoveredModel {
        model: InferenceModel {
            id: id.clone(),
            name: name.into(),
            context_window: context,
            max_tokens: output,
        },
        deployment_required: false,
    };
    if models.len() >= 4096 || models.insert(id, value).is_some() {
        return Err(upstream(
            "Baseten model catalog exceeds bounds or contains duplicates",
        ));
    }
    Ok(())
}

fn limit(value: Option<&Value>, fallback: u32) -> Result<u32> {
    match value.filter(|v| !v.is_null()) {
        None => Ok(fallback),
        Some(value) => value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| upstream("Baseten returned invalid model limits")),
    }
}
