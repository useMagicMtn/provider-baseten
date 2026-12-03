# Baseten provider usage

## Connection setup

The current SDK host sends a private credential bundle containing exactly `BASETEN_API_KEY` through protocol v2 startup. Discovery requires no key, reads no ambient key, and calls no upstream service. Explicit setup verifies your organization with authenticated `GET /v1/organizations/me`, then returns its stable `org_id` and `MAGICMTN_BASETEN_ORGANIZATION_ID` as a `ConfiguredConnection`.

```sh
magic provider configure baseten --secret-file ./baseten-credentials.json
```

Use `--option organization_id=ORG_ID` to require a specific organization. Reconfiguration preserves an existing organization identity, and credential verification rejects a key belonging to another organization. Setup performs read-only checks and allocates no serving resources. Give the key permission to read its organization and the Model APIs or dedicated resources you intend to use. Credentials remain separate from the saved nonsecret settings.

The library, deployment CLI, and legacy protocol v1 use `BASETEN_API_KEY` from the provider host. Protocol v2 uses only the admitted bundle. Normal startup constructs the client locally; account verification runs during explicit setup or verification startup. The provider retains both RPC protocols, public constructors, dedicated reference formats, and deployment CLI commands. Legacy v1 discovery omits setup and model-choice extensions so earlier SDK hosts can read the manifest.

## Select a hosted model

The provider supplies authorized model choices at runtime through the SDK discovery operation. Model selection is separate from account setup.

Discovered hosted models are directly callable. To create an explicit hosted binding through the SDK deployment interface, pass `{"kind":"hosted"}`. The provider reads the Model API metadata and checks its identity and authorized team access, then returns `ready` with the original inference slug. Start and status repeat read-only checks. Deletion releases the host's selection while preserving the shared Model API. Hosted stop is explicitly unsupported because shared capacity is managed by Baseten.

Hosted selection references are `model-apis/<organization-id>/models/<model-slug>`. They are scoped to the authenticated organization. The provider uses its fixed inference endpoint and ignores upstream endpoint URLs. Dedicated deployment creation still requires an explicit `bis_llm` or `library_listing` specification and retains its capacity lifecycle and deletion scope.

