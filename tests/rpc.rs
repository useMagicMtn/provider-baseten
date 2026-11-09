#![cfg(feature = "plugin")]
use magicmtn_sdk::plugin::{
    ErrorCode, Operation, Outcome, PROTOCOL_VERSION, Request, Response, Value,
};
use magicmtn_sdk::{InferenceDeploymentRef, InferenceDeploymentSpec};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn credential_free_handshake_and_lifecycle_dispatch_over_persistent_rpc() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_magicmtn-provider-baseten"))
        .env_remove("BASETEN_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let operations = [
        Operation::Describe,
        Operation::InferenceDeploymentCreate {
            spec: InferenceDeploymentSpec {
                name: "example".into(),
                model: "org/model".into(),
                configuration: serde_json::json!({"kind":"bis_llm",
                    "resources":{"accelerator":"H100:1","use_gpu":true},
                    "llm_config":{"engine_backend":"vllm","checkpoint_name":"org/model","model_name":"org/model"}}),
            },
        },
        Operation::InferenceDeploymentStatus {
            resource: InferenceDeploymentRef {
                provider_id: "models/abc123/deployments/def456/served-model/org/model".into(),
            },
        },
        Operation::Shutdown,
    ];
    let mut stdin = child.stdin.take().unwrap();
    for (i, operation) in operations.into_iter().enumerate() {
        serde_json::to_writer(
            &mut stdin,
            &Request {
                id: i as u64 + 1,
                protocol_version: PROTOCOL_VERSION,
                provider: "baseten".into(),
                operation,
            },
        )
        .unwrap();
        stdin.write_all(b"\n").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let responses: Vec<Response> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(responses.len(), 4);
    for (i, response) in responses.iter().enumerate() {
        assert_eq!(response.id, i as u64 + 1);
        assert_eq!(response.provider, "baseten");
        assert_eq!(response.protocol_version, PROTOCOL_VERSION);
    }
    let Outcome::Ok(Value::Description(manifest)) = &responses[0].outcome else {
        panic!("missing manifest")
    };
    assert_eq!(
        manifest.capabilities.inference_deployment_operations.len(),
        5
    );
    let Outcome::Error(error) = &responses[1].outcome else {
        panic!("missing creation credential error")
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(error.message.contains("BASETEN_API_KEY"));
    let Outcome::Error(error) = &responses[2].outcome else {
        panic!("missing credential error")
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(error.message.contains("BASETEN_API_KEY"));
    assert!(matches!(responses[3].outcome, Outcome::Ok(Value::Done)));
}

#[tokio::test]
async fn sdk_host_accepts_combined_manifest_and_gates_unsupported_operations() {
    use magicmtn_provider_framework::host::Client;
    use std::{path::Path, time::Duration};
    let client = Client::start(
        Path::new(env!("CARGO_BIN_EXE_magicmtn-provider-baseten")),
        "baseten",
    )
    .await
    .unwrap();
    assert_eq!(
        client
            .manifest
            .capabilities
            .inference_deployment_operations
            .len(),
        5
    );
    let error = client
        .call(
            Operation::InferenceDeploymentCreate {
                spec: InferenceDeploymentSpec {
                    name: "example".into(),
                    model: "org/model".into(),
                    configuration: serde_json::json!({}),
                },
            },
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<magicmtn_sdk::plugin::ProviderError>()
            .unwrap()
            .code,
        ErrorCode::InvalidRequest
    );
    assert!(
        client
            .call(
                Operation::SandboxCreate {
                    template: "unused".into(),
                    ttl_seconds: None,
                },
                Duration::from_secs(1)
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("does not support")
    );
    // Deliberately invalid scope: proves lifecycle dispatch without any HTTP call.
    let error = client
        .call(
            Operation::InferenceDeploymentStart {
                resource: InferenceDeploymentRef {
                    provider_id: "invalid".into(),
                },
            },
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<magicmtn_sdk::plugin::ProviderError>()
            .unwrap()
            .code,
        ErrorCode::InvalidRequest
    );
    client.shutdown().await;
}
