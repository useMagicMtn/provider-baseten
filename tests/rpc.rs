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
        Operation::InferenceModelsList,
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
    assert_eq!(responses.len(), 5);
    for (i, response) in responses.iter().enumerate() {
        assert_eq!(response.id, i as u64 + 1);
        assert_eq!(response.provider, "baseten");
        assert_eq!(response.protocol_version, PROTOCOL_VERSION);
    }
    let Outcome::Ok(Value::Description(manifest)) = &responses[0].outcome else {
        panic!("missing manifest")
    };
    assert!(manifest.capabilities.inference_models.is_empty());
    assert!(manifest.capabilities.setup.is_none());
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
    let Outcome::Error(error) = &responses[3].outcome else {
        panic!("missing catalog credential error");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(error.message.contains("BASETEN_API_KEY"));
    assert!(manifest.capabilities.inference_model_discovery);
    assert!(matches!(responses[4].outcome, Outcome::Ok(Value::Done)));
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

fn broker_frames(
    startup: serde_json::Value,
    operations: Vec<Operation>,
) -> (Vec<Response>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_magicmtn-provider-baseten"))
        .env("BASETEN_API_KEY", "invalid\nambient-key")
        .env_remove("MAGICMTN_BASETEN_ORGANIZATION_ID")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    serde_json::to_writer(&mut input, &startup).unwrap();
    input.write_all(b"\n").unwrap();
    for (index, operation) in operations.into_iter().enumerate() {
        serde_json::to_writer(
            &mut input,
            &Request {
                id: index as u64 + 2,
                protocol_version: 2,
                provider: "baseten".into(),
                operation,
            },
        )
        .unwrap();
        input.write_all(b"\n").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("ambient-key"));
    assert!(!text.contains("broker-secret"));
    (
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn broker_discovery_is_offline_and_does_not_read_ambient_keys() {
    let (responses, stderr) = broker_frames(
        serde_json::json!({"id":1,"protocol_version":2,"provider":"baseten","credential":null,"verify_account":false}),
        vec![],
    );
    assert!(stderr.is_empty());
    let Outcome::Ok(Value::Description(manifest)) = &responses[0].outcome else {
        panic!("missing manifest")
    };
    assert_eq!(
        manifest.credential,
        Some(magicmtn_provider_baseten::BasetenProvider::credential_spec())
    );
    assert_eq!(
        manifest.capabilities.setup,
        Some(magicmtn_provider_baseten::setup_spec())
    );
    assert!(manifest.capabilities.inference_models.is_empty());
    assert!(manifest.capabilities.inference_model_discovery);
    assert_eq!(
        manifest.provider_version,
        magicmtn_provider_baseten::VERSION
    );
}

#[test]
fn admitted_broker_credentials_dispatch_setup_and_lifecycle_without_ambient_fallback() {
    let (responses, _) = broker_frames(
        serde_json::json!({"id":1,"protocol_version":2,"provider":"baseten","credential":{"BASETEN_API_KEY":"broker-secret"},"verify_account":false}),
        vec![
            Operation::ProviderConfigure {
                options: [("unknown".into(), "value".into())].into(),
            },
            Operation::InferenceDeploymentStart {
                resource: InferenceDeploymentRef {
                    provider_id: "invalid".into(),
                },
            },
            Operation::Describe,
            Operation::Shutdown,
        ],
    );
    assert_eq!(responses.len(), 5);
    for response in &responses {
        assert_eq!(response.protocol_version, 2);
    }
    assert!(matches!(
        responses[0].outcome,
        Outcome::Ok(Value::Description(_))
    ));
    for response in &responses[1..3] {
        assert!(matches!(response.outcome, Outcome::Error(_)));
    }
    assert!(matches!(
        responses[3].outcome,
        Outcome::Ok(Value::Description(_))
    ));
    assert!(matches!(responses[4].outcome, Outcome::Ok(Value::Done)));
    for credential in [
        serde_json::json!({}),
        serde_json::json!({"BASETEN_API_KEY":"broker-secret","EXTRA":"bad"}),
        serde_json::json!({"BASETEN_API_KEY":""}),
    ] {
        let (responses, _) = broker_frames(
            serde_json::json!({"id":1,"protocol_version":2,"provider":"baseten","credential":credential,"verify_account":false}),
            vec![],
        );
        let Outcome::Error(error) = &responses[0].outcome else {
            panic!("missing startup error")
        };
        assert_eq!(error.message, "provider credential initialization failed");
    }
}

#[tokio::test]
#[ignore = "requires ./package.sh and the approved LICENSE to build an archive"]
async fn maintainer_archive_runs_with_current_sdk_host() {
    use magicmtn_provider_framework::host::Registry;
    use std::{path::Path, time::Duration};
    let root = tempfile::tempdir().unwrap();
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "dist/baseten-{}-{}-{}.tar.gz",
        magicmtn_provider_baseten::VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    let registry = Registry::new(root.path().to_path_buf()).unwrap();
    let installed = registry
        .install(&std::fs::read(archive).unwrap())
        .await
        .unwrap();
    assert_eq!(
        installed.package.protocol_version,
        magicmtn_sdk::plugin::DIAGNOSTIC_PROTOCOL_VERSION
    );
    assert_eq!(
        installed.manifest.provider_version,
        magicmtn_provider_baseten::VERSION
    );
    assert_eq!(
        installed.manifest.credential,
        Some(magicmtn_provider_baseten::BasetenProvider::credential_spec())
    );
    assert_eq!(
        installed.manifest.capabilities.setup,
        Some(magicmtn_provider_baseten::setup_spec())
    );
    assert!(installed.manifest.capabilities.inference_models.is_empty());
    assert!(installed.manifest.capabilities.inference_model_discovery);
    // Installation discovers the provider without credentials or HTTP. Workload
    // admission requires an explicitly prepared credential bundle.
    assert!(
        registry
            .call(
                &installed.pin(),
                "archive-test",
                Operation::Describe,
                Duration::from_secs(2)
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("prepared credential")
    );
}

#[test]
fn structured_errors_survive_credentialed_protocol_four() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_magicmtn-provider-baseten"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input,"{}",serde_json::json!({"id":1,"protocol_version":4,"provider":"baseten","credential":{"BASETEN_API_KEY":"fixture-secret"},"verify_account":false})).unwrap();
    for (i, operation) in [
        Operation::InferenceDeploymentStatus {
            resource: InferenceDeploymentRef {
                provider_id: "invalid".into(),
            },
        },
        Operation::Shutdown,
    ]
    .into_iter()
    .enumerate()
    {
        serde_json::to_writer(
            &mut input,
            &Request {
                id: i as u64 + 2,
                protocol_version: 4,
                provider: "baseten".into(),
                operation,
            },
        )
        .unwrap();
        writeln!(input).unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("fixture-secret"));
    let replies: Vec<Response> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let Outcome::Failure(failure) = &replies[1].outcome else {
        panic!("missing structured error")
    };
    assert_eq!(failure.diagnostics.reason, "invalid_request");
    failure.validate().unwrap();
}

#[test]
fn long_context_request_passes_the_rpc_frame_boundary() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_magicmtn-provider-baseten"))
        .env_remove("AWS_ACCESS_KEY_ID")
        .env_remove("AWS_SECRET_ACCESS_KEY")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = serde_json::json!({"id":1,"provider":"baseten","protocol_version":1,
        "operation":{"name":"infer","arguments":{"request":{"task":"frame-check",
            "model":{"model":"fixture","parameters":{}},
            "input":{"messages":[{"role":"user","content":"context ".repeat(700_000)}]}}}}});
    let bytes = serde_json::to_vec(&request).unwrap();
    assert!(bytes.len() > 4 * 1024 * 1024);
    let mut input = child.stdin.take().unwrap();
    input.write_all(&bytes).unwrap();
    input.write_all(b"\n").unwrap();
    drop(input);
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(response["id"], 1);
    assert!(response["outcome"].get("error").is_some());
}

#[test]
fn configured_host_limit_is_used_by_the_dispatcher() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_magicmtn-provider-baseten"))
        .env("MAGICMTN_RPC_MAX_MESSAGE_BYTES", "4096")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = serde_json::json!({"id":1,"provider":"baseten","protocol_version":1,
        "operation":{"name":"infer","arguments":{"request":{"task":"frame-check",
            "model":{"model":"fixture","parameters":{}},
            "input":{"messages":[{"role":"user","content":"context ".repeat(1000)}]}}}}});
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{request}").unwrap();
    drop(input);
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("invalid or oversized RPC frame"));
}
