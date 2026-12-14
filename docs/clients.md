# Connect to a running GoldenHoop service

[简体中文](clients.zh-CN.md)

Connect from Windows, macOS or Linux. The server runs Docker or virtual machines. For a browser walkthrough, [open the console](getting-started.md#console).

| Goal | Start here |
| --- | --- |
| Run commands from an application | [Python](#python) · [Rust](#rust) · [TypeScript](agent-workspaces.md#typescript) |
| Write scripts or use another language | [CLI](#cli) · [HTTP](#http) · [API index](api-reference.md) |
| Connect an AI assistant | [Configure MCP](agent-workspaces.md#connect-an-mcp-client) |
| Automate a desktop or recover a disconnected task | [Desktop SDK](#desktop-sdk) · [Retries and results](#outcomes-retries-and-observation) |

Ask for the **API root URL, token, runtime profile and image**. The examples need permission to create and delete sandboxes, run commands and read and write files. For your own installer-managed Docker service, [read the four values on the host](quickstart.md#managed-service). If you need a service, [install one](interactive-installation.md#start-installer).

<a name="connect"></a>

## Check the connection and choose a profile

Set four variables in the terminal that will run your application. For example, if the console is at `http://127.0.0.1:18080/console/`, enter `http://127.0.0.1:18080` as the API root. SDKs add `/v1` for you. Keep the token on the client. For Bash, run these commands.

```bash
read -rp 'GoldenHoop API URL: ' GOLDENHOOP_ENDPOINT
read -rsp 'API token: ' GOLDENHOOP_API_TOKEN; printf '\n'
read -rp 'Profile: ' GOLDENHOOP_PROFILE
read -rp 'Image: ' GOLDENHOOP_IMAGE
export GOLDENHOOP_ENDPOINT GOLDENHOOP_API_TOKEN GOLDENHOOP_PROFILE GOLDENHOOP_IMAGE
```

In PowerShell:

```powershell
$env:GOLDENHOOP_ENDPOINT = Read-Host 'GoldenHoop API URL'
$secret = Read-Host 'API token' -AsSecureString
$env:GOLDENHOOP_API_TOKEN = [System.Net.NetworkCredential]::new('', $secret).Password
$env:GOLDENHOOP_PROFILE = Read-Host 'Profile'
$env:GOLDENHOOP_IMAGE = Read-Host 'Image'
```

Use HTTPS for a remote endpoint. If the API only listens on the server's loopback interface, run `ssh -N -L 127.0.0.1:18080:127.0.0.1:18080 -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 user@server` in a second terminal, replacing `user@server` with your SSH login. Keep it open and use `http://127.0.0.1:18080` as the endpoint. The SDKs accept plain HTTP only on loopback; they reject embedded URL credentials and do not follow redirects or pick up environment proxies.

The first request is read-only. Run `goldenhoop profiles` if you have the CLI, or use curl from Bash:

```bash
printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
  curl --silent --show-error --fail-with-body --noproxy '*' --header @- \
    "${GOLDENHOOP_ENDPOINT%/}/v1/profiles"
```

Find the `id` of the profile you intend to use. Receiving the profile list means the API accepted the token for this request. **Look for `availability: "available"` on that particular profile** before trying to create a sandbox. If it is unavailable, read its `reason`; GoldenHoop will not substitute a different runtime. A `401` points to the token, a `403` to the permissions of the credential. Listing profiles does not grant permission to create a sandbox.

The Python, Rust and CLI examples run `/bin/echo ready`. Choose an image containing `/bin/echo`. Enter the runtime name as `GOLDENHOOP_PROFILE`, usually `local-gvisor` for the installer-managed Docker service. Use the image name or digest supplied by the operator. For a cluster with specific process limits or other resource constraints, follow the [cluster example](kubernetes-installation.md#verify-the-installation).

## Rust

For a service running `v0.1.0-beta.5`, install the [matching crate](https://crates.io/crates/goldenhoop-client/0.1.0-beta.5) with Rust 1.99 or newer. For another release, take its SDK version from the release notes.

```bash
cargo new --bin sandbox-probe
cd sandbox-probe
cargo add 'goldenhoop-client@=0.1.0-beta.5'
cargo add tokio@1.54 --features macros,rt
```

Save this as `src/main.rs` and run `cargo run --quiet`:

```rust
use std::{env, error::Error};

use goldenhoop_client::{Client, CommandSpec, CreateSandbox, ExecutionState};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let endpoint = env::var("GOLDENHOOP_ENDPOINT")?;
    let token = env::var("GOLDENHOOP_API_TOKEN")?;
    let client = Client::new(&endpoint, &token)?;
    let profile = env::var("GOLDENHOOP_PROFILE")?;
    let image = env::var("GOLDENHOOP_IMAGE")?;
    let mut request = CreateSandbox::new(profile, image);
    request.ttl_seconds = 300;
    let mut lease = client.lease(&request).await?;
    let id = lease.id();
    let command = CommandSpec::new(["/bin/echo", "ready"]);
    let result = client.run(id, &command).await;
    lease.close()
        .await
        .map_err(|e| format!("cleanup unconfirmed for {id}: {e}"))?;

    let output = result?;
    if output.execution.state != ExecutionState::Succeeded || output.stdout != b"ready\n" {
        return Err(format!("command failed in {id}: {:?}", output.execution).into());
    }
    print!("{}", std::str::from_utf8(&output.stdout)?);
    Ok(())
}
```

You should see `ready`. The check happens **after** `lease.close().await` so that even a failed command goes through sandbox cleanup. Dropping a lease only schedules a best-effort termination if a Tokio runtime is still alive. The [Rust quickstart](quickstart-rust.md#create-and-use-a-sandbox) adds a file round trip; the [crate reference](https://docs.rs/goldenhoop-client/0.1.0-beta.5/goldenhoop_client/) lists the methods.

## Python

Use Python 3.11 or newer. Install the [PyPI package](https://pypi.org/project/goldenhoop/0.1.0b5/) in a virtual environment. PyPI spells the server's `0.1.0-beta.5` release `0.1.0b5`.

```bash
python3 -m venv .venv
.venv/bin/python -m pip install 'goldenhoop==0.1.0b5'
```

On Windows PowerShell:

```powershell
py -3 -m venv .venv
.\.venv\Scripts\python.exe -m pip install 'goldenhoop==0.1.0b5'
```

Save this as `probe.py` and run `.venv/bin/python probe.py` (Windows: `.\.venv\Scripts\python.exe probe.py`) from the shell with the four variables set:

<!-- snippet:source python-probe -->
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

The SDK returns the execution record as a dictionary and stdout/stderr as bytes. The example prints `ready` only after the command succeeded and the lease confirmed collection. Leaving the inner `with` also cleans up after an exception. If that raises `CleanupError`, keep its `sandbox_id` and look it up before assuming the workspace has gone. Closing the HTTP client on its own does not delete a sandbox you created manually.

For asyncio, use `async with AsyncClient(...) as client`, `async with client.lease(spec) as sandbox` and `await client.run(...)`. For an example that writes and reads back a file, see the [Python quickstart](quickstart.md#3-create-and-use-a-sandbox).

<a name="desktop-sdk"></a>

## Open a workspace desktop

To connect manually, use the [browser desktop guide](desktop.md).

This requires a server and SDK built with the workspace desktop feature and an explicitly provisioned `local-firecracker` desktop. Ordinary sandboxes and the published beta.2 SDK do not provide this entry point.

Use the workspace ID your operator supplied. The SDK resolves it to a sandbox and generation, checks that binding again, and asks for a single-use ticket. Your key needs **Read** and **Execute** on both the workspace's original sandbox and its current sandbox. With a configured viewer, give the resulting link directly to the browser:

```python
import webbrowser

desktop = client.workspace_desktop(workspace_id)
link = client.desktop_viewer_link(desktop)
webbrowser.open_new_tab(link.url)
```

With Python's `AsyncClient`, await both client calls. In Rust:

```rust
let desktop = client.workspace_desktop(workspace_id).await?;
let link = client.desktop_viewer_link(&desktop).await?;
// Give link.as_str() to your application's browser launcher.
```

The URL keeps your configured API origin and path prefix. Its `#ticket=…` fragment contains a short-lived credential; do not log or share the link. After a restore, read the workspace again and obtain a new link. A ticket only authorizes a connection attempt: it does not prove the guest's display is reachable.

### Start the display and use it from code

For a fresh sandbox, create it with the operator's configured desktop image on `local-firecracker` and wait for its create operation. Start the display once, using a key you can reuse if the reply gets lost:

```python
service = client.start_desktop_service(sandbox_id, timeout_seconds=540, key="start-display")
```

The returned execution is long-running. When its stdout reports `{"ready": true}`, call `client.enroll_workspace_desktop(sandbox_id)` to get the first binding. Enrollment requires installation-wide **Write** and **Execute**. The worker verifies the image and the live guest display; a successful command submission alone does not enroll the sandbox.

The following commands run in the current guest, with the permissions of its workload user. Each action takes a separate idempotency key. The frame is a 1024×768 PNG; its bytes are also retained in command stdout.

```python
from pathlib import Path

desktop = client.workspace_desktop(workspace_id)
client.desktop_launch(desktop, "mousepad", key="open-editor")
client.desktop_type(desktop, "notes for tomorrow", key="write-notes")
client.desktop_key(desktop, "Return", key="newline")
Path("workspace.png").write_bytes(client.desktop_screenshot(desktop, key="frame-1"))
# Coordinates count from the top left; button 1 is a left click.
client.desktop_click(desktop, 320, 240, 1, key="select-window")
```

In Rust the methods have the same names and take `&desktop`:

```rust
client.desktop_type(&desktop, "notes for tomorrow", "write-notes").await?;
let frame = client.desktop_screenshot(&desktop, "frame-1").await?;
std::fs::write("workspace.png", frame)?;
```

### Put the workspace away and return to it

Keep the **workspace ID and generation** and poll `workspace_desktop_state`. While the phase is `hibernating`, the worker is still processing the original capture: it may need to check the snapshot again if its metadata is busy. Keep polling the same workspace. Wait for `hibernated` before resuming: only then has GoldenHoop verified the memory-and-disk snapshot and confirmed collection of the source VM. Neither request needs a viewer ticket.

```python
state = client.hibernate_workspace(workspace_id, desktop["generation"])
# Later, after workspace_desktop_state(workspace_id)["phase"] reports "hibernated":
state = client.resume_workspace(workspace_id, desktop["generation"])
```

Resume requires installation-wide **Write** because it creates a new sandbox. Poll with a deadline. For `failed` or `unavailable`, inspect the workspace before taking another action. When the workspace is `active` in the next generation, read a fresh binding and request a fresh viewer link. Do not start the desktop service again: the restored guest already contains that process. If either request lost its response, retry it with the **original generation**.

```rust
let state = client.workspace_desktop_state(workspace_id).await?;
let sleeping = client.hibernate_workspace(workspace_id, state.generation).await?;
// Once the phase is Hibernated:
let waking = client.resume_workspace(workspace_id, sleeping.generation).await?;
```

If you no longer want the workspace, wait for `hibernated` and call
`client.discard_workspace(workspace_id, generation)` instead of resuming.
Rust takes the same arguments and uses `.await?`. This permanently removes the
saved memory and disk without starting another VM. The Write grant must cover
the workspace and its bound sandbox. Poll `workspace_desktop_state` until
`discarded`: `discarding` means collection is still outstanding. After a
lost response, retry the same generation. If resume has already started, discard
is rejected. This collects the current generation's checkpoint. To remove older
snapshots, list them by their source sandbox and delete them after their restore
targets have been collected.

## CLI

The Linux x86-64 [host archive](quickstart.md#download-release) includes `bin/goldenhoop`. On a Compose installation you can use the [CLI inside the API container](quickstart.md#docker-compose). From a checkout, `cargo build --locked -p goldenhoop-cli` builds it for development.

With the CLI available in your shell, run the same command and keep the sandbox ID. These Bash commands use `jq`:

```bash
id=$(goldenhoop create --profile "$GOLDENHOOP_PROFILE" --image "$GOLDENHOOP_IMAGE" --ttl 300 |
  jq -er '.sandbox.id')
goldenhoop exec "$id" -- /bin/echo ready
```

`exec` passes the arguments after `--` directly to the program: pipes and redirection need an explicit shell inside the sandbox. It writes stdout/stderr and returns the command's exit status for ordinary exits. Use `exec --json` when the distinction matters: a command can itself exit with `124`, `125` or `130`, which the CLI also uses for timeout, client/observation failure and cancellation.

Delete the sandbox even if `exec` failed. For a normal shutdown the last command shows `"state": "terminated"` and `"cleanup": "complete"`:

```bash
goldenhoop delete "$id"
goldenhoop get "$id" | jq '{state, cleanup}'
```

If cleanup cannot be confirmed, keep the sandbox ID and inspect `goldenhoop get "$id"`. If you have the operation ID, use `goldenhoop operation "$operation_id"` to check that delete. The worker needs to stay available to finish collection.

## HTTP

The [OpenAPI JSON](../spec/domain.openapi.json) describes the core HTTP endpoints and their request bodies. The [route reference](control.md#rest-surface) also covers optional features. Send `Authorization: Bearer <token>` on each request. To implement the same lifecycle in another language:

1. `POST /v1/sandboxes` with an `Idempotency-Key`. Save **both** IDs in the `202` response. Poll `GET /v1/operations/{operation.id}` until the create operation succeeds and check that `GET /v1/sandboxes/{sandbox.id}` says `running`.
2. `POST /v1/sandboxes/{sandbox.id}/commands` with a separate key. The returned execution ID identifies the command. Read its events for output and its terminal result for success. An open connection or a closed stream alone says nothing about the exit status.
3. `DELETE /v1/sandboxes/{sandbox.id}` with a key for termination. Wait for that operation and then read the sandbox again. A terminal sandbox with `cleanup: complete` confirms the workspace was collected.

## Outcomes, retries and observation

A request can reach the server even when its reply never reaches you. Which identifier did you receive?

| What you know | What to do |
| --- | --- |
| You sent a create or start request but got no resource ID. | Replay the **same** request with its original key. With `UncertainRequest`, the convenience call gives you that key. In Rust use `lease_with_key` or `run_with_key`; in Python use `client.create(spec, key)` or `client.run(sandbox_id, command, key=key)`. Python's direct `create` returns the sandbox and operation for you to wait on and clean up. |
| You already have an execution ID, but the observer disconnected. | Read `GET /v1/executions/{id}` or call `client.execution(id)`. For output reconnect after the last event **you processed** (Python: `client.events(id, after=sequence)`; Rust: `client.events(id, Some(sequence))`). Do not resubmit the command. |
| Your application stopped waiting and you want the remote command stopped too. | Call `cancel` with the execution ID, then wait for its terminal result. A client deadline, a cancelled observation coroutine or a dropped stream does not itself cancel work. |
| `run` returned an execution but the application got the wrong result. | Check `state` and `exit_code`, then stderr. Nonzero exits, cancellation and timeout are valid terminal results, not successful commands. Check `output_truncated` if the caller needs complete output. |

For a job that must survive a client restart, save a fresh key **before** the first submission and keep the request with it. Reusing a key with different content is a conflict; retrying with a new key can run the job twice.

If you stop reading a Python event stream early, close the iterator too. Use `with contextlib.closing(client.events(id)) as events` in synchronous code or `async with contextlib.aclosing(client.events(id)) as events` in asyncio. This releases the observation connection and leaves the command running.

## Python code contexts

Two separate `run` calls start two processes. To set a Python variable in one submission and use it in the next, keep a code context open inside a running sandbox. Choose a profile with `code_contexts` and Python support. Set `KERNEL_IMAGE` in your client environment to the image your operator prepared with Python and `ipykernel`; an ordinary Debian image is not sufficient. A successful profile probe validates the operator's test image, not every workload image.

```python
import os
from uuid import uuid4

from goldenhoop import Client, CodeContextSpec, CodeRunSpec, CreateSandbox

with Client(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"]) as client:
    spec = CreateSandbox("local-gvisor", os.environ["KERNEL_IMAGE"],
                         required_capabilities=["code_contexts"], ttl_seconds=300)
    with client.lease(spec) as sandbox:
        ctx = client.create_code_context(sandbox.id, CodeContextSpec(), str(uuid4()))["id"]
        try:
            client.wait_code_context_ready(ctx)
            first = client.run_code(ctx, CodeRunSpec("value = 40"))
            if first.run["state"] != "kernel_succeeded":
                raise RuntimeError(first.errors)
            second = client.run_code(ctx, CodeRunSpec("print(value + 2)"))
            if second.run["state"] != "kernel_succeeded" or second.stdout != "42\n":
                raise RuntimeError(f"{second.run}: {second.errors}")
            print(second.stdout, end="")
        finally:
            client.close_code_context(ctx, str(uuid4()))
            client.wait_code_context_closed(ctx)
```

`42` comes from the second submission reading the first one's variable. A Python exception can leave the interpreter usable; explicitly cancelling a **run** closes its whole context and discards its variables and queued work. If observation failed and you have a run ID, inspect that run instead of submitting the snippet again. The [language guide](code-languages.md) covers image setup; [context execution and recovery](development/workloads.md#stateful-code-contexts) explains how the worker handles interruption.

From the terminal, `goldenhoop code-get <run-uuid>` shows the original run. To read new output from a live context, use `goldenhoop context-events <context-uuid> --after <sequence>`. The context can emit output from more than one submission, including background output; match the run ID before attributing a result to your snippet.

## Retained artifacts

Need the result after the job closes its lease? Call `capture_artifact` with a path in the workspace **before** closing the sandbox. Save the artifact ID (`ArtifactError` in Python or `Error::Artifact` in Rust also carries it if observation fails). Download using `artifact_bytes`, which checks size and SHA-256. The artifact has its own lifetime: explicitly delete it and confirm `state: deleted` and `cleanup: complete` when finished. See the [artifact routes and CLI examples](artifacts.md#public-contract-and-clients).

<a name="interactive-rust-sessions"></a>

## Keep a shell running between commands

For a shell that keeps its working directory across commands, open a session in an existing sandbox. Rust supports `session_socket`; Rust and Python can also send controls over REST and read execution events. Save each input's sequence before sending it. An `applied` receipt means the process received input, not that a shell statement succeeded. Closing the WebSocket does not kill the shell. To stop it, cancel the execution or close its sandbox lease. See [session input, PTYs and reconnects](sessions.md).

## Isolated child sandboxes

If another task needs its **own workspace and resource limits**, reserve `child_budget` when creating its parent, then use `isolated_lease`. A child inherits its parent's runtime profile and cannot outlive the parent. Its allocation remains charged until cleanup is confirmed. A code context, in contrast, shares its sandbox's filesystem. See [budgets, feature limits and child cleanup](isolated-sessions.md).

<a name="actual-validation"></a>

## Compatibility

Release checks run the previous public Rust and Python SDKs against the candidate service: they authenticate, create a sandbox, run a command, exchange a file and verify cleanup. This checks that integration path; optional features still depend on the target profile. If you maintain a client, use the [verification guide](development/verification.md) for the full service and client contracts.
