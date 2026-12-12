# Agent workspaces

[简体中文](agent-workspaces.zh-CN.md)

Use matching builds of the API, agent, CLI and SDK that include these features. Set `GOLDENHOOP_ENDPOINT` and `GOLDENHOOP_API_TOKEN` as described in [Connect a client](clients.md). Local Docker refers to the Linux execution host. Your client can run on Windows.

## Connect an MCP client

Menu 12 uses the statically linked `bin/goldenhoop` in the Kubernetes archive. Use that CLI on Ubuntu 22.04 as well. The native host service bundle requires glibc 2.38 or newer.

Install the matching CLI on the client machine. Pass the API token in the MCP process environment. Generate the client configuration, check the service and inspect registered processes with the following commands.

```bash
goldenhoop mcp --config
goldenhoop mcp --check
goldenhoop mcp --clients
```

Each client launches one `goldenhoop mcp` stdio process. The registry covers the current user on this machine. Installer **12 → 1 through 4** also offers configuration, a connection check, a 24-hour key for an existing sandbox and the local process list. Under sudo this lists root's clients. Creating a new sandbox requires the corresponding installation-wide authority.

Call `profiles`, then use `sandbox_create`, `sandbox_exec`, `file_write`, `file_read` and `sandbox_destroy`. Use a distinct key per new operation. Replay the original request and key after an ambiguous response. Desktop tools take the stable workspace ID.

## Prepare templates

On the Linux Docker host choose **12 → 5**, or run the commands below. Each recipe checks its tools during the build.

```bash
goldenhoop catalog list
goldenhoop catalog build python
goldenhoop catalog export python python.tar
```

The local gVisor catalog includes `python`, `nodejs`, `rust`, `browser`, `office`, `ai-coding`, `data-analysis` and `vscode`. The Playwright image uses the system Chromium at `/usr/bin/chromium`. Install the native Firecracker `desktop` with option **1**.

Transfer the export's SHA-256 and image ID through a trusted channel. On the destination choose **12 → 6** or run `goldenhoop catalog import python python.tar "$ARCHIVE_SHA256" "$IMAGE_ID"`. To replace the local tag using your own Dockerfile, run `goldenhoop catalog build python --context ./custom`. Request the printed image ID to pin the exact content.

Select an environment in the console, or build the request with Python `CreateSandbox.from_template("python")`, Rust `goldenhoop_client::environment("python")?` or TypeScript `environment("python")`.

## Network and browser control

Desktops start offline. On the host choose **12 → 7**, enter an active workspace ID and select offline, exact public destinations, private services or an upstream proxy. Bind each exact name to a fixed IPv4 address and port. Private mode accepts RFC 1918 addresses. HTTP proxies must support CONNECT. Set the certificate name for HTTPS proxies. Each update replaces that workspace's grant. Authorize the new generation after a restore.

```bash
sudo goldenhoop-desktop network "$WORKSPACE" --allow "reports.internal=10.20.0.5:443" --private
sudo goldenhoop-desktop network "$WORKSPACE" --offline
```

The second command revokes access. The worker refreshes grants every second and logs the target and connection outcome as `desktop_egress`. Chromium and Firefox use the guest SOCKS5 proxy. Configure other applications with `socks5h://127.0.0.1:1080`. Access is granted at the TCP endpoint level. Apply site or URL restrictions at the upstream proxy when services share an address.

```python
from goldenhoop import Desktop

with Desktop.connect(workspace_id, auto_resume=True) as desktop:
    browser = desktop.browser()
    browser.goto("https://reports.internal/")
    browser.fill("#query", "sales")
    browser.click("#search")
    print(browser.text("#result"))
    browser.screenshot("report.png")
```

The example assumes an authorized page with matching elements. Rust and TypeScript expose the same operations asynchronously through `desktop.browser()`. Each CSS selector must match one element. Use `snapshot()` to inspect text and controls. CDP stays inside the guest.

## Preview, replay and fork

- For a local Docker sandbox, use the console or `goldenhoop preview "$SANDBOX"` to find ports owned by the workload user. Run `goldenhoop preview "$SANDBOX" --port 5173 --seconds 600` and open the temporary localhost URL in Edge or Chrome on the same client. It supports HTTP and WebSocket. Ctrl+C revokes the link. Expiration, sandbox termination and lost permissions close the channel.
- Start recording in the desktop viewer. Enable privacy mode to record black frames. Stop to seek by input event, download WebM and JSON, or delete the replay. Recording stops after about ten minutes or 128 MiB. The page keeps the replay for 15 minutes or until closed. Manage downloaded files separately. The sandbox timeline uses the audit API and requires audit access.
- Run `goldenhoop fork "$SNAPSHOT" --count 3 --key experiment-17` on a ready rootfs snapshot. Each independent branch lives for 600 seconds. Reuse the original key after interruption. Check each outcome and run `goldenhoop delete ID` for branches you have finished with. Each SDK's `client.fork(snapshot, target, key)` returns one running branch. Memory continuation keeps its single-target guarantee.

## TypeScript

In `sdk/typescript` on Node.js 22 or newer, run `npm ci`, `npm test` and `npm pack`. Install the resulting archive in your application using `npm install`.

```ts
import { Client, environment } from "@goldenhoop/client";
import { randomUUID } from "node:crypto";

const client = new Client(process.env.GOLDENHOOP_ENDPOINT!, process.env.GOLDENHOOP_API_TOKEN!);
const box = await client.create(environment("python"), randomUUID());
try {
  const result = await client.run(box.id, {argv:["python3","--version"]});
  if (result.execution.state !== "succeeded") throw Error("Python failed");
  console.log(result.stdout.toString());
} finally {
  await client.terminate(box.id, randomUUID());
}
```

## Evaluate agents

Create a task file named `task.yaml`. Each adapter, variant and repetition gets an independent environment.

```yaml
name: total
task: Calculate 6 times 7 and save just the number in total.txt
template: python
timeout: 120
variants:
  - {model: baseline, prompt: Check the result}
  - {model: candidate, prompt: Calculate directly}
verify:
  file_exists: total.txt
  expected_total: 42
```

```bash
goldenhoop eval task.yaml --agent ./adapter --repeat 2 --output results
```

Repeat `--agent` for additional trusted local executables. Read the first line of JSON from stdin for task, model, prompt, IDs and tool schemas. Write and flush one tool request per line and read its response. For this task a reference adapter can send `{"name":"file_write","arguments":{"path":"total.txt","text":"42"}}`, check success, then send `{"done":true}` and exit zero. The adapter connects to the model. A trial allows up to 512 tool calls.

The verifier supports `text_equals`, `sha256` and `expected_total`. For an XLSX file, supply `cell: B12` for a cached numeric cell in the first worksheet or use the last numeric cell by default. Open `results/report.json` in the console's Agent evaluation view to inspect success rate, duration, tool calls, failures and cleanup. Individual trial directories hold results and traces.

## Cluster capacity

```bash
goldenhoop capacity --context production --selector pool=agents
```

Use kubectl with permission to read nodes and the Metrics API. Set `--cpu-millis` and `--memory-mib` to override the default 1 CPU and 1 GiB. Add `--apply` to update scheduling preference labels on the selected pool, which requires node update permissions. Each invocation samples once. The console aggregates default-size samples up to two minutes old. Preferences persist until updated. Kubernetes enforces requests, placement constraints, taints and cordons. Cordon nodes before maintenance.

Select five-minute prediction when creating a warm pool to use the larger of the last minute's claim count and the rounded-up per-minute average over five minutes, capped at the configured ceiling. The overview shows creation and snapshot restoration times based on up to 512 successful operation samples.
