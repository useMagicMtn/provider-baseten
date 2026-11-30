# Contributing

Build against a sibling public `magicmtn` checkout at the revision in [SDK_REVISION](SDK_REVISION). Copy `.cargo/config.toml.example` to the ignored `.cargo/config.toml` and adjust paths for your layout. Keep the lockfile committed and dependency changes deliberate. Use the [Google Rust Style Guide](https://google.github.io/styleguide/rustguide.html).

## Architecture

- `src/lib.rs`: client construction, credentials, capabilities, routing, identifiers, bounded transport, and sanitized errors.
- `src/setup.rs`: explicit read-only organization setup, credential specification, and hosted Model API selection.
- `src/rpc.rs`: bounded persistent protocol v1 and credential-aware protocol v2/v4, with private startup frames.
- `src/inference.rs`: shared chat/tool normalization and parameter validation.
- `src/provisioning.rs`: explicit BIS-LLM and Model Labs listing creation.
- `src/deployments.rs`: dedicated lifecycle, hosted selection dispatch, and bounded waits.
- `src/main.rs`: RPC entry point and explicit deployment CLI.
- `src/tests.rs`, `tests/rpc.rs`: loopback service contracts, startup boundaries, and SDK-host compatibility.

Public constructors remain available without default features. Alternate roots are restricted to explicit library construction, accept HTTPS or loopback HTTP, and reject credentials, paths, queries, and fragments. The executable uses fixed HTTPS endpoints.

## Checks

```sh
cargo fmt --check
cargo test --locked
cargo test --locked --no-default-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --all-targets --no-default-features -- -D warnings
```

Tests use loopback HTTP and local subprocesses. They cover organization drift, setup without mutations, current and legacy team-access metadata, hosted selection, dedicated lifecycle and deletion scope, multi-turn tools, credential startup, error redaction, redirects, bounded responses, deadlines, and uncertain outcomes. Automated checks allocate no Baseten resources. Report live validation separately.

For inference changes, verify chat, a function-tool round trip, and usage through the compiled provider in a development account. For dedicated lifecycle changes, verify create/readiness/infer/stop/restart/delete and confirm teardown. Record executable digests and resource IDs while excluding keys and prompts.

## Packaging

```sh
./package.sh
cargo test --locked --test rpc maintainer_archive_runs_with_current_sdk_host -- --ignored
```

Build natively for the intended host platform. The archive manifest records the provider version, target, protocol v4, and executable SHA-256. The SDK-host archive check validates package installation and credential-free discovery. Legacy v1 clients retain direct inference and dedicated lifecycle dispatch with host credentials.

Assign a new version to each changed distributed executable. Preserve older artifacts, checksums, and saved connection pins. Keep publication and runtime deployment explicit.

Keep secrets, local SDK configuration, `target/`, and `dist/` out of source control. User setup, examples, and operational contracts belong in [USAGE.md](USAGE.md).
