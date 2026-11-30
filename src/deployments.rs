use crate::{BasetenProvider, Dedicated, http_error, invalid_untyped, upstream};
use anyhow::{Context, Result, ensure};
use magicmtn_sdk::{
    BoxFuture, InferenceDeployment, InferenceDeploymentBackend, InferenceDeploymentRef,
    InferenceDeploymentSpec, InferenceDeploymentState as State,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

impl BasetenProvider {
    pub fn deployment_ref(&self, id: &str) -> Result<InferenceDeploymentRef> {
        if id.starts_with("model-apis/") {
            self.hosted_reference(&InferenceDeploymentRef {
                provider_id: id.into(),
            })
            .map_err(invalid_untyped)?;
        } else {
            Dedicated::parse(id).map_err(invalid_untyped)?;
        }
        Ok(InferenceDeploymentRef {
            provider_id: id.into(),
        })
    }

    async fn management(
        &self,
        method: Method,
        d: &Dedicated,
        suffix: &str,
        body: Option<Value>,
    ) -> Result<(StatusCode, Value, reqwest::header::HeaderMap)> {
        self.send(
            method,
            self.management_root.join(&format!(
                "v1/models/{}/deployments/{}{}",
                d.model_id, d.deployment_id, suffix
            ))?,
            body,
            Duration::from_secs(30),
        )
        .await
    }

    async fn status_inner(&self, resource: &InferenceDeploymentRef) -> Result<InferenceDeployment> {
        if resource.provider_id.starts_with("model-apis/") {
            let (organization, model) = self.hosted_reference(resource)?;
            return self.hosted_selection(model, Some(organization), true).await;
        }
        let d = Dedicated::parse(&resource.provider_id)?;
        let (status, body, headers) = self.management(Method::GET, &d, "", None).await?;
        if status == StatusCode::NOT_FOUND {
            if d.delete_model {
                // A missing pinned version alone does not establish that the
                // model-level resource (and its other versions) is gone.
                let (model_status, model, model_headers) = self
                    .send(
                        Method::GET,
                        self.management_root
                            .join(&format!("v1/models/{}", d.model_id))?,
                        None,
                        Duration::from_secs(30),
                    )
                    .await?;
                if model_status != StatusCode::NOT_FOUND {
                    if !model_status.is_success() {
                        return Err(http_error(model_status, &model_headers));
                    }
                    ensure_response(model["id"] == d.model_id)?;
                    return Ok(snapshot(resource, &d, State::Failed, None));
                }
            }
            return Ok(snapshot(resource, &d, State::Deleted, None));
        }
        if !status.is_success() {
            return Err(http_error(status, &headers));
        }
        // Reject responses for a different resource rather than follow server URLs.
        let decoded = (|| -> Result<InferenceDeployment> {
            ensure!(
                body["id"] == d.deployment_id && body["model_id"] == d.model_id,
                "deployment identity mismatch"
            );
            let replicas = body["active_replica_count"]
                .as_u64()
                .map(u32::try_from)
                .transpose()?;
            ensure!(
                body["active_replica_count"].is_null() || replicas.is_some(),
                "invalid active replica count"
            );
            let state = match body["status"]
                .as_str()
                .context("missing deployment status")?
            {
                "BUILDING" => State::Creating,
                "DEPLOYING" | "LOADING_MODEL" | "WAKING_UP" | "UPDATING" => State::Starting,
                "ACTIVE" if replicas.is_some_and(|n| n > 0) => State::Ready,
                "ACTIVE" => State::Starting,
                "DEACTIVATING" => State::Stopping,
                "INACTIVE" if replicas == Some(0) => State::Stopped,
                "INACTIVE" => State::Stopping,
                "BUILD_FAILED" | "BUILD_STOPPED" | "DEPLOY_FAILED" | "UNHEALTHY" | "FAILED" => {
                    State::Failed
                }
                // Scale-to-zero remains traffic-reactivatable, so it is not Stopped.
                "SCALED_TO_ZERO" => State::Unknown,
                _ => State::Unknown,
            };
            Ok(snapshot(resource, &d, state, replicas))
        })();
        decoded.map_err(|_| upstream("Baseten returned an invalid deployment response"))
    }

    async fn start_inner(&self, resource: &InferenceDeploymentRef) -> Result<InferenceDeployment> {
        if resource.provider_id.starts_with("model-apis/") {
            let (organization, model) = self.hosted_reference(resource)?;
            return self.hosted_selection(model, Some(organization), true).await;
        }
        let d = Dedicated::parse(&resource.provider_id)?;
        let (status, body, headers) = self.management(Method::POST, &d, "/activate", None).await?;
        acknowledged(status, &body, &headers)?;
        // Activation can preserve min_replica=0. Pin one replica to prewarm and
        // avoid idle shutdown. Failure here leaves activation in effect; callers
        // must reconcile, never implicitly stop or replay either mutation.
        let (status, body, headers) = self
            .management(
                Method::PATCH,
                &d,
                "/autoscaling_settings",
                Some(json!({"min_replica":1,"max_replica":1})),
            )
            .await?;
        if !status.is_success() {
            return Err(http_error(status, &headers));
        }
        ensure_response(matches!(
            body["status"].as_str(),
            Some("ACCEPTED" | "QUEUED" | "UNCHANGED")
        ))?;
        Ok(snapshot(resource, &d, State::Starting, None))
    }

    async fn stop_inner(&self, resource: &InferenceDeploymentRef) -> Result<InferenceDeployment> {
        if resource.provider_id.starts_with("model-apis/") {
            let (organization, model) = self.hosted_reference(resource)?;
            let _ = (organization, model);
            return Err(crate::unsupported(
                "Baseten hosted Model APIs use shared serving capacity",
            ));
        }
        let d = Dedicated::parse(&resource.provider_id)?;
        let (status, body, headers) = self
            .management(Method::POST, &d, "/deactivate", None)
            .await?;
        acknowledged(status, &body, &headers)?;
        Ok(snapshot(resource, &d, State::Stopping, None))
    }

    async fn delete_inner(&self, resource: &InferenceDeploymentRef) -> Result<()> {
        if resource.provider_id.starts_with("model-apis/") {
            let (organization, model) = self.hosted_reference(resource)?;
            self.hosted_selection(model, Some(organization), false)
                .await?;
            return Ok(());
        }
        let d = Dedicated::parse(&resource.provider_id)?;
        if d.delete_model {
            let (status, body, headers) = self
                .send(
                    Method::DELETE,
                    self.management_root
                        .join(&format!("v1/models/{}", d.model_id))?,
                    None,
                    Duration::from_secs(30),
                )
                .await?;
            if status == StatusCode::NOT_FOUND {
                return Ok(());
            }
            if !status.is_success() {
                return Err(http_error(status, &headers));
            }
            return ensure_response(body["deleted"] == true && body["id"] == d.model_id);
        }
        let (status, body, headers) = self.management(Method::DELETE, &d, "", None).await?;
        if status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        if !status.is_success() {
            return Err(http_error(status, &headers));
        }
        ensure_response(
            body["deleted"] == true
                && body["id"] == d.deployment_id
                && body["model_id"] == d.model_id,
        )
    }

    pub async fn wait_for(
        &self,
        resource: &InferenceDeploymentRef,
        desired: State,
        timeout: Duration,
    ) -> Result<InferenceDeployment> {
        ensure!(
            matches!(desired, State::Ready | State::Stopped | State::Deleted),
            "wait for ready, stopped, or deleted"
        );
        ensure!(
            !timeout.is_zero() && timeout <= Duration::from_secs(3600),
            "wait timeout must be greater than zero and at most 3600 seconds"
        );
        let deadline = Instant::now() + timeout;
        loop {
            let status = tokio::time::timeout_at(deadline, self.status(resource)).await
                .map_err(|_| upstream("Baseten deployment wait timed out; inspect status; capacity was not stopped automatically"))??;
            if status.state == desired {
                return Ok(status);
            }
            if status.state == State::Failed
                || (status.state == State::Deleted && desired != State::Deleted)
            {
                return Err(upstream(
                    "Baseten deployment failed or disappeared while waiting; inspect status and logs",
                ));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(upstream(
                    "Baseten deployment wait timed out; inspect status; capacity was not stopped automatically",
                ));
            }
            tokio::time::sleep(Duration::from_secs(2).min(deadline - now)).await;
        }
    }
}

fn snapshot(
    resource: &InferenceDeploymentRef,
    d: &Dedicated,
    state: State,
    ready_replicas: Option<u32>,
) -> InferenceDeployment {
    InferenceDeployment {
        resource: resource.clone(),
        model: Some(d.served_model.clone()),
        inference_model: resource.provider_id.clone(),
        state,
        ready_replicas,
    }
}
fn ensure_response(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(upstream(
            "Baseten did not confirm the lifecycle request; outcome may be unknown; inspect status",
        ))
    }
}
fn acknowledged(
    status: StatusCode,
    body: &Value,
    headers: &reqwest::header::HeaderMap,
) -> Result<()> {
    if !status.is_success() {
        return Err(http_error(status, headers));
    }
    ensure_response(body["success"] == true)
}

