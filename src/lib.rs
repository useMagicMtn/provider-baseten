//! Baseten inference and explicit lifecycle management for dedicated deployments.
use anyhow::{Result, ensure};
use magicmtn_sdk::plugin::{
    Capabilities, ErrorCode, InferenceDeploymentOperation, ProviderDiagnostics, ProviderError,
    ProviderFailure,
};
use reqwest::{Client, Method, StatusCode, header::HeaderValue};
use serde_json::Value;
use std::{net::IpAddr, time::Duration};
use url::{Host, Url};

mod deployments;
mod inference;
mod provisioning;
mod setup;
pub use setup::setup_spec;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub fn capabilities() -> Capabilities {
    use InferenceDeploymentOperation::*;
    let mut capabilities = Capabilities::inference(vec!["chat".into()])
        .with_inference_deployments(vec![Create, Start, Status, Stop, Delete]);
    capabilities.setup = Some(setup_spec());
    capabilities.inference_models = vec![magicmtn_sdk::plugin::InferenceModel {
        id: "zai-org/GLM-5.3-Flash".into(),
        name: "GLM-5.3 Flash".into(),
        context_window: 1_000_000,
        max_tokens: 32_768,
    }];
    capabilities
}

#[derive(Clone)]
pub struct BasetenProvider {
    client: Client,
    authorization: Option<HeaderValue>,
    organization_id: Option<String>,
    // Alternative roots are restricted to the explicitly constructed library
    // client. The executable never accepts endpoint URLs from model settings.
    management_root: Url,
    hosted_root: Url,
    dedicated_test_root: Option<Url>,
}

impl BasetenProvider {
    /// Discovery is offline and credential-free. Operations require the key.
    pub fn from_env() -> Result<Self> {
        Self::new(std::env::var("BASETEN_API_KEY").ok())?
            .with_organization(std::env::var("MAGICMTN_BASETEN_ORGANIZATION_ID").ok())
    }

    pub fn new(api_key: Option<String>) -> Result<Self> {
        Self::with_roots(
            api_key,
            Url::parse("https://api.baseten.co/")?,
            Url::parse("https://inference.baseten.co/")?,
            None,
        )
    }

    /// Roots are for explicit library embedding/testing, never model input.
    /// Dedicated routing normally constructs model-<id>.api.baseten.co.
    pub fn with_roots(
        api_key: Option<String>,
        management_root: Url,
        hosted_root: Url,
        dedicated_test_root: Option<Url>,
    ) -> Result<Self> {
        for root in [&management_root, &hosted_root]
            .into_iter()
            .chain(dedicated_test_root.iter())
        {
            validate_root(root)?;
        }
        let authorization = api_key
            .map(|key| {
                ensure!(!key.trim().is_empty(), "empty Baseten API key");
                let mut header = HeaderValue::from_str(&format!("Bearer {key}"))
                    .map_err(|_| anyhow::anyhow!("invalid Baseten API key"))?;
                header.set_sensitive(true);
                Ok::<_, anyhow::Error>(header)
            })
            .transpose()?;
        Ok(Self {
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .build()?,
            authorization,
            organization_id: None,
            management_root,
            hosted_root,
            dedicated_test_root,
        })
    }

