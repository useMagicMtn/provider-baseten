# Agent development guide

## Setup and checks

Read [CONTRIBUTING.md](CONTRIBUTING.md) for configuration and verification. Copy `.cargo/config.toml.example` to ignored `.cargo/config.toml`, adjusting sibling SDK paths if necessary.

```sh
cargo build --locked
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo check --locked --lib --no-default-features
```

Use `cargo test --locked <test_name>` for focused verification and `./package.sh` for a native maintainer archive. Tests use loopback HTTP and credential-free RPC, allocating no Baseten resources. Report live validation separately.

## Code map

- `src/lib.rs`: HTTP client, credentials, capability advertisement, routing, identifiers, and typed errors.
- `src/catalog.rs`: authorized hosted models and existing dedicated deployments.
- `src/inference.rs`: chat normalization, tool calls, and request validation.
- `src/provisioning.rs`: BIS-LLM and Model Labs listing creation/configuration.
- `src/deployments.rs`: lifecycle operations, state mapping, and bounded polling.
- `src/main.rs`: entry point and explicit deployment CLI.
- `src/setup.rs`: read-only organization setup and hosted model selection.
- `src/rpc.rs`: persistent legacy v1 and credential-aware v2/v4 dispatch.
- `src/tests.rs`: mock HTTP/library contracts.
- `tests/rpc.rs`: executable discovery, dispatch, and SDK host compatibility.
- `examples/qwen-bis-llm.json`: provisioning example validated by tests.
- `package.sh`: native executable archive and checksum manifest.

Use the [Google Rust Guide](https://google.github.io/styleguide/rustguide.html). Keep changes focused and preserve library builds without default features. Keep dependencies and `Cargo.lock` stable unless an update is required. Do not commit credentials, `.cargo/config.toml`, `target/`, or `dist/`.

## Compatibility boundaries

- Preserve provider name `baseten`, chat and function tools, all five dedicated deployment operations, legacy protocol v1 and credential-aware v2/v4, public SDK contracts, and CLI behavior.
- Keep discovery offline and credential-free. Stdout belongs to RPC or CLI JSON; diagnostics belong on stderr.
- Keep credentials on the provider host. Preserve fixed executable endpoints, root validation for library callers, disabled redirects, response size limits, deadlines, and sanitized errors. Never log keys, prompts, upstream bodies, or raw transport errors.
- Preserve both dedicated reference prefixes and pinned routing. `models/...` deletes one deployment; `model-resources/...` deletes the entire model and every version. Never silently widen deletion scope or follow environment promotion.
- Creation can allocate billable capacity immediately. Start activates then pins min/max one; stop deactivates rather than merely scaling to zero. Partial failures require explicit reconciliation.
- Never replay inference or lifecycle requests automatically. Never implicitly stop/delete capacity after a failed wait, shutdown, or ended session.
- Preserve identity/replica readiness checks, bounded waits, tool-call IDs, reasoning content, parameter validation, and typed errors.

## Packaging and scope

Write provider documentation for standalone MagicMtn installations and SDK hosts. Pin the public SDK revision in `SDK_REVISION` and align CI with that pin. Preserve host-held credentials, offline discovery, explicit organization setup, and separate model selection. Hosted selection only reads existing resources; releasing its host binding never deletes the shared Model API.

Changed distributed binaries need a new provider version and digest while retaining prior releases and saved connection pins. Keep publication and runtime deployment explicit. Keep Apache-2.0 metadata and include LICENSE in every distribution.
