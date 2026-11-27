//! Persistent legacy RPC and credential-aware setup share one workload dispatcher.
use anyhow::{Result, bail};
use magicmtn_provider_baseten::{BasetenProvider, VERSION, capabilities};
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
        credential: (protocol == CREDENTIAL_PROTOCOL_VERSION)
            .then(BasetenProvider::credential_spec),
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
            .take(1024 * 1024 + 1)
            .read_until(b'\n', &mut bytes)?
            == 0
        {
            return Ok(());
        }
        if bytes.len() > 1024 * 1024 || !bytes.ends_with(b"\n") {
            bail!("invalid or oversized RPC frame");
        }
        if protocol.is_none() {
            if let Ok(startup) = serde_json::from_slice::<ProviderStartupInput>(&bytes) {
                drop(bytes);
                if startup.protocol_version != CREDENTIAL_PROTOCOL_VERSION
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
                    Ok(Value::Description(manifest(CREDENTIAL_PROTOCOL_VERSION)))
                }
                .await;
                let failed = prepared.is_err();
                write_response(
                    &mut output,
                    Response {
                        id: startup.id,
                        protocol_version: CREDENTIAL_PROTOCOL_VERSION,
                        provider: "baseten".into(),
                        outcome: match prepared {
                            Ok(value) => Outcome::Ok(value),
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
                protocol = Some(CREDENTIAL_PROTOCOL_VERSION);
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
            Err(error) => Outcome::Error(
                error
                    .downcast_ref::<ProviderError>()
                    .cloned()
                    .unwrap_or(ProviderError {
                        code: if supported {
                            ErrorCode::Internal
                        } else {
                            ErrorCode::UnsupportedOperation
                        },
                        retryable: false,
                        message: if supported {
                            "Baseten provider operation failed"
                        } else {
                            "operation is not supported"
                        }
                        .into(),
                    }),
            ),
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
    if bytes.len() >= 1024 * 1024 {
        bail!("provider result exceeds message limit");
    }
    output.write_all(&bytes)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}
