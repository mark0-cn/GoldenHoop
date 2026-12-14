# Agent workspaces

[简体中文](agent-workspaces.zh-CN.md)

[Set the service URL and token](clients.md) on the machine running your app. [Connect an MCP client](#connect-an-mcp-client) to let an assistant use the sandbox, or [try the TypeScript example](#typescript) in your own program. To add software to an image, [build a template](#prepare-templates) on the Linux Docker host.

Choose the CLI and SDK for your server version. The client can run on Windows. Build images and adjust desktop network access on the server.

<a name="scheduled-images"></a>

## Supervised Kubernetes images

The trusted cluster installer accepts an administrator-prepared Linux amd64 OCI archive. Each image contains the release's verified static supervisor at `/usr/local/bin/goldenhoop-agent` and the workload tools. Validate the entire image and its provenance before approval. A plain local Docker export cannot substitute for this archive.

The root-private JSON object maps each selected name (`python`, `nodejs`, `rust`, `browser`, `office`, `ai-coding`, `data-analysis`, `vscode`) to a complete repository reference pinned with `@sha256:` and the manifest digest. Set `io.containerd.image.name` on every descriptor in `index.json` to that same reference. The archive must contain precisely those descriptors. The installer checks CRI identity and config hashes. A node without an approved image cannot run that environment.

## Connect an MCP client

In the installer, open **Management → 8 Configure agent tools**. You can generate a configuration, check the connection, issue a 24-hour key for one sandbox or list local clients. On a fresh host, open **5 Custom installation → 6 Agent tools**.

The installer uses the static `bin/goldenhoop` executable from the Kubernetes archive. This CLI also runs on Ubuntu 22.04. The native service package requires glibc 2.35 or later starting with beta.5. For beta.4, use glibc 2.38 or later.

Install the matching CLI on the client machine. Pass the API token in the MCP process environment. Generate the client configuration, check the service and inspect registered processes with the following commands.

```bash
goldenhoop mcp --config
goldenhoop mcp --check
goldenhoop mcp --clients
```

Import the first command's output into your assistant. The second should list the available tools. Each client launches one `goldenhoop mcp` process over standard input and output. The third command lists clients registered to the current user on this computer. Under sudo this is root. A key scoped to an existing sandbox permits operations on that sandbox. Creating a sandbox requires the corresponding installation-wide permissions.

Call `profiles`, then use `sandbox_create`, `sandbox_exec`, `file_write`, `file_read` and `sandbox_destroy`. Use a distinct key per new operation. Replay the original request and key after an ambiguous response. Desktop tools take the stable workspace ID.

## Prepare templates

On the Linux Docker host choose the build option under **8 Configure agent tools**, or run the commands below. Each recipe checks its tools during the build.

```bash
goldenhoop catalog list
goldenhoop catalog build python
goldenhoop catalog export python python.tar
```

The local gVisor catalog includes `python`, `nodejs`, `rust`, `browser`, `office`, `ai-coding`, `data-analysis` and `vscode`. The Playwright image uses the system Chromium at `/usr/bin/chromium`. Install the native Firecracker `desktop` with **2 Resumable desktop**.

Transfer the export's SHA-256 and image ID through a trusted channel. On the destination choose the offline image import option under **8 Configure agent tools** or run `goldenhoop catalog import python python.tar "$ARCHIVE_SHA256" "$IMAGE_ID"`. To replace the local tag using your own Dockerfile, run `goldenhoop catalog build python --context ./custom`. Request the printed image ID to pin the exact content.

Select an environment in the console, or build the request with Python `CreateSandbox.from_template("python")`, Rust `goldenhoop_client::environment("python")?` or TypeScript `environment("python")`.

## Network and browser control

Desktops start offline. On the host choose **8 Configure agent tools → 7 Change desktop network access**, enter an active workspace ID and select offline, exact public destinations, private services or an upstream proxy. Bind each exact name to a fixed IPv4 address and port. Private mode accepts RFC 1918 addresses. HTTP proxies must support CONNECT. Set the certificate name for HTTPS proxies. Each update replaces that workspace's grant. Authorize the new generation after a restore.

Start or resume the desktop first. On the server, set `WORKSPACE` to its workspace ID. Substitute the authorized service name, address and port below.

```bash
sudo goldenhoop-desktop network "$WORKSPACE" --allow "reports.internal=10.20.0.5:443" --private
```

The worker refreshes grants every second and logs the target and connection outcome as `desktop_egress`. Chromium and Firefox use the guest SOCKS5 proxy. Configure other applications with `socks5h://127.0.0.1:1080`. Access is granted at the TCP endpoint level. Apply site or URL restrictions at the upstream proxy when services share an address.

On the client set `GOLDENHOOP_ENDPOINT`, `GOLDENHOOP_API_TOKEN` and `WORKSPACE`, using the same workspace ID. Replace the example URL and selectors with the page you just authorized.

```python
import os
from goldenhoop import Desktop

with Desktop.connect(os.environ["WORKSPACE"]) as desktop:
    browser = desktop.browser()
    browser.goto("https://reports.internal/")
    browser.fill("#query", "sales")
    browser.click("#search")
    print(browser.text("#result"))
    browser.screenshot("report.png")
```

Once the query result and `report.png` are saved, revoke desktop access on the server.

```bash
sudo goldenhoop-desktop network "$WORKSPACE" --offline
```

Rust and TypeScript expose the same operations asynchronously through `desktop.browser()`. Each CSS selector must match one element. Use `snapshot()` to inspect text and controls. CDP stays inside the guest.

<a name="preview-replay-and-fork"></a>
<a name="preview"></a>

## Preview a website running inside a sandbox

Start the web app in a local Docker sandbox. In the console, select **More → Service preview**. Alternatively, set `SANDBOX` on your computer to its sandbox ID and run `goldenhoop preview "$SANDBOX"`. The command lists ports owned by the workload user.

If the app listens on port 5173, run `goldenhoop preview "$SANDBOX" --port 5173 --seconds 600`. Open the temporary local address in Edge or Chrome on the same computer. Preview supports HTTP and WebSocket. Press Ctrl+C to revoke access. Expiration, sandbox termination or loss of permission also closes the connection.

See [record and replay](desktop.md#replay) to save a desktop video. The console task timeline displays audit records and requires audit access.

<a name="fork"></a>

## Run independent experiments from a snapshot

Set `SNAPSHOT` to the ID of a [ready root disk snapshot](public-snapshot-api.md) and run `goldenhoop fork "$SNAPSHOT" --count 3 --key experiment-17`. This starts three independent sandboxes with a 600-second lifetime each. Use a new key for each experiment and reuse the original key after an interruption.

Check each sandbox ID and error. Run `goldenhoop delete ID` for each sandbox when finished. Python, Rust and TypeScript support `client.fork(snapshot, target, key)` to start one copy at a time. To continue a running process, use a [single-use memory snapshot](public-snapshot-restoration.md).

## TypeScript

Use Node.js 22 or later on the client. Get the [SDK archive for your release](download.md#assets). From a source checkout, run `npm ci`, `npm test` and `npm pack` in `sdk/typescript` to produce the archive. In your application directory, run `npm install /path/to/client.tgz` with the actual path.

[Set the four client variables](clients.md) `GOLDENHOOP_ENDPOINT`, `GOLDENHOOP_API_TOKEN`, `GOLDENHOOP_PROFILE` and `GOLDENHOOP_IMAGE`. Choose an image with `/bin/cat`. Save this as `hello.mjs`. The TypeScript example uses standard JavaScript syntax so you can run it directly with `node hello.mjs`.

```typescript
import { strict as assert } from "node:assert";
import { randomUUID } from "node:crypto";
import { Client } from "@goldenhoop/client";

const { GOLDENHOOP_ENDPOINT: endpoint, GOLDENHOOP_API_TOKEN: token,
  GOLDENHOOP_PROFILE: profile, GOLDENHOOP_IMAGE: image } = process.env;
assert.ok(endpoint && token && profile && image, "Check the four GoldenHoop variables");
const client = new Client(endpoint, token);
const box = await client.create({ profile, image, ttl_seconds: 300 }, randomUUID());
try {
  const message = Buffer.from("Hello from GoldenHoop\n");
  await client.writeFile(box.id, "hello.txt", message);
  const result = await client.run(box.id, { argv: ["/bin/cat", "/workspace/hello.txt"] });
  assert.equal(result.execution.state, "succeeded");
  assert.deepEqual(result.stdout, message);
  assert.deepEqual(await client.readFile(box.id, "hello.txt"), message);
  process.stdout.write(result.stdout);
} finally {
  const final = await client.terminate(box.id, randomUUID());
  assert.equal(final.state, "terminated");
  assert.equal(final.cleanup, "complete");
  console.log("Sandbox cleanup: complete");
}
```

Look for `Hello from GoldenHoop` followed by `Sandbox cleanup: complete`. If you lose the connection, use the saved identifiers to look up the request.

## Resume command observation

Persist the key before submitting work. If admission is uncertain, repeat the
same command and key. Recover the key from Python `UncertainRequest.idempotency_key`,
Rust `Error::UncertainRequest(key)` or TypeScript `UncertainRequest.idempotencyKey`.
After acceptance, retain the execution ID. Reconnects continue after the last
verified sequence. If observation fails, use the execution ID to replay the
complete output. Timeout stops the local wait. To stop remote work call `cancel`,
then verify the terminal state and `cleanup=complete`.

| SDK | Resume observation | Wait timeout |
| --- | --- | --- |
| Python sync or async | `client.observe(sandbox_id, execution_id, timeout=60)` | `WaitTimeout.identity` |
| Rust | `client.observe(sandbox_id, execution_id, Duration::from_secs(60), 4 * 1024 * 1024).await` | `Error::Timeout(id)` |
| TypeScript | `await client.observe(sandboxId, executionId, 60000)` | `WaitTimeout.identity` |

See [Hibernate and resume](desktop.md#resume) for idle settings and the [API index](api-reference.md) for more requests.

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

Use the [fleet gateway](fleet.md) to spread new work across installations. The steps below affect placement within a Kubernetes cluster.

```bash
goldenhoop capacity --context production --selector pool=agents
```

Use kubectl with permission to list nodes, Pods across namespaces and the Metrics API. The default command estimates 1 CPU and 1 GiB slots once. Change the slot size with `--cpu-millis` and `--memory-mib`. For each resource the estimate charges the larger of observed usage and Pod requests, including init containers, sidecars and overhead. Cordoned, unhealthy, pressured or hard-tainted nodes contribute no slots.

After reviewing the pool, a trusted administrator can continuously update its scheduling labels with node patch permission.

```bash
goldenhoop capacity --context production --selector pool=agents --apply \
  --watch-seconds 30 --reserve-cpu-millis 500 --reserve-memory-mib 512
```

The reserves above apply to every node. Use a refresh interval of 15–90 seconds. New Pods and the console ignore preferences older than two minutes, even if the publisher stops. Kubernetes evaluates CPU and memory preferences alongside the original placement requirements. Cordon nodes for maintenance. Existing Pods retain the preferences they received at admission.

Preview the following options without `--apply` before publishing the labels.

- `--ephemeral-mib 512` estimates slots using 512 MiB of ephemeral storage per task after existing Pod requests. Check actual free disk space separately.
- `--image-cache` records up to 32 pinned digests from the node image inventory. New Pods prefer nodes with capacity and a matching image.
- `--numa` needs permission to list NodeResourceTopology objects. It checks CPU and memory availability within the same NUMA zone. Observations without a recent zone timestamp are ignored.

These are soft preferences. Kubernetes and the runtime still enforce the required node pool, resource limits, isolation and image identity.

Select five-minute prediction when creating a warm pool to use the larger of the last minute's claim count and the rounded-up per-minute average over five minutes, capped at the configured ceiling. The overview shows creation and snapshot restoration times based on up to 512 successful operation samples.
