# Agent development guide

## Setup and checks

Read [CONTRIBUTING.md](CONTRIBUTING.md) for configuration, operational details, and Cloud release requirements. Copy `.cargo/config.toml.example` to ignored `.cargo/config.toml`, adjusting sibling SDK paths if necessary.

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
- `src/inference.rs`: chat normalization, tool calls, and request validation.
- `src/provisioning.rs`: BIS-LLM and Model Labs listing creation/configuration.
- `src/deployments.rs`: lifecycle operations, state mapping, and bounded polling.
- `src/main.rs`: persistent RPC entry point and explicit deployment CLI.
- `src/tests.rs`: mock HTTP/library contracts.
- `tests/rpc.rs`: executable discovery, dispatch, and SDK host compatibility.
- `examples/qwen-bis-llm.json`: provisioning example validated by tests.
- `package.sh`: native executable archive and checksum manifest.

Use the [Google Rust Guide](https://google.github.io/styleguide/rustguide.html). Keep changes focused and preserve library builds without default features. Keep dependencies and `Cargo.lock` stable unless an update is required. Do not commit credentials, `.cargo/config.toml`, `target/`, or `dist/`.

## Compatibility boundaries

- Preserve provider name `baseten`, chat and function tools, all five deployment operations, protocol version, public SDK contracts, and CLI behavior.
- Keep discovery offline and credential-free. Stdout belongs to RPC or CLI JSON; diagnostics belong on stderr.
- Keep credentials on the provider host. Preserve fixed executable endpoints, root validation for library callers, disabled redirects, response size limits, deadlines, and sanitized errors. Never log keys, prompts, upstream bodies, or raw transport errors.
- Preserve both dedicated reference prefixes and pinned routing. `models/...` deletes one deployment; `model-resources/...` deletes the entire model and every version. Never silently widen deletion scope or follow environment promotion.
- Creation can allocate billable capacity immediately. Start activates then pins min/max one; stop deactivates rather than merely scaling to zero. Partial failures require explicit reconciliation.
- Never replay inference or lifecycle requests automatically. Never implicitly stop/delete capacity after a failed wait, shutdown, or ended session.
- Preserve identity/replica readiness checks, bounded waits, tool-call IDs, reasoning content, parameter validation, and typed errors.

## Cloud integration

This is a private Cloud provider. Do not add public registry installation instructions, enable Cargo publication, or introduce a license declaration without an explicit request.

Cloud stages `Cargo.toml`, `Cargo.lock`, and `src/`, supplies SDK patches, and builds Linux ARM64. Preserve these inputs and credential-free discovery. Review the sibling `cloud` build/configuration code when changing packaging, features, capabilities, or environment variables.

Changed production binaries need a new provider version and digest while retaining prior releases and saved session/connection pins. Cloud's generic additive builder currently supports AWS and Boat, not Baseten upgrades. Follow CONTRIBUTING's release guidance before proposing a runtime rollout. Documentation-only work needs no deployment.