impl InferenceDeploymentBackend for BasetenProvider {
    fn create<'a>(
        &'a self,
        spec: &'a InferenceDeploymentSpec,
    ) -> BoxFuture<'a, InferenceDeployment> {
        Box::pin(async move { self.create_inner(spec).await.map_err(invalid_untyped) })
    }
    fn start<'a>(
        &'a self,
        resource: &'a InferenceDeploymentRef,
    ) -> BoxFuture<'a, InferenceDeployment> {
        Box::pin(async move { self.start_inner(resource).await.map_err(invalid_untyped) })
    }
    fn status<'a>(
        &'a self,
        resource: &'a InferenceDeploymentRef,
    ) -> BoxFuture<'a, InferenceDeployment> {
        Box::pin(async move { self.status_inner(resource).await.map_err(invalid_untyped) })
    }
    fn stop<'a>(
        &'a self,
        resource: &'a InferenceDeploymentRef,
    ) -> BoxFuture<'a, InferenceDeployment> {
        Box::pin(async move { self.stop_inner(resource).await.map_err(invalid_untyped) })
    }
    fn delete<'a>(&'a self, resource: &'a InferenceDeploymentRef) -> BoxFuture<'a, ()> {
        Box::pin(async move { self.delete_inner(resource).await.map_err(invalid_untyped) })
    }
}
