# Contributing

For installation and account setup, see the [README](README.md). To propose a change, describe the behavior you want to change, add a regression test or example, and include verification results in your pull request. Report vulnerabilities [privately](SECURITY.md#report-a-vulnerability).

## Build from source

Use stable Rust with edition 2024 support, rustfmt, and Clippy. Packaging also needs Python 3.11 or newer. Place a checkout of the [public Provider SDK repository](https://github.com/useMagicMtn/provider-sdk) at `../provider-sdk` using the commit in [SDK_REVISION](SDK_REVISION). Run these commands from the provider directory.

```sh
test -f .cargo/config.toml || cp .cargo/config.toml.example .cargo/config.toml
cargo build --locked
```

For another checkout layout, edit both SDK paths in the ignored `.cargo/config.toml` before building. Keep the SDK pin and lockfile in sync. Follow the [Google Rust Style Guide](https://google.github.io/styleguide/rustguide.html).

Point a development SDK host at `target/debug/magicmtn-provider-baseten`. The host supplies `BASETEN_API_KEY` through the credential broker for protocols v2 and v4. Provider inspection works offline. Listing models requires an authenticated connection. For direct Rust integration, disable default features and pass the host-provided key to `BasetenProvider::new(Some(api_key))` inside a Tokio runtime.

Use `target/debug/magicmtn-provider-baseten deployment --help` to inspect the standalone deployment commands. This legacy interface uses its own host credentials and does not read the broker's saved connection. See the [deployment guide](USAGE.md#dedicated-resource-references) before making changes to live resources.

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
cargo check --locked --lib --no-default-features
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

Build natively for each target. CI checks Apple Silicon macOS and x86-64 and ARM64 Linux. The script prints the archive path under `dist/`. To try it on a development server, run `magic provider install --file PATH_TO_ARCHIVE` with that path. The archive contains `package.json`, the executable, and the Apache 2.0 license. The archive manifest records the provider version, target, protocol v4, and executable SHA-256. The SDK-host archive check validates package installation and credential-free discovery. Legacy v1 clients retain direct inference and dedicated lifecycle dispatch with host credentials.

Assign a new version to each changed distributed executable. Preserve older artifacts, checksums, and saved connection pins. Keep publication and runtime deployment explicit.

Keep secrets, local SDK configuration, `target/`, and `dist/` out of source control. User setup, examples, and operational contracts belong in [USAGE.md](USAGE.md).
