# First steps with GoldenHoop

[简体中文](getting-started.zh-CN.md) · [Handbook](README.md)

Run a command, download its output and remove your first sandbox from a browser. If someone has already set up the service, ask them for the URL, token, runtime and image.

**Using v0.1.0-beta.3?** Prepare Docker and gVisor, choose **2 普通沙箱** and [verify with Python or Rust](quickstart.md#managed-service). The browser walkthrough below requires a newer build with the console.

| What do you have? | Where to start |
| --- | --- |
| A Linux server | [Install a sandbox service](#install) |
| A service URL and token | [Open the console](#console) |
| A Windows computer and a Linux desktop host | [Connect to a resumable desktop](desktop.md) |
| A program or an AI assistant | [Choose an SDK or CLI](clients.md) · [Connect an MCP client](agent-workspaces.md#connect-an-mcp-client) |

<a name="install"></a>

## 1. Install on the Linux server

[Check the download version](download.md). If your release lacks the web console, [choose a development build that includes it](download.md#development). You need administrator access to a Linux x86-64 host. This setup works without KVM.

1. On the **server**, choose **单机沙箱** (single-host sandboxes). On Ubuntu 22.04 and 24.04 with internet access, the installer can add Docker, Compose and gVisor.
2. Review the software, ports and storage paths. If Docker is already running, check whether the installer will edit its configuration and reload the daemon. Confirm the plan.
3. Wait for the installer to verify file upload, command execution, readback and cleanup. Save the console URL and token file location. If a check fails, [check the runtime](troubleshooting.md#runtime).

For a cluster or an offline network, [choose another installation path](interactive-installation.md#start-installer).

<a name="console"></a>

## 2. Open the console on your computer

On the server itself, use the URL from the installation summary. If your administrator gave you an HTTPS service URL, append `/console/` to its root.

A server address starting with `127.0.0.1` points back to the server itself. To reach it from Windows, start a tunnel in **PowerShell on Windows**. Replace `user@linux-host` with your SSH login and hostname.

```powershell
ssh -N -L 127.0.0.1:18080:127.0.0.1:18080 user@linux-host
```

Leave that window open after logging in. SSH waits quietly while the tunnel is active. On Windows, open [http://127.0.0.1:18080/console/](http://127.0.0.1:18080/console/).

Paste your token into **实例 API 令牌** and select **连接实例** (connect). For your own single-host installation, the administrator can read `GOLDENHOOP_API_TOKEN` from `/var/lib/goldenhoop-installer/docker/.env` on the server. Copy only the value after the equals sign. For a shared service, [issue separate keys](operations.md#tokens).

The overview (**运行概览**) confirms you are connected. Refreshing the browser requires entering the token again.

![The console overview with the create sandbox button in the upper right](site/console-overview.png)

<a name="first-sandbox"></a>

## 3. Create a sandbox

An image determines which programs are available in your sandbox. A new single-host installation has already run a test with a known image.

Choose either of these paths.

- In **镜像与模板** (images and templates), find **使用过的镜像** (previously used images). Select **再次使用** (reuse) for the `local-gvisor` image used during installation.
- On a shared service, you can instead select **创建沙箱** (create sandbox). Choose the runtime and enter the image name or full `sha256:…` supplied by your administrator.

Review the lifetime. A value of `600` allows up to ten minutes. Keep CPU and memory within the displayed limits, then select **创建并等待就绪** (create and wait).

![Runtime, image, CPU, memory and lifetime fields in the create sandbox dialog](site/console-create.png)

The screenshots use `local-runc-dev` for a trusted local demo. For the single-host setup above, choose `local-gvisor`.

Open **沙箱** (sandboxes), wait for **运行中** (running) and note the sandbox ID. For an empty list or a creation error, [check the image and runtime](troubleshooting.md#runtime).

## 4. Run a command and download a file

Select **终端** (terminal) for the new sandbox. Paste this line and select **执行** (run). The image needs `/bin/sh` and `cat`.

```sh
echo ready > /workspace/hello.txt && cat /workspace/hello.txt
```

![The terminal showing ready after the command runs](site/console-terminal.png)

Look for a line containing just `ready`. Close the terminal, select **文件** (files) and download `hello.txt`. Open the file on your computer and check that it also contains `ready`.

## 5. Release the sandbox

Once the file is on your computer, select **终止** (terminate) and confirm. Refresh the list and open **详情** (details). Look for `state` set to `terminated` and `cleanup` set to `complete`. Closing the browser disconnects you. The sandbox keeps running until you terminate it or it expires.

Next, [retain a result on the server](artifacts.md) or [run the same task from a program](clients.md).