The [Management API reference](https://docs.baseten.co/reference/management-api/overview) and [OpenAPI specification](https://api.baseten.co/v1/spec) describe organization identity, Model API metadata, and current team access fields. Selection uses `team_details`; older metadata responses with `org_details` remain accepted when the team field is absent.

## Credentials and inference

Set `BASETEN_API_KEY` in the environment of the provider host or calling terminal. Restart a long-running host after changing its environment. Keep keys out of model registrations, deployment specifications, command-line arguments, archives, and logs. Lifecycle operations need workspace management permissions in addition to inference access.

Provider inspection (`describe`) requires no credentials or network access. Missing credentials fail when an operation needs them; an explicitly empty or malformed key fails construction. 

A hosted model configuration uses its Baseten slug:

```json
{
  "model": "zai-org/GLM-5.3-Flash",
  "provider": "baseten",
  "version": null,
  "parameters": { "temperature": 0, "max_tokens": 1024 }
}
```

Use this model configuration in a registration. Check the Baseten catalog and workspace access before selecting a model. Hosted Model APIs use shared serving capacity. For dedicated inference, use the full pinned reference described below; keep the separate `version` field null.

Chat accepts `temperature`, `top_p`, `top_k`, `min_p`, `max_tokens`, `stop`, `presence_penalty`, `frequency_penalty`, `repetition_penalty`, `seed`, `response_format`, `tool_choice`, `parallel_tool_calls`, and `reasoning_effort`. Support varies by model; Baseten validates values. Unknown parameters and overrides of messages, tools, model identity, input, streaming, or choice count are rejected.

The shared task schema is `{"messages":[...],"tools":[...]}` → `{"message":...,"usage":...,"finish_reason":...}`. Tool-call IDs and reasoning content survive subsequent turns, and function arguments are normalized to JSON strings. Native Truss `/predict` payloads, streaming, embeddings, image/audio tasks, training, and arbitrary container execution are unsupported. Sandbox tools use the harness's separately selected compute provider.

The executable uses fixed HTTPS endpoints:

| Operation      | Endpoint                                                                                      |
| -------------- | --------------------------------------------------------------------------------------------- |
| Hosted chat    | `https://inference.baseten.co/v1/chat/completions`                                            |
| Management     | `https://api.baseten.co/v1/...`                                                               |
| Dedicated chat | `https://model-<model-id>.api.baseten.co/deployment/<deployment-id>/sync/v1/chat/completions` |

Requests use Bearer authentication. Redirects are disabled, response buffering follows the SDK host's message budget, and upstream errors omit raw response bodies and transport details. Inference has a 120-second request timeout; creation has 60 seconds; other management requests have 30 seconds. No inference or lifecycle requests are automatically replayed, including rate-limit and cold-start failures.

## Dedicated resource references

An existing OpenAI-compatible deployment is identified by:

```text
models/<model-id>/deployments/<deployment-id>/served-model/<served-model-name>
```

Use this identifier as both `InferenceDeploymentRef.provider_id` and `ModelConfiguration.model`. The provider pins the deployment ID and sends only the served model name in the upstream request body.

Model/deployment IDs must be ASCII alphanumeric, at most 63 characters. Served model names accept alphanumeric characters, hyphens, underscores, periods, and slash-separated segments; traversal and URLs are rejected. The `models/` and `model-resources/` prefixes are reserved. Regional, private-host, and custom-domain inference routes are unsupported.

Creation returns a different reference:

```text
model-resources/<model-id>/deployments/<deployment-id>/served-model/<served-model-name>
```

**Deletion scope depends on the prefix.** `models/...` deletes only the pinned deployment; it never falls back to deleting the model if Baseten rejects that operation. `model-resources/...` deletes the whole model and all its deployments, including versions added later. Preserve the exact returned reference. Possession of a reference does not confer authorization; the API key's permissions apply.

## Provisioning

`InferenceDeploymentSpec.name` is the caller-chosen model name used to reconcile uncertain creation. `model` is the upstream served model name. `configuration.kind` selects one of two workflows:

| Kind              | Required configuration                                              | Optional configuration                                                                                 |
| ----------------- | ------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------ |
| `bis_llm`         | Nonempty `resources` hardware object and `llm_config` engine object | `weights`, `autoscaling_settings`, `team_id`, `region`, `llm_version`, `additional_autoscaling_config` |
| `library_listing` | `lab_display_name`, `user_defined_listing_id`                       | `team_id`                                                                                              |

For BIS-LLM, `llm_config` requires `engine_backend` (`vllm` or `trtllm`) or an explicit `gpuTRTImage`, plus `checkpoint_name` and `model_name`. The provider sets `served_model_name` to `spec.model` and rejects a conflicting value. Engine-specific settings are forwarded for Baseten validation. Each weight requires a `source` and absolute `mount_location`.

Initial autoscaling defaults to min/max one. Accepted settings are `min_replica`, `max_replica`, `autoscaling_window`, `scale_down_delay`, `concurrency_target`, `target_utilization_percentage`, `target_in_flight_tokens`, and `max_scale_down_rate`. Bounds require `0 <= min_replica <= max_replica` and `max_replica > 0`. A zero minimum permits traffic-driven wakeup; it is not an explicit stop. BIS-LLM uses `POST /v1/llm_models`, or its team-scoped equivalent. Region selects placement, not an alternative inference hostname.

Model Labs listing creation uses `POST /v1/models`, or its team-scoped equivalent, with a `library_listing` source. The workspace must have listing access. Baseten selects hardware and initial scaling; this workflow accepts no hardware overrides. `spec.model` must match the listing's served model name.

Unknown outer configuration fields are rejected. Keep provisioning configuration free of secrets. Arbitrary local Truss packaging/upload is unsupported; deploy those builds through Baseten tooling, then connect using a `models/...` reference.

Build and submit a specification:

```sh
cargo build --release --locked
target/release/magicmtn-provider-baseten deployment create \
  --spec examples/qwen-bis-llm.json > dedicated-resource.json
```

The [example](examples/qwen-bis-llm.json) requests a vLLM-backed Qwen deployment on one H100; verify account capacity and engine/model compatibility before using it. CLI specification files are limited to 1 MiB.

**Creation can immediately allocate billable compute.** It returns `creating` after acceptance, without waiting. Save the returned `resource.provider_id` before polling, and use `inference_model` in the model registration. A name is a reconciliation aid, not an idempotency key. After a lost response, inspect Baseten by the chosen name before retrying; the provider never automatically retries or deletes an uncertain creation.

## Lifecycle controls and ownership

Set `RESOURCE` to the exact non-secret provider reference, then use:

```sh
target/release/magicmtn-provider-baseten deployment status "$RESOURCE"
target/release/magicmtn-provider-baseten deployment wait "$RESOURCE" --state ready --timeout-seconds 900
target/release/magicmtn-provider-baseten deployment stop "$RESOURCE" --wait
target/release/magicmtn-provider-baseten deployment start "$RESOURCE" --wait
# Delete only when the reference's deletion scope is intended:
target/release/magicmtn-provider-baseten deployment delete "$RESOURCE" --wait
```

Start activates the deployment, then sets `min_replica=1` and `max_replica=1`. This holds one replica active and billable; a replica can contain several GPUs. If the autoscaling update fails after activation, capacity may remain active. Inspect actual settings before retrying; no implicit rollback occurs.

Stop deactivates the pinned deployment, releasing capacity and preventing inference-driven wakeup. Configuration remains for restart. It does not restore earlier autoscaling settings. Deletion uses the prefix-dependent scope above, without force.

Mutations request transitions; status and waits confirm completion:

| Baseten status                                                          | SDK state                                             |
| ----------------------------------------------------------------------- | ----------------------------------------------------- |
| `BUILDING`                                                              | `creating`                                            |
| `DEPLOYING`, `LOADING_MODEL`, `UPDATING`, `WAKING_UP`                   | `starting`                                            |
| `ACTIVE` with positive active replicas                                  | `ready`; otherwise `starting`                         |
| `DEACTIVATING`                                                          | `stopping`                                            |
| `INACTIVE` with confirmed zero replicas                                 | `stopped`; otherwise `stopping`                       |
| `BUILD_FAILED`, `BUILD_STOPPED`, `DEPLOY_FAILED`, `UNHEALTHY`, `FAILED` | `failed`                                              |
| HTTP 404                                                                | `deleted`; model resources also require model absence |
| `SCALED_TO_ZERO` or unfamiliar status                                   | `unknown`                                             |

A missing pinned deployment with a surviving model resource reports `failed`. Status checks identity and replica counts; it does not perform a generation request or validate the served model name against the running server.

Wait states are `ready`, `stopped`, and `deleted`. The CLI defaults to 600 seconds and accepts 1–3600 via `--timeout-seconds`. A failed wait, process exit, RPC shutdown, or ended MagicMtn session never stops or deletes serving capacity. Deployments can be shared across sessions. Persist resource IDs and explicitly reconcile uncertain operations; this provider maintains no durable resource inventory or session-owned cleanup.


Use a MagicMtn host with protocol v4 support for structured failures with HTTP status, safe request IDs, bounded Retry-After hints, and recovery guidance. Legacy v1/v2 clients retain the original error envelope.

## Model discovery and refresh

Runtime discovery verifies the configured organization and lists Model APIs added to authorized teams. It also reads existing active or scaled-to-zero BIS-LLM and Engine-Builder-LLM deployment configurations to recover their exact served-model selectors. Dedicated choices retain the full model/deployment identity. Discovery uses management API reads without contacting serving containers, creating capacity, or changing deployments. Context limits come from hosted metadata or engine configuration; missing limits use a conservative 4,096-token context budget and 1,024-token output budget.

MagicMtn caches the returned catalog per provider connection and refreshes it when the provider or connection changes. After changing model availability externally, request an explicit refresh with `POST /v1/provider-connections/{connection-id}/models/refresh` on your MagicMtn control plane, or `POST /v1/pi/catalog/refresh` on the local service. SDK hosts call `InferenceBackend::list_models()` or the `inference_models_list` RPC operation. Provider inspection with `describe` remains offline and credential-free.
