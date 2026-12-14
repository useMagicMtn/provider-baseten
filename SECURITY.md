# Security policy

The provider runs on your MagicMtn host. Anyone who controls that host can potentially use the access you grant it. Limit access to the host and your credentials file, and grant the key only the permissions needed for your models and deployments.

MagicMtn verifies the organization during setup and checks that replacement keys belong to the same organization. The provider sends authenticated requests to Baseten over HTTPS. Prompts, tool definitions, and tool results sent for inference are visible to Baseten. Keep unrelated secrets out of those inputs.

Deployment management access can incur charges and remove shared resources. Check the [scope of a deployment reference](USAGE.md#dedicated-resource-references) before deleting it.

## Report a vulnerability

Use [GitHub private vulnerability reporting](https://github.com/useMagicMtn/provider-baseten/security/advisories/new) or email [rodrigo@magicmtn.ai](mailto:rodrigo@magicmtn.ai). Include the provider version, host platform, impact, and steps to reproduce. Omit keys, account data, and private prompts.
