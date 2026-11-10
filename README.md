<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
    <img src=".github/assets/logo-light.svg" alt="MagicMtn mountain" width="180" height="180">
  </picture>
</p>

# Baseten provider for MagicMtn

MagicMtn provider for [Baseten](https://baseten.co): run text chat with function tools through hosted Model APIs or dedicated deployments, and explicitly create, start, inspect, stop, and delete dedicated serving resources.

This private provider powers MagicMtn Cloud. Cloud manages deployment and credentials; the provider is not published to the public provider registry or offered for installation in open source MagicMtn.

The Rust executable calls Baseten's HTTPS APIs directly and needs no Python runtime, Truss installation, or Baseten CLI. It supports non-streaming chat; embeddings, image/audio tasks, and sandbox execution are outside its capabilities.

## Development

Use a Rust toolchain supporting edition 2024 and a sibling `magicmtn` checkout containing the Rust SDK:

```sh
cp .cargo/config.toml.example .cargo/config.toml
cargo build --locked
cargo test --locked
```

Adjust the example's SDK paths for your checkout layout. Tests use a local mock API and require no credentials or Baseten resources.

See [CONTRIBUTING.md](CONTRIBUTING.md) for configuration, deployment controls, verification, packaging, and Cloud releases. [AGENTS.md](AGENTS.md) records development commands and compatibility boundaries for coding agents.
