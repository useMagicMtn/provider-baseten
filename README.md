<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
    <img src=".github/assets/logo-light.svg" alt="MagicMtn logo" width="180" height="180">
  </picture>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/useMagicMtn/provider-baseten" alt="Apache 2.0 license"></a>
  <a href="https://app.codecov.io/gh/useMagicMtn/provider-baseten"><img src="https://codecov.io/gh/useMagicMtn/provider-baseten/branch/main/graph/badge.svg" alt="Code coverage"></a>
  <a href="https://github.com/useMagicMtn/provider-baseten/actions/workflows/ci.yml"><img src="https://github.com/useMagicMtn/provider-baseten/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
</p>

<p align="center"><a href="https://magicmtn.ai/registry/baseten">View in the Provider Registry</a> &nbsp;•&nbsp; <a href="CONTRIBUTING.md">Contributing</a></p>

# Baseten provider for MagicMtn

Run chat and function calls with Baseten Model APIs or manage dedicated deployments from a standalone MagicMtn installation or SDK host.

## Install

```sh
magic provider install baseten
```

## Connect your organization

Start your MagicMtn server with `magic server start`. Save a Baseten API key with access to your organization and models in `baseten-credentials.json`.

```json
{"BASETEN_API_KEY":"YOUR_API_KEY"}
```

In another terminal, run the following command.

```sh
magic provider configure baseten --secret-file ./baseten-credentials.json
```

MagicMtn verifies and saves your organization without creating any deployments. To require a specific organization, add `--option organization_id=ORG_ID`. See [permissions and key rotation](USAGE.md#connection-setup).

## Run hosted chat

Choose provider `baseten`, task `chat`, and a model from your [connection’s catalog](USAGE.md#model-discovery-and-refresh). You can also register a [hosted model](USAGE.md#chat-inference) by its full Baseten slug, such as `zai-org/GLM-5.3-Flash`. Leave the version unset. Selecting a hosted model checks your access without reserving dedicated compute.

## Use a dedicated deployment

Connect an [existing deployment](USAGE.md#dedicated-resource-references) or [provision a new one](USAGE.md#provisioning). **Creating a deployment can start billing immediately.** Save the returned reference and [stop or delete capacity explicitly](USAGE.md#lifecycle-controls-and-ownership). Ending a session leaves it running.

See the [security policy](SECURITY.md) for private vulnerability reporting.
