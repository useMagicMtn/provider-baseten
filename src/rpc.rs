//! Persistent legacy RPC and credential-aware setup share one workload dispatcher.
use anyhow::{Result, bail};
use magicmtn_provider_baseten::{BasetenProvider, VERSION, capabilities};
use magicmtn_provider_framework::MAX_MESSAGE_BYTES;
use magicmtn_sdk::{
    InferenceBackend, InferenceDeploymentBackend, plugin::*, provider_setup::ProviderSetup,
};
use std::io::{BufRead, Read, Write};

fn manifest(protocol: u32) -> ProviderManifest {
    let mut capabilities = capabilities();
    if protocol == PROTOCOL_VERSION {
        capabilities.setup = None;
        capabilities.inference_models.clear();
    }
    ProviderManifest {
        credential: is_credential_protocol(protocol).then(BasetenProvider::credential_spec),
        manifest_version: MANIFEST_VERSION,
        provider_version: VERSION.into(),
        capabilities,
    }
}

pub async fn run() -> Result<()> {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut protocol = None;
    let mut backend = None;
    loop {
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        if input
            .by_ref()
            .take(MAX_MESSAGE_BYTES + 1)
            .read_until(b'\n', &mut bytes)?
            == 0
        {
            return Ok(());
        }
        if bytes.len() as u64 > MAX_MESSAGE_BYTES || !bytes.ends_with(b"\n") {
            bail!("invalid or oversized RPC frame");
        }
        if protocol.is_none() {
            if let Ok(startup) = serde_json::from_slice::<ProviderStartupInput>(&bytes) {
                drop(bytes);
                if !is_credential_protocol(startup.protocol_version)
                    || startup.id != 1
                    || startup.provider != "baseten"
                    || (startup.verify_account && startup.credential.is_none())
                {
                    bail!("provider startup protocol or identity mismatch");
                }
                let discovery = startup.credential.is_none();
                let verification = startup.verify_account;
                let prepared = async {
                    if let Some(credential) = startup.credential {
                        let provider = BasetenProvider::from_credential(credential)?;
                        if verification {
                            return provider.verify_account().await.map(Value::VerifiedAccount);
                        }
                        backend = Some(provider);
                    }
                    Ok(Value::Description(manifest(startup.protocol_version)))
                }
                .await;
                let failed = prepared.is_err();
                write_response(
                    &mut output,
                    Response {
                        id: startup.id,
                        protocol_version: startup.protocol_version,
                        provider: "baseten".into(),
                        outcome: match prepared {
                            Ok(value) => Outcome::Ok(value),
                            Err(error) if is_diagnostic_protocol(startup.protocol_version) => {
                                failure_outcome(&error, startup.protocol_version, true)
                            }
                            Err(_) => Outcome::Error(ProviderError {
                                code: ErrorCode::Internal,
                                retryable: false,
                                message: "provider credential initialization failed".into(),
                            }),
                        },
                    },
                )?;
                if discovery || verification || failed {
                    return Ok(());
                }
                protocol = Some(startup.protocol_version);
                continue;
            }
            protocol = Some(PROTOCOL_VERSION);
        }
        let request: Request = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid provider RPC frame"))?;
        drop(bytes);
        if Some(request.protocol_version) != protocol || request.provider != "baseten" {
            bail!("provider protocol or identity mismatch");
        }
        let manifest = manifest(request.protocol_version);
        let supported = manifest.capabilities.supports(&request.operation);
        let shutdown = matches!(request.operation, Operation::Shutdown);
        let result = match request.operation {
            Operation::Describe => Ok(Value::Description(manifest)),
            Operation::Shutdown => Ok(Value::Done),
            _ if !supported => Err(anyhow::anyhow!("unsupported operation")),
            operation => {
                if backend.is_none() {
                    backend = Some(BasetenProvider::from_env()?);
                }
                dispatch(backend.as_ref().unwrap(), operation).await
            }
        };
        let outcome = match result {
            Ok(value) => Outcome::Ok(value),
            Err(error) => failure_outcome(&error, request.protocol_version, supported),
        };
        write_response(
            &mut output,
            Response {
                id: request.id,
                protocol_version: request.protocol_version,
                provider: "baseten".into(),
                outcome,
            },
        )?;
        if shutdown {
            return Ok(());
        }
    }
}

async fn dispatch(backend: &BasetenProvider, operation: Operation) -> Result<Value> {
    match operation {
        Operation::ProviderConfigure { options } => backend
            .configure(&options)
            .await
            .map(Value::ConfiguredConnection),
        Operation::InferenceModelsList => backend.list_models().await.map(Value::InferenceModels),
        Operation::Infer { request } => backend.infer(&request).await.map(Value::Inference),
        Operation::InferenceDeploymentCreate { spec } => {
            backend.create(&spec).await.map(Value::InferenceDeployment)
        }
        Operation::InferenceDeploymentStart { resource } => backend
            .start(&resource)
            .await
            .map(Value::InferenceDeployment),
        Operation::InferenceDeploymentStatus { resource } => backend
            .status(&resource)
            .await
            .map(Value::InferenceDeployment),
        Operation::InferenceDeploymentStop { resource } => backend
            .stop(&resource)
            .await
            .map(Value::InferenceDeployment),
        Operation::InferenceDeploymentDelete { resource } => {
            backend.delete(&resource).await.map(|()| Value::Done)
        }
        _ => bail!("unsupported operation"),
    }
}

fn write_response(output: &mut impl Write, response: Response) -> Result<()> {
    let bytes = serde_json::to_vec(&response)?;
    if bytes.len() as u64 >= MAX_MESSAGE_BYTES {
        bail!("provider result exceeds message limit");
    }
    output.write_all(&bytes)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

fn failure_outcome(error: &anyhow::Error, protocol: u32, supported: bool) -> Outcome {
    if let Some(failure) = error.downcast_ref::<ProviderFailure>()
        && failure.validate().is_ok()
    {
        return if is_diagnostic_protocol(protocol) {
            Outcome::Failure(failure.clone())
        } else {
            Outcome::Error(failure.error.clone())
        };
    }
    let error = ProviderError {
        code: if supported {
            ErrorCode::Internal
        } else {
            ErrorCode::UnsupportedOperation
        },
        retryable: false,
        message: "Baseten provider operation failed".into(),
    };
    if is_diagnostic_protocol(protocol) {
        Outcome::Failure(ProviderFailure {error,diagnostics:ProviderDiagnostics {reason:if supported {"operation_failed"} else {"unsupported_operation"}.into(),action:Some("Check the configured Baseten organization, provider credentials, and supported operation; inspect resource state before retrying.".into()),upstream_status:None,retry_after_ms:None,context:Default::default()}})
    } else {
        Outcome::Error(error)
    }
}
