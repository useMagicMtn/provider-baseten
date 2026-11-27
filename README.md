<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
    <img src=".github/assets/logo-light.svg" alt="MagicMtn logo" width="180" height="180">
  </picture>
</p>

# Baseten provider for MagicMtn

Run Baseten hosted chat and function tools, or manage dedicated serving deployments, from a standalone MagicMtn installation or SDK host. The Rust executable calls Baseten's HTTPS APIs directly.

## Build and install

Use Rust with edition 2024 support and a sibling `magicmtn` checkout at the public SDK revision in [SDK_REVISION](SDK_REVISION). Python 3.11 or later runs the package script.

```sh
test -f .cargo/config.toml || cp .cargo/config.toml.example .cargo/config.toml
cargo build --locked
./package.sh
magic provider install --file dist/baseten-0.3.0-macos-aarch64.tar.gz
```

Use the archive filename printed by the script on your host. Adjust SDK paths in the ignored `.cargo/config.toml` for another source layout. For direct embedding, disable the default features and construct `BasetenProvider::new(api_key)` in your async application.

## Connect your organization

Save your Baseten API key in a private JSON file:

```json
{"BASETEN_API_KEY":"YOUR_API_KEY"}
```

```sh
chmod 600 baseten-credentials.json
magic provider configure baseten --secret-file ./baseten-credentials.json
```

Setup authenticates with Baseten and pins your organization. Use `--option organization_id=ORG_ID` to require a particular organization. MagicMtn stores credentials separately from nonsecret connection settings. See the [connection guide](USAGE.md#connection-setup) for permissions and SDK startup behavior.

## Choose inference

Select GLM-5.3 Flash from the provider's advertised model choices, or register a hosted model using its full Baseten slug. Keep the separate model version unset. Hosted selection verifies existing access without creating dedicated capacity.

For dedicated inference, create a resource from the included [BIS-LLM example](examples/qwen-bis-llm.json) or connect a pinned deployment reference. Use explicit start, status, stop, and delete commands to manage capacity. Creation can allocate billable compute immediately; preserve the returned reference and its deletion scope.

See [USAGE.md](USAGE.md) for chat parameters, tool calls, serving configuration, lifecycle controls, and error handling. See [CONTRIBUTING.md](CONTRIBUTING.md) for development and validation.
