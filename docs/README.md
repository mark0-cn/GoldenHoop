# GoldenHoop handbook

[简体中文](README.zh-CN.md) · [Download](download.md) · [Troubleshoot](troubleshooting.md)

GoldenHoop runs programs in isolated Linux environments. Use the browser yourself or let an application create workspaces for AI assistants.

## Getting started

| What do you want to do? | Next step |
| --- | --- |
| Start from an empty server | [Install](getting-started.md#install) → [Open the console](getting-started.md#console) → [Create, use and delete a sandbox](getting-started.md#first-sandbox) |
| Use an existing URL and token | [Open the console](getting-started.md#console) or [connect an application](clients.md) |
| Control a Linux desktop from Windows | [Connect, hibernate and resume](desktop.md) |
| Check or upgrade an installation | [Open the management menu](operations.md#manage) |
| Fix an error or a menu mismatch | [Find your symptom](troubleshooting.md) |

<a name="deploy-and-operate"></a>

## Deployment

- **Single host** · [Requirements](interactive-installation.md#requirements) · [Command sandboxes](interactive-installation.md#single-host) · [Resumable desktop](interactive-installation.md#desktop)
- **Cluster** · [Create K3s](interactive-installation.md#cluster) · [Use Kubernetes](interactive-installation.md#existing-cluster) · [Join a worker](interactive-installation.md#join-node) · [Run separate local and cluster services](interactive-installation.md#both)
- **Special setups** · [Offline installation](interactive-installation.md#offline) · [Choose components](interactive-installation.md#custom) · [Repeat an installation](interactive-installation.md#batch)
- **Manual configuration** · [Choose a runtime](choose-runtime.md) · [Systemd](single-host-installation.md) · [Firecracker](firecracker-installation.md) · [Cluster components](kubernetes-installation.md) · [Helm](helm.md) · [Distribute jobs across servers](fleet.md)

<a name="use-goldenhoop"></a>
<a name="guides"></a>
<a name="examples"></a>

## Use a sandbox

- [Run a command and download a file](getting-started.md#first-sandbox) · [Keep a shell open](sessions.md) · [Reuse Python variables](clients.md#python-code-contexts) · [Browse examples](examples.md)
- [Keep an output](artifacts.md) · [Attach a volume](managed-volumes.md) · [Create independent copies](public-snapshot-api.md) · [Resume a running command](public-snapshot-restoration.md)
- [Build a starter image](agent-workspaces.md#prepare-templates) · [Publish a template](template-management.md) · [Preview a web service](agent-workspaces.md#preview) · [Control network access](examples.md#network) · [Bind credentials](credentials.md)

## Use a cloud desktop

[Connect from Windows](desktop.md#windows) · [Mouse and keyboard](desktop.md#controls) · [Network access](agent-workspaces.md#network-and-browser-control) · [Hibernate and resume](desktop.md#resume) · [Record and replay](desktop.md#replay)

<a name="reference"></a>

## Connect an assistant or application

- [Configure MCP](agent-workspaces.md#connect-an-mcp-client) · [Evaluate agents](agent-workspaces.md#evaluate-agents) · [Recover a disconnected task](clients.md#outcomes-retries-and-observation)
- [Python](quickstart.md) · [Rust](quickstart-rust.md) · [TypeScript](agent-workspaces.md#typescript) · [CLI](clients.md#cli) · [HTTP](clients.md#http) · [API reference](api-reference.md)

## Manage an installation

- [Find connection details and restart](operations.md#manage) · [Issue and revoke keys](operations.md#tokens) · [Adjust quotas](operations.md#quota) · [Maintain nodes](operations.md#nodes)
- [Monitor health and capacity](operations.md#monitoring) · [Back up and rehearse recovery](operations.md#backup) · [Upgrade and roll back](operations.md#upgrade) · [Uninstall](operations.md#remove)

## Troubleshooting

[Console access](troubleshooting.md#connection) · [Sandbox creation](troubleshooting.md#runtime) · [Desktop access](troubleshooting.md#desktop) · [Cluster tasks](troubleshooting.md#cluster) · [Capacity after deletion](troubleshooting.md#cleanup) · [Service logs](troubleshooting.md#logs)

<a name="architecture"></a>
<a name="develop-and-verify"></a>

## Developer documentation

[Architecture](design.md) · [OpenAPI schema](../spec/domain.openapi.json) · [Service configuration](control.md) · [Benchmarks](performance.md) · [Runtime capabilities](runtime-capabilities.md) · [Development and releases](development/README.md) · [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases)