    async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<Value>,
        timeout: Duration,
    ) -> Result<(StatusCode, Value, reqwest::header::HeaderMap)> {
        let authorization = self
            .authorization
            .as_ref()
            .ok_or_else(|| invalid("set BASETEN_API_KEY on the provider host"))?;
        let mut request = self
            .client
            .request(method, url)
            .header("Authorization", authorization.clone())
            .timeout(timeout);
        if let Some(body) = body {
            request = request.json(&body);
        }
        // No automatic replay, including mutations, 429s, and cold-start errors.
        let mut response = request.send().await.map_err(|_| upstream(
            "Baseten request failed; outcome may be unknown. Inspect deployment status before retrying"))?;
        let status = response.status();
        let headers = response.headers().clone();
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| upstream("Baseten response interrupted; outcome may be unknown"))?
        {
            ensure_upstream(
                bytes.len().saturating_add(chunk.len()) <= MAX_RESPONSE_BYTES,
                "Baseten response exceeded the size limit; outcome may be unknown",
            )?;
            bytes.extend_from_slice(&chunk);
        }
        // Upstream error bodies can echo credentials and prompts; never expose them.
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            match serde_json::from_slice(&bytes) {
                Ok(body) => body,
                Err(_) if !status.is_success() => Value::Null,
                Err(_) => {
                    return Err(upstream(
                        "invalid Baseten response JSON; outcome may be unknown",
                    ));
                }
            }
        };
        Ok((status, body, headers))
    }

    async fn inference_post(&self, target: &Target, body: Value) -> Result<Value> {
        let url = match target {
            Target::Hosted(_) => self.hosted_root.join("v1/chat/completions")?,
            Target::Dedicated(deployment) => {
                let root = match &self.dedicated_test_root {
                    Some(root) => root.clone(),
                    None => Url::parse(&format!(
                        "https://model-{}.api.baseten.co/",
                        deployment.model_id
                    ))?,
                };
                root.join(&format!(
                    "deployment/{}/sync/v1/chat/completions",
                    deployment.deployment_id
                ))?
            }
        };
        let (status, response, headers) = self
            .send(Method::POST, url, Some(body), Duration::from_secs(120))
            .await?;
        if status.is_success() {
            Ok(response)
        } else {
            Err(http_error(status, &headers))
        }
    }
}

fn validate_root(root: &Url) -> Result<()> {
    let loopback = match root.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        _ => false,
    };
    ensure!(
        root.scheme() == "https" || (root.scheme() == "http" && loopback),
        "Baseten API requires HTTPS or loopback HTTP"
    );
    ensure!(
        root.host().is_some()
            && root.path() == "/"
            && root.username().is_empty()
            && root.password().is_none()
            && root.query().is_none()
            && root.fragment().is_none(),
        "API root must contain only scheme, host, and optional port"
    );
    Ok(())
}

