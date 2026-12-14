# GoldenHoop

[简体中文](README.zh-CN.md) · [Documentation](https://mark0-cn.github.io/GoldenHoop/) · [Downloads](docs/download.md)

**Give each AI agent its own Linux workspace on your infrastructure.** Run commands, exchange files and collect results in a temporary sandbox. For tasks that span sessions, open a desktop in your browser and resume the same applications after hibernation.

| What do you want to do? | Start here |
| --- | --- |
| Set up a service | [Install on Linux](docs/getting-started.md) or [choose a desktop or cluster deployment](docs/interactive-installation.md#start-installer). |
| Connect to a running service | [Configure a client](docs/clients.md) on Windows, macOS or Linux with the API URL and token. |
| Manage an installation | [Check health, manage capacity and recover data](docs/operations.md). |

On a new host, choose **1** for a sandbox, **2** for a hibernating desktop or **3** to create a K3s cluster or use an existing cluster. For v0.1.0-beta.3, follow the [earlier menu](https://mark0-cn.github.io/GoldenHoop/versions/v0.1.0-beta.3/docs/interactive-installation.html). <!-- historical-release -->

## Install on Linux x86-64

Run this in Bash in an empty directory. The script starts after its checksum matches the release.

<!-- snippet:include install-release -->
```bash
release_tag=v0.1.0-beta.5
(
  set -euo pipefail
  base="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
  sums=$(mktemp)
  trap 'rm -f -- "$sums"' EXIT
  fetch=(-q -fsSL --proto '=https' --proto-redir '=https' --http1.1
         --connect-timeout 12 --speed-limit 1 --speed-time 45 --retry 5 --retry-all-errors)
  curl "${fetch[@]}" "$base/goldenhoop-install.sh" -o goldenhoop-install.sh
  curl "${fetch[@]}" "$base/SHA256SUMS" -o "$sums"
  awk '$2 == "goldenhoop-install.sh" {print; n++} END {exit n != 1}' "$sums" |
    sha256sum --strict -c -
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

For the example below, choose **1 Single-host sandbox** in an interactive terminal and follow the Docker, Compose and gVisor checks. [Read your connection settings](docs/quickstart.md#managed-service) after installation. [Offline installation](docs/download.md#offline) · [Console walkthrough](docs/getting-started.md#first-sandbox)

<a name="run-your-first-command"></a>
<a name="connect-to-an-existing-service"></a>

## Run a command

[Configure your client and install the Python SDK](docs/clients.md#python). The example prints `ready` once the command succeeds and the sandbox has been collected.

<!-- snippet:include python-probe -->
```python
import os
from goldenhoop import Client, Command, CreateSandbox

with Client(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"]) as client:
    spec = CreateSandbox(os.environ["GOLDENHOOP_PROFILE"], os.environ["GOLDENHOOP_IMAGE"], ttl_seconds=300)
    with client.lease(spec) as sandbox:
        result = client.run(sandbox.id, Command(["/bin/echo", "ready"]))
        if result.execution["state"] != "succeeded" or result.stdout != b"ready\n":
            raise RuntimeError(f"command failed in {sandbox.id}: {result.execution}")
    print(result.stdout.decode("ascii"), end="")
```
<!-- /snippet -->

[Run the Rust example](docs/quickstart-rust.md) · [Use the CLI](docs/clients.md#cli) · [Explore agent workspaces](docs/agent-workspaces.md) · [HTTP API](docs/api-reference.md)

## Contribute

[Architecture](docs/design.md) · [Development checks](CONTRIBUTING.md) · [Report a security issue](SECURITY.md) · [Apache-2.0](LICENSE)
