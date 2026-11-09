# Contributing

These instructions are for maintainers of the private Baseten provider used by MagicMtn Cloud.

## Development setup

Use a Rust toolchain supporting edition 2024 and a sibling `magicmtn` checkout containing its Rust SDK crates. Python 3.11+ is needed only for the packaging script.

```text
src/
  magicmtn/
  cloud/
  provider-baseten/
```

```sh
cp .cargo/config.toml.example .cargo/config.toml
cargo build --locked
```

Adjust the ignored config's SDK paths for a different layout. Cloud supplies its own SDK patches during release builds. Keep `Cargo.lock` committed and dependency updates deliberate. Cargo publication is disabled.

## Architecture

- `src/lib.rs`: provider construction, capabilities, HTTP transport, routing, resource identifiers, and sanitized errors.
- `src/inference.rs`: `InferenceBackend` for non-streaming chat and function tools.
- `src/provisioning.rs`: validated BIS-LLM and Model Labs listing creation.
- `src/deployments.rs`: `InferenceDeploymentBackend` for create, start, status, stop, and delete, plus the library's `wait_for` helper.
- `src/main.rs`: persistent JSON RPC on stdin/stdout with no arguments, or explicit `deployment` CLI controls returning JSON.
- `src/tests.rs` and `tests/rpc.rs`: mock HTTP contracts and executable/SDK host compatibility.

Library consumers can disable default features and construct `BasetenProvider::new(api_key)`. `BasetenProvider::with_roots` accepts alternate roots for embedding and tests: HTTPS or loopback HTTP, without paths, credentials, queries, or fragments. Model settings cannot override endpoints.

## Credentials and inference

Set `BASETEN_API_KEY` in the environment of the provider host or calling terminal. Restart a long-running host after changing its environment. Keep keys out of model registrations, deployment specifications, command-line arguments, archives, and logs. Lifecycle operations need workspace management permissions in addition to inference access.

Discovery requires no credentials or network access. Missing credentials fail when an operation needs them; an explicitly empty or malformed key fails construction. Cloud's `infra/runtime/configure.py` supplies the key to both backend and inference gateway processes through managed provider profiles.

A hosted model configuration uses its Baseten slug:

```json
{
  "model": "zai-org/GLM-5.3-Flash",
  "provider": "baseten",
  "version": null,
  "parameters": { "temperature": 0, "max_tokens": 1024 }
}
```

This is the model configuration within a registration, not a complete registration request. Check the Baseten catalog and workspace access before selecting a model. Hosted Model APIs need no lifecycle operations. For dedicated inference, use the full pinned reference described below; keep the separate `version` field null.

Chat accepts `temperature`, `top_p`, `top_k`, `min_p`, `max_tokens`, `stop`, `presence_penalty`, `frequency_penalty`, `repetition_penalty`, `seed`, `response_format`, `tool_choice`, `parallel_tool_calls`, and `reasoning_effort`. Support varies by model; Baseten validates values. Unknown parameters and overrides of messages, tools, model identity, input, streaming, or choice count are rejected.

The shared task schema is `{"messages":[...],"tools":[...]}` → `{"message":...,"usage":...,"finish_reason":...}`. Tool-call IDs and reasoning content survive subsequent turns, and function arguments are normalized to JSON strings. Native Truss `/predict` payloads, streaming, embeddings, image/audio tasks, training, and arbitrary container execution are unsupported. Sandbox tools use the harness's separately selected compute provider.

The executable uses fixed HTTPS endpoints:

| Operation      | Endpoint                                                                                      |
| -------------- | --------------------------------------------------------------------------------------------- |
| Hosted chat    | `https://inference.baseten.co/v1/chat/completions`                                            |
| Management     | `https://api.baseten.co/v1/...`                                                               |
| Dedicated chat | `https://model-<model-id>.api.baseten.co/deployment/<deployment-id>/sync/v1/chat/completions` |

Requests use Bearer authentication. Redirects are disabled, responses are limited to 1 MiB, and upstream errors omit raw response bodies and transport details. Inference has a 120-second request timeout; creation has 60 seconds; other management requests have 30 seconds. No inference or lifecycle requests are automatically replayed, including rate-limit and cold-start failures.

## Dedicated resource references

An existing OpenAI-compatible deployment is identified by:

```text
models/<model-id>/deployments/<deployment-id>/served-model/<served-model-name>
```

Use this identifier as both `InferenceDeploymentRef.provider_id` and `ModelConfiguration.model`. The provider pins the deployment ID and sends only the served model name in the upstream request body. It does not follow environment promotions.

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

## Verification

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo check --locked --lib --no-default-features
```

Tests use loopback HTTP and credential-free subprocesses, allocating no remote resources. They cover hosted/dedicated routing, multi-turn tool calls, provisioning, team scoping, invalid configuration, deletion scopes, readiness, partial starts, sanitized errors, redirects, response limits, bounded waits, and SDK host compatibility.

For inference changes, verify chat and a function-tool round trip through the compiled provider and intended Cloud gateway. For lifecycle changes, use a development account to verify create/readiness/infer/stop/restart/delete and confirm teardown even after failures. Record executable digests and remote resource IDs without keys or prompt content. Mock tests do not establish live account compatibility or production readiness.

## Packaging and Cloud releases

```sh
./package.sh
```

The maintainer archive is `dist/baseten-<version>-<os>-<arch>.tar.gz`, containing `provider` and `package.json` with protocol version 1 and the executable's SHA-256 checksum. Python 3.11+ supplies `tomllib`. Build natively for the target platform; the script packages `target/release` and does not implement cross-compilation. This archive is not a public registry release.

Cloud stages `Cargo.toml`, `Cargo.lock`, and `src/` directly. Its `images/release/providers.Containerfile` builds a locked Linux ARM64 executable; `images/release/package-providers.py` discovers capabilities without credentials and records version/digest pins in the catalog. A provider license file is optional in both scripts. Baseten needs no Python runtime in the final service image.

Follow the sibling Cloud repository's `images/release/README.md`, `docs/DEPLOY.md`, and `infra/runtime/README.md` for assembly, verification, and rollback. Its generic builder still references the older `magicmtn-new` sibling name; resolve that build prerequisite separately when using a checkout named `magicmtn`. This repository's local Cargo config does not change Cloud's build paths.

Documentation and repository housekeeping need no production rollout. For application-only releases, use Cloud's provider-preserving mode and retain the backend and gateway's separate deployed catalogs. For a changed provider binary:

1. Assign a new provider version and executable digest. Retain prior binaries, catalogs, and saved connection/session pins; never replace an existing durable release in place.
2. Use a reviewed Baseten upgrade path that preserves those pins. Cloud's generic additive mode currently supports only AWS and Boat, and its dedicated Modal builder is specific to Modal. A full source rebuild alone does not preserve existing releases.
3. Run Cloud's `scripts/verify-cloud-release.py` with matching service/bootstrap images. Verify executable checksums, credential-free discovery, trusted CA roots, and catalog compatibility.
4. Smoke-test inference through the Cloud gateway and confirm existing sessions still work. Retain previous service images and provider releases for rollback.

Keep the provider name, capabilities, protocol, model identifiers, CLI, and lifecycle semantics stable unless deliberately changing the compatibility contract.
