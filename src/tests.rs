use super::*;
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Uri},
    response::IntoResponse,
    routing::any,
};
use magicmtn_sdk::{
    InferenceBackend, InferenceDeploymentBackend, InferenceDeploymentRef, InferenceDeploymentSpec,
    InferenceDeploymentState as DeploymentState, InferenceRequest, inference::ModelConfiguration,
};
use serde_json::json;
use std::{collections::VecDeque, sync::Arc};
use tokio::{net::TcpListener, sync::Mutex};

const ID: &str = "models/abc123/deployments/def456/served-model/zai-org/GLM-5.3-Flash";
#[derive(Clone)]
struct Mock {
    requests: Arc<Mutex<Vec<(Method, Uri, Value)>>>,
    replies: Arc<Mutex<VecDeque<(StatusCode, Value)>>>,
}
async fn handler(
    State(mock): State<Mock>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> impl IntoResponse {
    assert_eq!(headers["authorization"], "Bearer test-secret");
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    mock.requests.lock().await.push((method, uri, body));
    let (status, body) = mock
        .replies
        .lock()
        .await
        .pop_front()
        .expect("unexpected HTTP replay");
    (status, axum::Json(body))
}
async fn server(
    replies: Vec<(StatusCode, Value)>,
) -> (BasetenProvider, Mock, tokio::task::JoinHandle<()>) {
    let mock = Mock {
        requests: Default::default(),
        replies: Arc::new(Mutex::new(replies.into())),
    };
    let app = Router::new()
        .fallback(any(handler))
        .with_state(mock.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let provider = BasetenProvider::with_roots(
        Some("test-secret".into()),
        root.clone(),
        root.clone(),
        Some(root),
    )
    .unwrap();
    (provider, mock, task)
}
fn resource() -> InferenceDeploymentRef {
    InferenceDeploymentRef {
        provider_id: ID.into(),
    }
}
fn raw(state: &str, count: u32) -> Value {
    json!({"id":"def456","model_id":"abc123","status":state,"active_replica_count":count})
}
fn request(model: &str, input: Value) -> InferenceRequest {
    InferenceRequest {
        model: ModelConfiguration {
            model: model.into(),
            provider: Some("baseten".into()),
            version: None,
            parameters: json!({}),
        },
        task: "chat".into(),
        input,
    }
}
fn chat_reply() -> Value {
    json!({"model":"zai-org/GLM-5.3-Flash","choices":[{"finish_reason":"tool_calls","message":{
        "role":"assistant","content":null,"reasoning_content":"Inspect the sandbox.","tools":null,
        "tool_calls":[{"id":"native_call","type":"function","index":0,"name":null,
            "function":{"name":"run_command","arguments":"{\"program\":\"pwd\",\"args\":[]}"}}]}}],"usage":{"total_tokens":7}})
}

fn provisioning_spec() -> InferenceDeploymentSpec {
    InferenceDeploymentSpec {
        name: "magicmtn-test".into(),
        model: "zai-org/GLM-5.3-Flash".into(),
        configuration: json!({"kind":"bis_llm","resources":{"accelerator":"H100:8","use_gpu":true},
            "llm_config":{"engine_backend":"vllm","checkpoint_name":"zai-org/GLM-5.3-Flash",
                "model_name":"zai-org/GLM-5.3-Flash","tensor_parallel_size":8},
            "weights":[{"source":"hf://zai-org/GLM-5.3-Flash","mount_location":"/models/checkpoint"}]}),
    }
}

#[tokio::test]
async fn shipped_provisioning_example_uses_the_documented_creation_schema() {
    let spec: InferenceDeploymentSpec =
        serde_json::from_str(include_str!("../examples/qwen-bis-llm.json")).unwrap();
    let (provider, mock, task) = server(vec![(
        StatusCode::OK,
        json!({"model_id":"abc123","version_id":"def456"}),
    )])
    .await;
    let created = provider.create(&spec).await.unwrap();
    assert!(
        created
            .inference_model
            .ends_with("/served-model/Qwen/Qwen2.5-7B-Instruct")
    );
    let calls = mock.requests.lock().await;
    assert_eq!(calls[0].2["llm_config"]["model_path"], "/models/qwen");
    assert_eq!(calls[0].2["llm_config"]["served_model_name"], spec.model);
    assert_eq!(
        calls[0].2["autoscaling_settings"],
        json!({"min_replica":1,"max_replica":1})
    );
    task.abort();
}

#[tokio::test]
async fn provisions_bis_llm_then_serves_stops_restarts_and_deletes_its_model_resource() {
    let (provider, mock, task) = server(vec![
        (
            StatusCode::OK,
            json!({"model_id":"abc123","version_id":"def456","hostname":"ignored.baseten.co"}),
        ),
        (StatusCode::OK, raw("ACTIVE", 1)),
        (StatusCode::OK, chat_reply()),
        (StatusCode::OK, json!({"success":true})),
        (StatusCode::OK, raw("INACTIVE", 0)),
        (StatusCode::OK, json!({"success":true})),
        (StatusCode::OK, json!({"status":"ACCEPTED"})),
        (StatusCode::OK, raw("ACTIVE", 1)),
        (StatusCode::OK, json!({"id":"abc123","deleted":true})),
        (StatusCode::NOT_FOUND, json!({})),
        (StatusCode::NOT_FOUND, json!({})),
    ])
    .await;
    let spec = provisioning_spec();
    let original = spec.clone();
    let created = provider.create(&spec).await.unwrap();
    assert_eq!(spec, original);
    assert_eq!(created.state, DeploymentState::Creating);
    assert_eq!(
        created.resource.provider_id,
        ID.replacen("models/", "model-resources/", 1)
    );
    assert_eq!(created.inference_model, created.resource.provider_id);
    provider
        .wait_for(
            &created.resource,
            DeploymentState::Ready,
            Duration::from_secs(1),
        )
        .await
        .unwrap();
    let reply = provider
        .infer(&request(
            &created.inference_model,
            json!({"messages":[{"role":"user","content":"pwd"}]}),
        ))
        .await
        .unwrap();
    assert_eq!(reply.model, spec.model);
    provider.stop(&created.resource).await.unwrap();
    provider
        .wait_for(
            &created.resource,
            DeploymentState::Stopped,
            Duration::from_secs(1),
        )
        .await
        .unwrap();
    provider.start(&created.resource).await.unwrap();
    provider
        .wait_for(
            &created.resource,
            DeploymentState::Ready,
            Duration::from_secs(1),
        )
        .await
        .unwrap();
    provider.delete(&created.resource).await.unwrap();
    provider
        .wait_for(
            &created.resource,
            DeploymentState::Deleted,
            Duration::from_secs(1),
        )
        .await
        .unwrap();
    let calls = mock.requests.lock().await;
    assert_eq!(calls[0].0, Method::POST);
    assert_eq!(calls[0].1, "/v1/llm_models");
    assert_eq!(calls[0].2["name"], spec.name);
    assert_eq!(calls[0].2["llm_config"]["served_model_name"], spec.model);
    assert_eq!(calls[0].2["resources"], spec.configuration["resources"]);
    assert_eq!(calls[0].2["weights"], spec.configuration["weights"]);
    assert_eq!(
        calls[0].2["autoscaling_settings"],
        json!({"min_replica":1,"max_replica":1})
    );
    assert_eq!(calls[2].1, "/deployment/def456/sync/v1/chat/completions");
    assert_eq!(calls[8].0, Method::DELETE);
    assert_eq!(calls[8].1, "/v1/models/abc123");
    assert_eq!(calls[10].0, Method::GET);
    assert_eq!(calls[10].1, "/v1/models/abc123");
    task.abort();
}

#[tokio::test]
async fn supports_team_provisioning_and_explicit_autoscaling_and_engine_configuration() {
    let (provider, mock, task) = server(vec![(
        StatusCode::OK,
        json!({"model_id":"abc123","version_id":"def456"}),
    )])
    .await;
    let mut spec = provisioning_spec();
    spec.configuration["team_id"] = json!("team123");
    spec.configuration["region"] = json!("us");
    spec.configuration["llm_version"] = json!("v2");
    spec.configuration["autoscaling_settings"] = json!({"min_replica":0,"max_replica":3,"concurrency_target":4,"target_utilization_percentage":70,"max_scale_down_rate":20});
    spec.configuration["additional_autoscaling_config"] =
        json!({"metrics":[{"name":"in_flight_tokens","target":16000}]});
    provider.create(&spec).await.unwrap();
    let calls = mock.requests.lock().await;
    assert_eq!(calls[0].1, "/v1/teams/team123/llm_models");
    assert_eq!(
        calls[0].2["autoscaling_settings"],
        spec.configuration["autoscaling_settings"]
    );
    assert_eq!(calls[0].2["region"], "us");
    assert_eq!(calls[0].2["llm_version"], "v2");
    assert_eq!(
        calls[0].2["additional_autoscaling_config"],
        spec.configuration["additional_autoscaling_config"]
    );
    task.abort();
}

#[tokio::test]
async fn provisions_library_listings_with_model_and_deployment_identity_validation() {
    for team in [None, Some("team123")] {
        let (provider,mock,task)=server(vec![(StatusCode::OK,json!({"model":{"id":"abc123"},"deployment":{"id":"def456","model_id":"abc123","status":"DEPLOYING"}}))]).await;
        let mut spec = provisioning_spec();
        spec.configuration = json!({"kind":"library_listing","lab_display_name":"example-publisher","user_defined_listing_id":"example-listing"});
        if let Some(team) = team {
            spec.configuration["team_id"] = json!(team);
        }
        let created = provider.create(&spec).await.unwrap();
        assert!(
            created
                .resource
                .provider_id
                .starts_with("model-resources/abc123/")
        );
        let calls = mock.requests.lock().await;
        assert_eq!(
            calls[0].1.path(),
            team.map_or("/v1/models".into(), |t| format!("/v1/teams/{t}/models"))
        );
        assert_eq!(
            calls[0].2,
            json!({"source":{"kind":"library_listing","lab_display_name":"example-publisher","user_defined_listing_id":"example-listing","deployed_model_name":"magicmtn-test"}})
        );
        task.abort();
    }
}

#[tokio::test]
async fn invalid_provisioning_is_rejected_before_any_mutation() {
    let (provider, mock, task) = server(vec![]).await;
    let base = provisioning_spec();
    let mut bad_configs = vec![
        json!({"kind":"hosted","resources":{}}),
        json!({"kind":"other"}),
        Value::Null,
    ];
    for (key, value) in [
        ("resources", json!({})),
        ("llm_config", json!({})),
        ("team_id", json!("../other")),
        (
            "weights",
            json!([{"source":"hf://org/model","mount_location":"relative"}]),
        ),
        ("api_key", json!("must-not-be-in-config")),
        (
            "autoscaling_settings",
            json!({"min_replica":4,"max_replica":2}),
        ),
        (
            "autoscaling_settings",
            json!({"min_replica":0,"max_replica":0}),
        ),
        ("autoscaling_settings", json!({"concurrency_target":0})),
        ("autoscaling_settings", json!({"max_scale_down_rate":51})),
        (
            "autoscaling_settings",
            json!({"target_utilization_percentage":101}),
        ),
        ("autoscaling_settings", json!({"arbitrary":1})),
        ("additional_autoscaling_config", json!([])),
    ] {
        let mut c = base.configuration.clone();
        c[key] = value;
        bad_configs.push(c);
    }
    let mut mismatch = base.configuration.clone();
    mismatch["llm_config"]["served_model_name"] = json!("different");
    bad_configs.push(mismatch);
    for configuration in bad_configs {
        let mut spec = base.clone();
        spec.configuration = configuration;
        let e = provider.create(&spec).await.unwrap_err();
        assert_eq!(
            e.downcast_ref::<ProviderFailure>().unwrap().error.code,
            ErrorCode::InvalidRequest
        );
    }
    for name in ["", "   ", "bad\nname"] {
        let mut spec = base.clone();
        spec.name = name.into();
        assert!(provider.create(&spec).await.is_err());
    }
    let mut spec = base.clone();
    spec.model = "https://host/model".into();
    assert!(provider.create(&spec).await.is_err());
    let mut spec = base;
    spec.configuration["padding"] = json!("x".repeat(MAX_CONFIGURATION_BYTES));
    assert!(provider.create(&spec).await.is_err());
    assert!(mock.requests.lock().await.is_empty());
    task.abort();
}

#[tokio::test]
async fn uncertain_creation_is_never_replayed_or_cleaned_up_implicitly() {
    for (status, body) in [
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"test-secret"}),
        ),
        (StatusCode::OK, json!({"model_id":"abc123"})),
        (
            StatusCode::OK,
            json!({"model_id":"abc123","version_id":"../../bad"}),
        ),
    ] {
        let (provider, mock, task) = server(vec![(status, body)]).await;
        let e = provider.create(&provisioning_spec()).await.unwrap_err();
        let e = e.downcast_ref::<ProviderFailure>().unwrap();
        assert!(!e.error.retryable);
        assert!(!e.error.message.contains("test-secret"));
        assert_eq!(mock.requests.lock().await.len(), 1);
        task.abort();
    }
    let (provider, _, task) = server(vec![(
        StatusCode::OK,
        json!({"model":{"id":"abc123"},"deployment":{"id":"def456","model_id":"wrong"}}),
    )])
    .await;
    let mut spec = provisioning_spec();
    spec.configuration = json!({"kind":"library_listing","lab_display_name":"publisher","user_defined_listing_id":"listing"});
    assert!(provider.create(&spec).await.is_err());
    task.abort();
}

