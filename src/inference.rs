//! Baseten text chat translation using MagicMtn task schemas.
use crate::{BasetenProvider, Target};
use anyhow::{Context, Result, bail, ensure};
use magicmtn_sdk::{BoxFuture, InferenceBackend, InferenceRequest, InferenceResponse};
use serde_json::{Value, json};
impl BasetenProvider {
    async fn infer_inner(&self, request: &InferenceRequest) -> Result<InferenceResponse> {
        ensure!(
            request
                .model
                .provider
                .as_deref()
                .is_none_or(|p| p == "baseten"),
            "incorrect inference provider"
        );
        ensure!(
            !request.model.model.trim().is_empty(),
            "model name required"
        );
        ensure!(
            request.model.version.is_none(),
            "put the serving version in the model name"
        );
        let target = Target::parse(&request.model.model)?;
        let mut body = if request.model.parameters.is_null() {
            json!({})
        } else {
            request.model.parameters.clone()
        };
        let parameters = body
            .as_object_mut()
            .context("model parameters must be an object")?;
        for key in ["model", "messages", "tools", "input", "stream", "n"] {
            ensure!(
                !parameters.contains_key(key),
                "model parameters cannot override {key}"
            );
        }
        let allowed: &[&str] = match request.task.as_str() {
            "chat" => &[
                "temperature",
                "top_p",
                "top_k",
                "min_p",
                "max_tokens",
                "stop",
                "presence_penalty",
                "frequency_penalty",
                "repetition_penalty",
                "seed",
                "response_format",
                "tool_choice",
                "parallel_tool_calls",
                "reasoning_effort",
            ],
            _ => return Err(crate::unsupported("unsupported Baseten inference task")),
        };
        ensure!(
            parameters.keys().all(|key| allowed.contains(&key.as_str())),
            "unsupported Baseten inference parameter"
        );
        body["model"] = json!(target.served_model());
        match request.task.as_str() {
            "chat" => {
                ensure!(
                    request.input.as_object().is_some_and(|o| o
                        .keys()
                        .all(|k| matches!(k.as_str(), "messages" | "tools"))),
                    "unsupported chat input field"
                );
                let input = magicmtn_sdk::chat::normalize_input(&request.input)?;
                let mut messages = input["messages"]
                    .as_array()
                    .context("chat messages required")?
                    .clone();
                ensure!(!messages.is_empty(), "chat messages required");
                for message in &mut messages {
                    if message["role"] == "tool" {
                        ensure!(
                            message["tool_call_id"]
                                .as_str()
                                .is_some_and(|id| !id.is_empty()),
                            "tool result requires a matching call ID"
                        );
                    }
                    if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut)
                    {
                        for call in calls {
                            call["function"].as_object_mut().unwrap().remove("index");
                        }
                    }
                }
                body["messages"] = json!(messages);
                if let Some(tools) = input.get("tools") {
                    ensure!(tools.is_array(), "tools must be an array");
                    if !tools.as_array().unwrap().is_empty() {
                        body["tools"] = tools.clone();
                    }
                }
                body["stream"] = json!(false);
            }
            task => bail!("unsupported inference task {task}"),
        };
        let raw = self.inference_post(&target, body).await?;
        let decoded = (|| -> Result<InferenceResponse> {
            let model = raw["model"]
                .as_str()
                .context("inference response model missing")?
                .to_owned();
            let output = {
                let choices = raw["choices"].as_array().context("chat choices required")?;
                ensure!(choices.len() == 1, "exactly one chat choice required");
                let mut message = magicmtn_sdk::chat::normalize_message(
                    &choices[0]["message"],
                    &format!(
                        "call_{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)?
                            .as_nanos()
                    ),
                )?;
                // Strip upstream metadata and expose the SDK function-call shape to the
                // harness while preserving reasoning_content for later turns.
                message.as_object_mut().unwrap().remove("tools");
                if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
                    for call in calls {
                        *call = json!({"id":call["id"],"type":"function",
                            "function":{"name":call["function"]["name"],
                                "arguments":call["function"]["arguments"]}});
                    }
                }
                ensure!(
                    message["role"] == "assistant",
                    "assistant response required"
                );
                ensure!(
                    message["content"].is_string(),
                    "assistant content must be text"
                );
                let finish = choices[0]["finish_reason"]
                    .as_str()
                    .context("chat finish reason required")?;
                ensure!(finish != "error", "Baseten failed during generation");
                json!({"message":message,"usage":raw.get("usage").cloned().unwrap_or(json!({})),"finish_reason":finish})
            };
            Ok(InferenceResponse { model, output })
        })();
        decoded.map_err(|_| crate::upstream("Baseten returned an invalid inference response"))
    }
}

impl InferenceBackend for BasetenProvider {
    fn list_models(&self) -> BoxFuture<'_, Vec<magicmtn_sdk::plugin::DiscoveredModel>> {
        Box::pin(async move {
            tokio::time::timeout(std::time::Duration::from_secs(25), self.discover_models())
                .await
                .map_err(|_| crate::upstream("Baseten model discovery timed out"))?
        })
    }

    fn infer<'a>(&'a self, request: &'a InferenceRequest) -> BoxFuture<'a, InferenceResponse> {
        Box::pin(async move {
            self.infer_inner(request)
                .await
                .map_err(crate::invalid_untyped)
        })
    }
}
