# GoldenHoop examples

[简体中文](examples.zh-CN.md) · [First steps](getting-started.md)

| Goal | Example |
| --- | --- |
| Run a command in a temporary workspace and get the file back | [Browser](getting-started.md#first-sandbox) · [Python](quickstart.md#3-create-and-use-a-sandbox) · [Rust](quickstart-rust.md) · [TypeScript](agent-workspaces.md#typescript) · [CLI](clients.md#cli) |
| Share variables between Python snippets | [Open a Python code context](clients.md#python-code-contexts) |
| Download a score after a task ends | [Keep a result outside the sandbox](artifacts.md#public-contract-and-clients) |
| Start several experiments from the same environment | [Take a snapshot](public-snapshot-api.md) · [Create independent sandboxes](agent-workspaces.md#fork) |
| Open a web app running in a sandbox | [Preview a service](agent-workspaces.md#preview) |
| Give an AI assistant tools and compare prompts | [Connect MCP](agent-workspaces.md#connect-an-mcp-client) · [Evaluate agents](agent-workspaces.md#evaluate-agents) |
| Pick up a document on another computer | [Resume in a browser](desktop.md#resume) or [control the desktop with Python](#desktop-code) |

<a name="network"></a>

## Let a sandbox reach a website

Sandboxes start offline. To open an app inside a sandbox from your computer, use [service preview](agent-workspaces.md#preview). To let the sandbox reach an external service, follow these steps.

1. Ask the administrator to configure the network controller and allowed destinations. Run `goldenhoop profiles` on the client and look for `network_policy` on the selected profile.
2. Read the current rules and `revision` with `GET /v1/sandboxes/{id}/network-policy`. Confirm the destination name or address and port with the administrator.
3. Follow the [network policy example](network-policy.md#api-and-clients). Send `PUT` to the same URL with the current revision and new rules. Keep the operation ID. Once it succeeds, try the destination from inside the sandbox.

For `unsupported_capability`, have the administrator verify the controller and create a new sandbox with the capability. Desktops use [separate network settings](agent-workspaces.md#network-and-browser-control).

<a name="desktop-code"></a>

## Continue work on a cloud desktop

[Configure the desktop service URL and token](clients.md#connect) and install a Python SDK with `Desktop` support. Set a unique ID for this creation request in the same terminal. Keep it in case you need to retry after a disconnect.

```bash
export WORKSPACE_KEY=$(python -c "import uuid; print(uuid.uuid4())")
```

Save the following as `desktop_demo.py` and run `python desktop_demo.py`. It opens a text editor, types two lines, saves a screenshot on your computer and hibernates the desktop. Save the workspace ID printed in your terminal.

```python
import os
from goldenhoop import Desktop

with Desktop.create(key=os.environ["WORKSPACE_KEY"], size="1280x720", idle_seconds=300) as desktop:
    print(desktop.workspace_id)
    desktop.launch("mousepad")
    desktop.type("first line\nsecond line")
    desktop.screenshot("editor.png", region=(0, 0, 600, 400))
    desktop.hibernate()
```

Check `editor.png` in the current directory. Next time use `Desktop.connect(workspace_id, auto_resume=True)` or select the saved workspace in the [desktop list](desktop.md#resume). Rust provides `Desktop::create_with_options` and `Desktop::connect_or_resume`.

The example also requests hibernation after five idle minutes. If it stops early, a connected viewer or active foreground work can interrupt that countdown. The normal runtime limit still applies. After the test, save any files you need and delete the unused hibernation snapshot from the desktop list.