// IDs used in hostnames are stricter than arbitrary model slugs.
fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 63 && value.bytes().all(|b| b.is_ascii_alphanumeric())
}
fn valid_model(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

#[derive(Debug)]
struct Dedicated {
    model_id: String,
    deployment_id: String,
    served_model: String,
    /// Explicit model-level lifecycle scope returned by creation. Existing
    /// `models/` references retain deployment-only deletion semantics.
    delete_model: bool,
}
impl Dedicated {
    fn parse(value: &str) -> Result<Self> {
        let parts: Vec<_> = value.splitn(6, '/').collect();
        ensure!(
            parts.len() == 6
                && matches!(parts[0], "models" | "model-resources")
                && valid_id(parts[1])
                && parts[2] == "deployments"
                && valid_id(parts[3])
                && parts[4] == "served-model"
                && valid_model(parts[5]),
            "use models/<model-id>/deployments/<deployment-id>/served-model/<served-model-name> or the model-resources reference returned by create"
        );
        Ok(Self {
            model_id: parts[1].into(),
            deployment_id: parts[3].into(),
            served_model: parts[5].into(),
            delete_model: parts[0] == "model-resources",
        })
    }
}
enum Target {
    Hosted(String),
    Dedicated(Dedicated),
}
impl Target {
    fn parse(value: &str) -> Result<Self> {
        if value.starts_with("models/") || value.starts_with("model-resources/") {
            return Ok(Self::Dedicated(Dedicated::parse(value)?));
        }
        ensure!(valid_model(value), "invalid Baseten model slug");
        Ok(Self::Hosted(value.into()))
    }
    fn served_model(&self) -> &str {
        match self {
            Self::Hosted(slug) => slug,
            Self::Dedicated(d) => &d.served_model,
        }
    }
}

fn provider_error(code: ErrorCode, message: &str) -> anyhow::Error {
    let (reason, action) = match code {
        ErrorCode::InvalidRequest => (
            "invalid_request",
            "Check the organization, pinned deployment reference, model selection, and supported parameters.",
        ),
        ErrorCode::UnsupportedOperation => (
            "unsupported_operation",
            "Use an advertised operation for the selected hosted or dedicated deployment.",
        ),
        _ => (
            "upstream_unavailable",
            "Inspect deployment readiness and Baseten service health. Check request completion before retrying.",
        ),
    };
    ProviderFailure {
        error: ProviderError {
            code,
            message: message.into(),
            retryable: false,
        },
        diagnostics: ProviderDiagnostics {
            reason: reason.into(),
            action: Some(action.into()),
            upstream_status: None,
            retry_after_ms: None,
            context: Default::default(),
        },
    }
    .into()
}
fn invalid(message: &str) -> anyhow::Error {
    provider_error(ErrorCode::InvalidRequest, message)
}
fn unsupported(message: &str) -> anyhow::Error {
    provider_error(ErrorCode::UnsupportedOperation, message)
}
fn upstream(message: &str) -> anyhow::Error {
    provider_error(ErrorCode::UpstreamUnavailable, message)
}
fn ensure_upstream(condition: bool, message: &str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(upstream(message))
    }
}
fn invalid_untyped(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<ProviderFailure>().is_some() {
        error
    } else {
        invalid("invalid Baseten request or configuration")
    }
}
fn http_error(status: StatusCode, headers: &reqwest::header::HeaderMap) -> anyhow::Error {
    let error = upstream(match status.as_u16() {
        401 | 403 => {
            "Baseten authentication or workspace access rejected; check the API key and permissions"
        }
        404 => "Baseten resource was not found",
        409 => "Baseten resource conflicts with its current state; inspect status before retrying",
        429 => "Baseten capacity or account request limit exceeded",
        400 | 422 => {
            "Baseten rejected the request; check configuration and whether the deployment is active"
        }
        503 | 504 => {
            "Baseten serving capacity is unavailable or waking; inspect and prewarm the deployment before retrying"
        }
        _ => "Baseten service rejected the request; outcome may be unknown",
    });
    let mut failure = error.downcast::<ProviderFailure>().unwrap();
    let (reason, action) = match status.as_u16() {
        401 | 403 => (
            "access_rejected",
            "Verify the API key and access to the configured organization and model.",
        ),
        404 => (
            "resource_not_found",
            "Verify the pinned model and deployment identifiers in the configured organization.",
        ),
        409 => (
            "resource_conflict",
            "Inspect deployment status and let the current transition finish.",
        ),
        429 => (
            "rate_limited",
            "Check account request limits and capacity; honor Retry-After before submitting another request.",
        ),
        400 | 422 => (
            "request_rejected",
            "Check supported model parameters and whether the selected deployment is active.",
        ),
        503 | 504 => (
            "capacity_unavailable",
            "Inspect deployment readiness and prewarm capacity before retrying.",
        ),
        _ => (
            "http_rejected",
            "Check Baseten service health and deployment status before retrying.",
        ),
    };
    failure.diagnostics.reason = reason.into();
    failure.diagnostics.action = Some(action.into());
    failure.diagnostics.upstream_status = Some(status.as_u16());
    failure.diagnostics.retry_after_ms = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v <= 604800)
        .map(|v| v * 1000);
    for header in ["x-request-id", "request-id"] {
        if let Some(id) = headers
            .get(header)
            .and_then(|v| v.to_str().ok())
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= 128
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
        {
            failure
                .diagnostics
                .context
                .insert("request_id".into(), id.into());
            break;
        }
    }
    failure.into()
}

#[cfg(test)]
mod tests;