#[tokio::test]
async fn model_resource_deletion_does_not_confuse_a_missing_version_with_a_missing_model() {
    let owned = InferenceDeploymentRef {
        provider_id: ID.replacen("models/", "model-resources/", 1),
    };
    let (provider, mock, task) = server(vec![
        (StatusCode::NOT_FOUND, json!({})),
        (StatusCode::OK, json!({"id":"abc123"})),
        (StatusCode::OK, json!({"id":"abc123","deleted":false})),
        (StatusCode::NOT_FOUND, json!({})),
    ])
    .await;
    assert_eq!(
        provider.status(&owned).await.unwrap().state,
        DeploymentState::Failed
    );
    assert!(provider.delete(&owned).await.is_err());
    provider.delete(&owned).await.unwrap();
    let calls = mock.requests.lock().await;
    assert_eq!(calls[2].1, "/v1/models/abc123");
    assert_eq!(calls[3].1, "/v1/models/abc123");
    task.abort();
}

#[tokio::test]
async fn lifecycle_pins_capacity_then_deactivates_without_deleting_the_model() {
    let (provider, mock, task) = server(vec![
        (StatusCode::OK, json!({"success":true})),
        (
            StatusCode::OK,
            json!({"status":"QUEUED","message":"queued"}),
        ),
        (StatusCode::OK, raw("ACTIVE", 1)),
        (StatusCode::OK, json!({"success":true})),
        (StatusCode::OK, raw("INACTIVE", 0)),
        (
            StatusCode::OK,
            json!({"id":"def456","model_id":"abc123","deleted":true}),
        ),
        (StatusCode::NOT_FOUND, json!({})),
    ])
    .await;
    assert_eq!(
        provider.start(&resource()).await.unwrap().state,
        DeploymentState::Starting
    );
    let ready = provider
        .wait_for(&resource(), DeploymentState::Ready, Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(ready.ready_replicas, Some(1));
    assert_eq!(ready.inference_model, ID);
    assert_eq!(
        provider.stop(&resource()).await.unwrap().state,
        DeploymentState::Stopping
    );
    assert_eq!(
        provider
            .wait_for(
                &resource(),
                DeploymentState::Stopped,
                Duration::from_secs(1)
            )
            .await
            .unwrap()
            .state,
        DeploymentState::Stopped
    );
    provider.delete(&resource()).await.unwrap();
    assert_eq!(
        provider
            .wait_for(
                &resource(),
                DeploymentState::Deleted,
                Duration::from_secs(1)
            )
            .await
            .unwrap()
            .state,
        DeploymentState::Deleted
    );
    let calls = mock.requests.lock().await;
    let prefix = "/v1/models/abc123/deployments/def456";
    assert_eq!(calls[0].0, Method::POST);
    assert_eq!(calls[0].1.path(), format!("{prefix}/activate"));
    assert!(calls[0].2.is_null());
    assert_eq!(calls[1].0, Method::PATCH);
    assert_eq!(calls[1].1.path(), format!("{prefix}/autoscaling_settings"));
    assert_eq!(calls[1].2, json!({"min_replica":1,"max_replica":1}));
    assert_eq!(calls[3].1.path(), format!("{prefix}/deactivate"));
    assert_eq!(calls[5].0, Method::DELETE);
    assert_eq!(calls[5].1, prefix);
    task.abort();
}

#[tokio::test]
async fn readiness_never_equates_idle_scaling_with_an_explicit_stop() {
    let states = [
        ("ACTIVE", 0, DeploymentState::Starting),
        ("ACTIVE", 1, DeploymentState::Ready),
        ("INACTIVE", 1, DeploymentState::Stopping),
        ("INACTIVE", 0, DeploymentState::Stopped),
        ("SCALED_TO_ZERO", 0, DeploymentState::Unknown),
        ("DEACTIVATING", 1, DeploymentState::Stopping),
        ("DEPLOYING", 0, DeploymentState::Starting),
        ("LOADING_MODEL", 0, DeploymentState::Starting),
        ("BUILDING", 0, DeploymentState::Creating),
        ("UNHEALTHY", 1, DeploymentState::Failed),
        ("FUTURE_STATE", 1, DeploymentState::Unknown),
    ];
    let (provider, _, task) = server(
        states
            .iter()
            .map(|(s, n, _)| (StatusCode::OK, raw(s, *n)))
            .collect(),
    )
    .await;
    for (_, _, expected) in states {
        assert_eq!(provider.status(&resource()).await.unwrap().state, expected);
    }
    task.abort();
}

#[tokio::test]
async fn hosted_chat_preserves_reasoning_and_native_tool_ids_across_turns() {
    let (provider,mock,task)=server(vec![(StatusCode::OK,chat_reply()),(StatusCode::OK,json!({
        "model":"zai-org/GLM-5.3-Flash","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"/tmp"}}]}))]).await;
    let mut first = request(
        "zai-org/GLM-5.3-Flash",
        json!({"messages":[{"role":"user","content":"pwd"}],"tools":[{"type":"function","function":{"name":"run_command","parameters":{"type":"object"}}}]}),
    );
    first.model.parameters = json!({"temperature":0,"max_tokens":128});
    let response = provider.infer(&first).await.unwrap();
    let msg = &response.output["message"];
    assert_eq!(msg["content"], "");
    assert_eq!(msg["reasoning_content"], "Inspect the sandbox.");
    assert!(msg.get("tools").is_none());
    assert_eq!(
        msg["tool_calls"][0],
        json!({"id":"native_call","type":"function","function":{"name":"run_command","arguments":"{\"args\":[],\"program\":\"pwd\"}"}})
    );
    assert_eq!(response.output["finish_reason"], "tool_calls");
    assert_eq!(response.output["usage"]["total_tokens"], 7);
    let second = request(
        "zai-org/GLM-5.3-Flash",
        json!({"messages":[{"role":"user","content":"pwd"},msg,{"role":"tool","tool_name":"run_command","content":"/tmp"}]}),
    );
    assert_eq!(
        provider.infer(&second).await.unwrap().output["message"]["content"],
        "/tmp"
    );
    let calls = mock.requests.lock().await;
    assert_eq!(calls[0].1, "/v1/chat/completions");
    assert_eq!(calls[0].2["model"], "zai-org/GLM-5.3-Flash");
    assert_eq!(calls[0].2["stream"], false);
    assert_eq!(calls[0].2["max_tokens"], 128);
    assert_eq!(calls[1].2["messages"][2]["tool_call_id"], "native_call");
    assert_eq!(
        calls[1].2["messages"][1]["reasoning_content"],
        msg["reasoning_content"]
    );
    assert!(calls[1].2["messages"][2].get("tool_name").is_none());
    task.abort();
}

#[tokio::test]
async fn dedicated_chat_routes_to_the_version_but_sends_the_served_model_name() {
    let (provider, mock, task) = server(vec![(StatusCode::OK, chat_reply())]).await;
    let response = provider
        .infer(&request(
            ID,
            json!({"messages":[{"role":"user","content":"pwd"}]}),
        ))
        .await
        .unwrap();
    assert_eq!(response.model, "zai-org/GLM-5.3-Flash");
    let calls = mock.requests.lock().await;
    assert_eq!(calls[0].1, "/deployment/def456/sync/v1/chat/completions");
    assert_eq!(calls[0].2["model"], "zai-org/GLM-5.3-Flash");
    task.abort();
}

#[tokio::test]
async fn requests_reject_unsupported_features_before_network_io() {
    let (provider, mock, task) = server(vec![]).await;
    let base = request(
        "zai-org/GLM-5.3-Flash",
        json!({"messages":[{"role":"user","content":"hi"}]}),
    );
    for parameters in [
        json!({"model":"other"}),
        json!({"stream":true}),
        json!({"n":2}),
        json!({"api_key":"secret"}),
        json!({"base_url":"http://host/"}),
    ] {
        let mut r = base.clone();
        r.model.parameters = parameters;
        assert!(provider.infer(&r).await.is_err());
    }
    for model in [
        "https://attacker.example/",
        "../x",
        "models/bad-host/deployments/def/served-model/org/name",
        "models/abc/deployments/def/served-model/../x",
        "org/model?key=secret",
    ] {
        let mut r = base.clone();
        r.model.model = model.into();
        assert!(provider.infer(&r).await.is_err());
    }
    let mut r = base.clone();
    r.model.version = Some("v1".into());
    assert!(provider.infer(&r).await.is_err());
    let mut r = base.clone();
    r.model.provider = Some("other".into());
    assert!(provider.infer(&r).await.is_err());
    let mut r = base;
    r.task = "embedding".into();
    let e = provider.infer(&r).await.unwrap_err();
    assert_eq!(
        e.downcast_ref::<ProviderFailure>().unwrap().error.code,
        ErrorCode::UnsupportedOperation
    );
    let e = provider
        .create(&InferenceDeploymentSpec {
            name: "example".into(),
            model: "org/name".into(),
            configuration: json!({}),
        })
        .await
        .unwrap_err();
    assert_eq!(
        e.downcast_ref::<ProviderFailure>().unwrap().error.code,
        ErrorCode::InvalidRequest
    );
    for operation in [
        provider.start(&InferenceDeploymentRef {
            provider_id: "invalid".into(),
        }),
        provider.stop(&InferenceDeploymentRef {
            provider_id: "invalid".into(),
        }),
    ] {
        assert!(operation.await.is_err());
    }
    assert!(mock.requests.lock().await.is_empty());
    task.abort();
}

#[tokio::test]
async fn errors_are_sanitized_and_never_replayed() {
    for status in [
        StatusCode::UNAUTHORIZED,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::BAD_REQUEST,
    ] {
        let (provider, mock, task) = server(vec![(
            status,
            json!({"error":"test-secret private prompt"}),
        )])
        .await;
        let e = provider
            .infer(&request(
                "org/model",
                json!({"messages":[{"role":"user","content":"private prompt"}]}),
            ))
            .await
            .unwrap_err();
        let e = e.downcast_ref::<ProviderFailure>().unwrap();
        assert!(!e.error.retryable);
        assert!(!e.error.message.contains("test-secret"));
        assert!(!e.error.message.contains("private prompt"));
        assert_eq!(mock.requests.lock().await.len(), 1);
        task.abort();
    }
    // Activation succeeds, but autoscaling fails: do not replay or implicitly deactivate.
    let (provider, mock, task) = server(vec![
        (StatusCode::OK, json!({"success":true})),
        (StatusCode::SERVICE_UNAVAILABLE, json!({})),
    ])
    .await;
    assert!(provider.start(&resource()).await.is_err());
    assert_eq!(mock.requests.lock().await.len(), 2);
    task.abort();
}

#[tokio::test]
async fn malformed_lifecycle_responses_are_not_treated_as_success() {
    for body in [
        json!({"success":false}),
        json!({}),
        json!({"success":"true"}),
    ] {
        let (provider, mock, task) = server(vec![(StatusCode::OK, body)]).await;
        assert!(provider.stop(&resource()).await.is_err());
        assert_eq!(mock.requests.lock().await.len(), 1);
        task.abort();
    }
    let mut wrong = raw("ACTIVE", 1);
    wrong["id"] = json!("other");
    let mut negative = raw("ACTIVE", 1);
    negative["active_replica_count"] = json!(-1);
    for body in [wrong, negative, json!({"id":"def456","model_id":"abc123"})] {
        let (provider, _, task) = server(vec![(StatusCode::OK, body)]).await;
        assert!(provider.status(&resource()).await.is_err());
        task.abort();
    }
    let (provider, _, task) = server(vec![
        (StatusCode::OK, json!({"deleted":false})),
        (StatusCode::NOT_FOUND, json!({})),
    ])
    .await;
    assert!(provider.delete(&resource()).await.is_err());
    provider.delete(&resource()).await.unwrap();
    task.abort();
}

#[tokio::test]
async fn waits_are_bounded_and_never_clean_up_capacity_implicitly() {
    let (provider, mock, task) = server(vec![(StatusCode::OK, raw("DEPLOYING", 0))]).await;
    assert!(
        provider
            .wait_for(
                &resource(),
                DeploymentState::Ready,
                Duration::from_millis(20)
            )
            .await
            .is_err()
    );
    assert_eq!(mock.requests.lock().await.len(), 1);
    assert!(
        provider
            .wait_for(
                &resource(),
                DeploymentState::Starting,
                Duration::from_secs(1)
            )
            .await
            .is_err()
    );
    assert!(
        provider
            .wait_for(&resource(), DeploymentState::Ready, Duration::ZERO)
            .await
            .is_err()
    );
    assert!(
        provider
            .wait_for(
                &resource(),
                DeploymentState::Ready,
                Duration::from_secs(3601)
            )
            .await
            .is_err()
    );
    task.abort();
}

#[tokio::test]
async fn missing_credentials_and_transport_failures_are_typed() {
    let provider = BasetenProvider::new(None).unwrap();
    let error = provider.status(&resource()).await.unwrap_err();
    assert_eq!(
        error.downcast_ref::<ProviderFailure>().unwrap().error.code,
        ErrorCode::InvalidRequest
    );
    assert!(BasetenProvider::new(Some("\nsecret".into())).is_err());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    drop(listener);
    let provider =
        BasetenProvider::with_roots(Some("test-secret".into()), root.clone(), root, None).unwrap();
    let error = provider.stop(&resource()).await.unwrap_err();
    let error = error.downcast_ref::<ProviderFailure>().unwrap();
    assert!(!error.error.retryable);
    assert!(!error.error.message.contains("test-secret"));
}

#[test]
fn roots_reject_unsafe_transport_and_embedded_credentials() {
    for url in [
        "http://public.example/",
        "https://user:secret@api.baseten.co/",
        "https://api.baseten.co/path/",
        "https://api.baseten.co/?key=secret",
        "https://api.baseten.co/#fragment",
    ] {
        assert!(
            BasetenProvider::with_roots(
                None,
                Url::parse(url).unwrap(),
                Url::parse("https://inference.baseten.co/").unwrap(),
                None
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn redirects_cannot_forward_the_api_key_to_another_host() {
    let trap = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = format!("http://{}/stolen", trap.local_addr().unwrap());
    let app = Router::new().fallback(move || {
        let d = destination.clone();
        async move { (StatusCode::TEMPORARY_REDIRECT, [("location", d)]) }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let provider =
        BasetenProvider::with_roots(Some("test-secret".into()), root.clone(), root, None).unwrap();
    assert!(provider.status(&resource()).await.is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(30), trap.accept())
            .await
            .is_err()
    );
    task.abort();
}

#[tokio::test]
async fn response_size_and_malformed_chat_are_rejected() {
    let mut malformed = chat_reply();
    malformed["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"] =
        json!("not JSON");
    for body in [
        malformed,
        json!({"model":"org/model","choices":[]}),
        json!({"padding":"x".repeat(magicmtn_sdk::plugin::rpc::DEFAULT_MAX_MESSAGE_BYTES as usize + 1)}),
    ] {
        let (provider, _, task) = server(vec![(StatusCode::OK, body)]).await;
        assert!(
            provider
                .infer(&request(
                    "org/model",
                    json!({"messages":[{"role":"user","content":"hi"}]})
                ))
                .await
                .is_err()
        );
        task.abort();
    }
}

#[tokio::test]
async fn setup_verifies_and_pins_organization_without_mutations() {
    use magicmtn_sdk::provider_setup::ProviderSetup;
    let (provider, mock, task) = server(vec![
        (StatusCode::OK, json!({"org_id":"org-123"})),
        (StatusCode::OK, json!({"org_id":"org-123"})),
        (StatusCode::OK, json!({"org_id":"org-other"})),
    ])
    .await;
    let configured = provider.configure(&Default::default()).await.unwrap();
    assert_eq!(configured.account, "org-123");
    assert_eq!(
        configured.configuration,
        [("MAGICMTN_BASETEN_ORGANIZATION_ID".into(), "org-123".into())].into()
    );
    let provider = provider.with_organization(Some("org-123".into())).unwrap();
    assert_eq!(provider.verify().await.unwrap(), "org-123");
    assert!(provider.verify().await.is_err());
    assert!(
        provider
            .configure(&[("organization_id".into(), "org-other".into())].into())
            .await
            .is_err()
    );
    assert!(
        provider
            .configure(&[("api_key".into(), "secret".into())].into())
            .await
            .is_err()
    );
    let requests = mock.requests.lock().await;
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|(method, uri, _)| *method == Method::GET && uri.path() == "/v1/organizations/me")
    );
    task.abort();
}

#[tokio::test]
async fn setup_rejects_bad_identity_and_authorization_without_leaking_bodies() {
    use magicmtn_sdk::provider_setup::ProviderSetup;
    for (status, body) in [
        (StatusCode::OK, json!({"org_id":"../secret"})),
        (StatusCode::OK, json!({})),
        (StatusCode::UNAUTHORIZED, json!({"secret":"test-secret"})),
        (StatusCode::FORBIDDEN, json!({"secret":"test-secret"})),
    ] {
        let (provider, mock, task) = server(vec![(status, body)]).await;
        let error = provider.configure(&Default::default()).await.unwrap_err();
        assert!(!error.to_string().contains("test-secret"));
        assert_eq!(mock.requests.lock().await.len(), 1);
        task.abort();
    }
}

fn hosted_metadata() -> Value {
    json!({"name":"zai-org/GLM-5.3-Flash","team_details":[{"team_id":"team-123"}],"invoke_url":"https://ignored.example/"})
}
#[tokio::test]
async fn hosted_selection_is_read_only_scoped_and_releases_only_the_binding() {
    let mut replies = Vec::new();
    for _ in 0..3 {
        replies.push((StatusCode::OK, json!({"org_id":"org-123"})));
        replies.push((StatusCode::OK, hosted_metadata()));
    }
    replies.push((StatusCode::OK, json!({"org_id":"org-123"})));
    let (provider, mock, task) = server(replies).await;
    let selected = provider
        .create(&InferenceDeploymentSpec {
            name: "host-selection".into(),
            model: "zai-org/GLM-5.3-Flash".into(),
            configuration: json!({}),
        })
        .await
        .unwrap();
    assert_eq!(selected.state, DeploymentState::Ready);
    assert_eq!(selected.inference_model, "zai-org/GLM-5.3-Flash");
    assert_eq!(
        selected.resource.provider_id,
        "model-apis/org-123/models/zai-org/GLM-5.3-Flash"
    );
    let reference = provider
        .deployment_ref(&selected.resource.provider_id)
        .unwrap();
    assert_eq!(
        provider.start(&reference).await.unwrap().state,
        DeploymentState::Ready
    );
    assert_eq!(
        provider.status(&reference).await.unwrap().state,
        DeploymentState::Ready
    );
    assert_eq!(
        provider
            .stop(&reference)
            .await
            .unwrap_err()
            .downcast_ref::<ProviderFailure>()
            .unwrap()
            .error
            .code,
        ErrorCode::UnsupportedOperation
    );
    provider.delete(&reference).await.unwrap();
    let requests = mock.requests.lock().await;
    assert_eq!(requests.len(), 7);
    assert!(requests.iter().all(|(method, _, _)| *method == Method::GET));
    assert_eq!(
        requests[1].1.path(),
        "/v1/model_apis/zai-org%2FGLM-5.3-Flash"
    );
    task.abort();
}

#[tokio::test]
async fn hosted_selection_checks_current_team_access_and_pinned_identities() {
    for body in [
        json!({"name":"different","team_details":[{"team_id":"team-123"}]}),
        json!({"name":"zai-org/GLM-5.3-Flash","team_details":[],"org_details":{}}),
        json!({"name":"zai-org/GLM-5.3-Flash","team_details":[{"team_id":"../bad"}]}),
    ] {
        let (provider, mock, task) = server(vec![
            (StatusCode::OK, json!({"org_id":"org-123"})),
            (StatusCode::OK, body),
        ])
        .await;
        assert!(
            provider
                .create(&InferenceDeploymentSpec {
                    name: "selection".into(),
                    model: "zai-org/GLM-5.3-Flash".into(),
                    configuration: json!({})
                })
                .await
                .is_err()
        );
        assert_eq!(mock.requests.lock().await.len(), 2);
        task.abort();
    }
    let (provider, mock, task) =
        server(vec![(StatusCode::OK, json!({"org_id":"org-other"}))]).await;
    let reference = provider
        .deployment_ref("model-apis/org-123/models/zai-org/GLM-5.3-Flash")
        .unwrap();
    assert!(provider.delete(&reference).await.is_err());
    assert_eq!(mock.requests.lock().await.len(), 1);
    assert!(provider.deployment_ref("model-apis/../models/foo").is_err());
    task.abort();
}

#[tokio::test]
async fn explicit_hosted_selection_accepts_legacy_metadata_without_changing_dedicated_creation() {
    let (provider, mock, task) = server(vec![
        (StatusCode::OK, json!({"org_id":"org-123"})),
        (
            StatusCode::OK,
            json!({"name":"org/custom","org_details":{"added_at":"2026-01-01"}}),
        ),
    ])
    .await;
    let selected = provider
        .create(&InferenceDeploymentSpec {
            name: "custom".into(),
            model: "org/custom".into(),
            configuration: json!({"kind":"hosted"}),
        })
        .await
        .unwrap();
    assert_eq!(selected.inference_model, "org/custom");
    assert_eq!(selected.state, DeploymentState::Ready);
    assert_eq!(mock.requests.lock().await.len(), 2);
    task.abort();
}

#[test]
fn http_diagnostics_preserve_safe_metadata_and_bound_retry_hints() {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("retry-after", "7".parse().unwrap());
    headers.insert("x-request-id", "request_42".parse().unwrap());
    let failure = http_error(StatusCode::TOO_MANY_REQUESTS, &headers)
        .downcast::<ProviderFailure>()
        .unwrap();
    assert_eq!(failure.diagnostics.reason, "rate_limited");
    assert_eq!(failure.diagnostics.upstream_status, Some(429));
    assert_eq!(failure.diagnostics.retry_after_ms, Some(7000));
    assert_eq!(failure.diagnostics.context["request_id"], "request_42");
    assert!(!failure.error.retryable);
    failure.validate().unwrap();
    headers.insert("retry-after", "604801".parse().unwrap());
    headers.insert("x-request-id", "private prompt/token".parse().unwrap());
    let failure = http_error(StatusCode::BAD_GATEWAY, &headers)
        .downcast::<ProviderFailure>()
        .unwrap();
    assert_eq!(failure.diagnostics.retry_after_ms, None);
    assert!(failure.diagnostics.context.is_empty());
}

#[tokio::test]
async fn catalog_discovers_authorized_hosted_and_pinned_dedicated_models_read_only() {
    let (provider, mock, task) = server(vec![
        (StatusCode::OK,json!({"org_id":"org-test"})),
        (StatusCode::OK,json!({"items":[
            {"name":"hosted-chat","display_name":"Hosted chat","context_length":32768,"team_details":[{"team_id":"team-a"}]},
            {"name":"not-added","context_length":32768,"team_details":[]}
        ],"pagination":{"has_more":true,"cursor":"next & cursor"}})),
        (StatusCode::OK,json!({"items":[],"pagination":{"has_more":false}})),
        (StatusCode::OK,json!({"models":[{"id":"model-a","name":"Dedicated chat"}]})),
        (StatusCode::OK,json!({"deployments":[{"id":"version-a","status":"SCALED_TO_ZERO"},{"id":"version-stopped","status":"INACTIVE"}]})),
        (StatusCode::OK,json!({"config":{"bis_llm":{"config":{"served_model_name":"org/chat","engine_config":{"max_model_len":65536}}}}})),
    ]).await;
    let models = provider.list_models().await.unwrap();
    assert_eq!(
        models
            .iter()
            .map(|m| m.model.id.as_str())
            .collect::<Vec<_>>(),
        [
            "hosted-chat",
            "models/model-a/deployments/version-a/served-model/org/chat"
        ]
    );
    assert!(models.iter().all(|m| !m.deployment_required));
    assert_eq!(models[0].model.context_window, 32768);
    assert_eq!(models[1].model.context_window, 65536);
    let requests = mock.requests.lock().await;
    assert_eq!(requests.len(), 6);
    assert!(
        requests
            .iter()
            .all(|(method, _, body)| *method == Method::GET && body.is_null())
    );
    assert_eq!(
        requests[2].1.query(),
        Some("limit=100&cursor=next+%26+cursor")
    );
    assert_eq!(
        requests[5].1.path(),
        "/v1/models/model-a/deployments/version-a/config"
    );
    task.abort();
}

#[tokio::test]
async fn catalog_rejects_pagination_loops_invalid_limits_and_account_drift() {
    for page in [
        json!({"items":[],"pagination":{"has_more":true}}),
        json!({"items":[{"name":"chat","context_length":0,"team_details":[{"team_id":"team-a"}]}],"pagination":{"has_more":false}}),
        json!({"items":[{"name":"chat","context_length":4096,"team_details":[{}]}],"pagination":{"has_more":false}}),
    ] {
        let (provider, _, task) = server(vec![
            (StatusCode::OK, json!({"org_id":"org-test"})),
            (StatusCode::OK, page),
        ])
        .await;
        assert!(provider.list_models().await.is_err());
        task.abort();
    }
    let (provider, mock, task) =
        server(vec![(StatusCode::OK, json!({"org_id":"different"}))]).await;
    let provider = provider.with_organization(Some("expected".into())).unwrap();
    assert!(provider.list_models().await.is_err());
    assert_eq!(mock.requests.lock().await.len(), 1);
    task.abort();
    let page = json!({"items":[],"pagination":{"has_more":true,"cursor":"same"}});
    let (provider, mock, task) = server(vec![
        (StatusCode::OK, json!({"org_id":"org-test"})),
        (StatusCode::OK, page.clone()),
        (StatusCode::OK, page),
    ])
    .await;
    assert!(provider.list_models().await.is_err());
    assert_eq!(mock.requests.lock().await.len(), 3);
    task.abort();
}

#[tokio::test]
async fn catalog_supports_keys_without_dedicated_management_permissions() {
    let (provider, mock, task) = server(vec![
        (StatusCode::OK,json!({"org_id":"org-test"})),
        (StatusCode::OK,json!({"items":[{"name":"hosted-chat","context_length":32768,"team_details":[{"team_id":"team-a"}]}],"pagination":{"has_more":false}})),
        (StatusCode::FORBIDDEN,json!({"error":"private-upstream-text"})),
    ]).await;
    let models = provider.list_models().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].model.id, "hosted-chat");
    assert_eq!(mock.requests.lock().await.len(), 3);
    task.abort();
}

#[tokio::test]
async fn inference_response_can_exceed_the_former_local_buffer_limit() {
    let content = "x".repeat(2 * 1024 * 1024);
    let mut reply = chat_reply();
    reply["choices"][0]["message"]["content"] = json!(content);
    let (provider, _, task) = server(vec![(StatusCode::OK, reply)]).await;
    let response = provider
        .infer(&request(
            "org/model",
            json!({"messages":[{"role":"user","content":"hi"}]}),
        ))
        .await
        .unwrap();
    assert_eq!(response.output["message"]["content"], content);
    task.abort();
}
