//! Explicit read-only organization setup and hosted model selection.
use crate::{BasetenProvider, http_error, invalid, invalid_untyped, upstream, valid_model};
use anyhow::{Result, ensure};
use magicmtn_sdk::{
    BoxFuture, InferenceDeployment, InferenceDeploymentRef, InferenceDeploymentState,
    plugin::{CredentialSpec, CredentialValues},
    provider_setup::{ConfigurationOption, ConfiguredConnection, ProviderSetup, SetupSpec},
};
use reqwest::Method;
use std::{collections::BTreeMap, time::Duration};

fn valid_organization(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

pub fn setup_spec() -> SetupSpec {
    SetupSpec {
        options: [(
            "organization_id".into(),
            ConfigurationOption {
                description:
                    "Expected Baseten organization ID; discovered from the API key when omitted"
                        .into(),
                default: None,
            },
        )]
        .into(),
    }
}

impl BasetenProvider {
    pub fn credential_spec() -> CredentialSpec {
        CredentialSpec {
            fields: vec!["BASETEN_API_KEY".into()],
        }
    }

    /// Broker startup ignores ambient keys and accepts only the admitted bundle.
    pub fn from_credential(values: CredentialValues) -> Result<Self> {
        Self::credential_spec().check_values(&values)?;
        Self::new(values.0.get("BASETEN_API_KEY").cloned())?
            .with_organization(std::env::var("MAGICMTN_BASETEN_ORGANIZATION_ID").ok())
    }

    pub fn with_organization(mut self, organization: Option<String>) -> Result<Self> {
        ensure!(
            organization.as_deref().is_none_or(valid_organization),
            "invalid Baseten organization ID"
        );
        ensure!(
            self.organization_id
                .as_ref()
                .is_none_or(|current| Some(current) == organization.as_ref()),
            "configured Baseten organization cannot be replaced"
        );
        self.organization_id = organization;
        Ok(self)
    }

    pub async fn verify_account(&self) -> Result<String> {
        let (status, body, headers) = self
            .send(
                Method::GET,
                self.management_root.join("v1/organizations/me")?,
                None,
                Duration::from_secs(30),
            )
            .await?;
        if !status.is_success() {
            return Err(http_error(status, &headers));
        }
        let account = body["org_id"]
            .as_str()
            .filter(|value| valid_organization(value))
            .ok_or_else(|| upstream("Baseten returned an invalid organization identity"))?;
        if self
            .organization_id
            .as_deref()
            .is_some_and(|expected| expected != account)
        {
            return Err(upstream("Baseten organization identity changed"));
        }
        Ok(account.into())
    }

    pub(crate) fn hosted_reference<'a>(
        &self,
        resource: &'a InferenceDeploymentRef,
    ) -> Result<(&'a str, &'a str)> {
        let rest = resource
            .provider_id
            .strip_prefix("model-apis/")
            .ok_or_else(|| invalid("invalid Baseten hosted selection reference"))?;
        let (organization, model) = rest
            .split_once("/models/")
            .ok_or_else(|| invalid("invalid Baseten hosted selection reference"))?;
        ensure!(
            valid_organization(organization) && valid_model(model),
            "invalid Baseten hosted selection reference"
        );
        Ok((organization, model))
    }

    pub(crate) async fn hosted_selection(
        &self,
        model: &str,
        expected: Option<&str>,
        inspect: bool,
    ) -> Result<InferenceDeployment> {
        ensure!(
            valid_model(model)
                && !model.starts_with("models/")
                && !model.starts_with("model-resources/"),
            "invalid Baseten hosted model"
        );
        let organization = self.verify_account().await?;
        ensure!(
            expected.is_none_or(|value| value == organization),
            "Baseten hosted selection belongs to another organization"
        );
        if inspect {
            let mut url = self.management_root.join("v1/model_apis/")?;
            url.path_segments_mut()
                .map_err(|_| invalid("invalid Baseten management URL"))?
                .pop_if_empty()
                .push(model);
            let (status, body, headers) = self
                .send(Method::GET, url, None, Duration::from_secs(30))
                .await?;
            if !status.is_success() {
                return Err(http_error(status, &headers));
            }
            let authorized = match body.get("team_details") {
                Some(details) => details.as_array().is_some_and(|teams| {
                    !teams.is_empty()
                        && teams
                            .iter()
                            .all(|team| team["team_id"].as_str().is_some_and(valid_organization))
                }),
                None => body["org_details"].is_object(),
            };
            if body["name"].as_str() != Some(model) || !authorized {
                return Err(upstream(
                    "Baseten hosted model is unavailable to this connection",
                ));
            }
        }
        Ok(InferenceDeployment {
            resource: InferenceDeploymentRef {
                provider_id: format!("model-apis/{organization}/models/{model}"),
            },
            model: Some(model.into()),
            inference_model: model.into(),
            state: InferenceDeploymentState::Ready,
            ready_replicas: None,
        })
    }
}

impl ProviderSetup for BasetenProvider {
    fn configure<'a>(
        &'a self,
        options: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, ConfiguredConnection> {
        Box::pin(async move {
            let configure = async {
                setup_spec().validate_options(options)?;
                let mut provider = self.clone();
                if let Some(organization) = options.get("organization_id") {
                    provider = provider.with_organization(Some(organization.clone()))?;
                }
                let account = provider.verify_account().await?;
                let connection = ConfiguredConnection {
                    account: account.clone(),
                    configuration: [("MAGICMTN_BASETEN_ORGANIZATION_ID".into(), account)].into(),
                };
                connection.validate()?;
                Ok(connection)
            };
            configure.await.map_err(invalid_untyped)
        })
    }
    fn verify(&self) -> BoxFuture<'_, String> {
        Box::pin(self.verify_account())
    }
}
