# First steps with GoldenHoop

[简体中文](getting-started.zh-CN.md) · [Handbook](README.md)

Run a command, download its output and remove your first sandbox from a browser. If someone has already set up the service, ask them for the URL, token, runtime and image.

**Using v0.1.0-beta.3?** Prepare Docker and gVisor, choose **2 Single-host sandbox** and [verify with Python or Rust](quickstart.md#managed-service). The browser walkthrough below requires a newer build with the console.

| What do you have? | Where to start |
| --- | --- |
| A Linux server | [Install a sandbox service](#install) |
| A service URL and token | [Open the console](#console) |
| A Windows computer and a Linux desktop host | [Connect to a resumable desktop](desktop.md) |
| A program or an AI assistant | [Choose an SDK or CLI](clients.md) · [Connect an MCP client](agent-workspaces.md#connect-an-mcp-client) |

<a name="install"></a>

## 1. Install on the Linux server

[Check the download version](download.md). If your release lacks the web console, [choose a development build that includes it](download.md#development). You need administrator access to a Linux x86-64 host. This setup works without KVM.

1. On the **server**, choose **1 Single-host sandbox**. On Ubuntu 22.04 and 24.04 with internet access, the installer can add Docker, Compose and gVisor.
2. Review the software, ports and storage paths. If Docker is already running, check whether the installer will edit its configuration and reload the daemon. Confirm the plan.
3. Wait for the installer to verify file upload, command execution, readback and cleanup. Save the console URL and token file location. If a check fails, [check the runtime](troubleshooting.md#runtime).

For a cluster or an offline network, [choose another installation path](interactive-installation.md#start-installer).

<a name="console"></a>

## 2. Open the console on your computer

Open the [LAN HTTPS address](interactive-installation.md#lan-access) shown by the installer or supplied by your administrator. Use the dedicated administrator token at the unified entry. For a single installation, sign in with its own token. Once you see the overview, skip to [Create a sandbox](#first-sandbox).

### If you only have a loopback address

A server address starting with `127.0.0.1` points back to the server itself. To reach it from Windows, start a tunnel in **PowerShell on Windows**. Replace `user@linux-host` with your SSH login and hostname.

```powershell
ssh -N -L 127.0.0.1:18080:127.0.0.1:18080 -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 user@linux-host
```

Leave that window open after logging in. SSH waits quietly while the tunnel is active. On Windows, open [http://127.0.0.1:18080/console/](http://127.0.0.1:18080/console/).

Paste your token into **Instance API token** and select **Connect**. For your own single-host installation, the administrator can read `GOLDENHOOP_API_TOKEN` from `/var/lib/goldenhoop-installer/docker/.env` on the server. Copy only the value after the equals sign. For a shared service, [issue separate keys](operations.md#tokens).

The overview shows your running sandboxes and resources. In the Chinese console, use the top-right button to create a sandbox. The three filters above the list show active, running and failed or unknown sandboxes. Refreshing the browser requires entering the token again.

<a name="first-sandbox"></a>

## 3. Create a sandbox

For a ready-to-use development environment, open **Images and templates**. Select **Start** on a prepared Python, Node.js or other environment. The terminal opens when the new sandbox is running. An unprepared environment needs [administrator setup](interactive-installation.md#lan-access).

To customize resources, choose **Create sandbox**, select a runtime and pick an image from the list. Choose the lifetime, CPU and memory, then wait for readiness. A previously used image may have been removed. For a graphical desktop, select **Cloud desktops** or choose the graphical option on the Firecracker desktop image.

Open **Sandboxes** to find a running sandbox. For a creation error, [check the image and runtime](troubleshooting.md#runtime).

## 4. Run a command and download a file

Select **Terminal** for the new sandbox. Paste this line and press Enter. The image needs `/bin/sh` and `cat`.

```sh
echo ready > /workspace/hello.txt && cat /workspace/hello.txt
```

Look for a line containing just `ready`. Close the terminal, select **Files** and download `hello.txt`. Open the file on your computer and check that it also contains `ready`.

## 5. Release the sandbox

Once the file is on your computer, choose **More → Terminate** and confirm. Wait for confirmation that resources were released. To check later, filter **Sandboxes** by collected instances and open the details. Look for `state` set to `terminated` and `cleanup` set to `complete`. Closing the browser disconnects you. The sandbox keeps running until you terminate it or it expires.

Next, [retain a result on the server](artifacts.md) or [run the same task from a program](clients.md).
