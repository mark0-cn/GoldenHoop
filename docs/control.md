# API and worker

[简体中文](control.zh-CN.md) · [HTTP API index](api-reference.md)

`goldenhoopd api` and `goldenhoopd worker` are separate processes sharing a private metadata database. The API authenticates requests and commits intent. The worker accesses the runtime. It performs actual runtime probes, reconciliation, event collection and expiration independently of API availability. In the default SQLite configuration, an OS file lock prevents two workers from owning the same database.

[![Clients reach the authenticated API. The API commits intent to the metadata database and sends private requests to the worker. The worker manages artifacts and runs sandboxes through the runtime and trusted agent.](site/api-worker.svg)](site/api-worker.svg)

Both HTTP services bind loopback. The public API requires a 32-512 byte opaque bearer token. Remote clients must reach a local TLS reverse proxy; a non-loopback API bind is refused. The worker uses a separate random credential stored only in the private database. Its private file endpoint rejects command and lifecycle methods. Workloads receive neither credential nor a daemon socket.

Optional [protected networking](network-policy.md) requires a pinned host-egress
image and `--network-config FILE`. The worker keeps public profiles Unavailable
while actual native application and cleanup probes run. A failed environment
probe refuses user admission; it does not select a weaker runtime. Plain
none-network operation remains the default when this configuration is absent.

## Unified private console

The [LAN HTTPS wizard](interactive-installation.md#lan-access) registers loopback installations with `goldenhoopd console-gateway`. It checks the private client network, host, browser origin and downstream installation identity. Keep its private credentials and key under service management. To validate the TLS files and configuration without opening a listener, use the gateway's `--check` option.

For unified login, the root console and its requests use a separate administrator token. Each `/i/<port>/console/` retains the original installation's login. The gateway merges the console's inventory and quota reads. It chooses a destination by profile for new sandboxes, checks existing resource IDs against their owners and refuses ambiguous targets. Reservations can be summed across services. A host's free memory and a runtime's own VM limit are separate constraints.

Use the selected installation endpoint for SDK operations outside this console surface, per-instance keys, audit and quota changes. Each service keeps its own storage, installation identity and access controls. The HTTPS service has no Docker socket or build endpoint. The administrator prepares development images on the Docker host and registers their immutable IDs during setup.

## Run locally

Follow the [Docker Compose quickstart](quickstart.md#docker-compose) to start the
packaged API and worker, query readiness and confirm the first sandbox is collected.
For a persistent gVisor service, follow the
[single-host installation guide](single-host-installation.md).

To develop from a checkout, build your API and CLI with
`cargo build --locked -p goldenhoop-control -p goldenhoop-cli`. Use the
binaries in `target/debug/` and build the agent image from the same
checkout. Start both processes with the same private database path and
configure `GOLDENHOOP_API_TOKEN` for the API and its clients.

## PostgreSQL metadata

Build with `cargo build -p goldenhoop-control --features postgres-metadata --bin goldenhoopd`.
Give both processes `--postgres-url-file FILE` or set `GOLDENHOOP_POSTGRES_URL_FILE`.
The file contains one PostgreSQL URL for a dedicated database owned by the
control role. Restrict the file to that operating system account; use
mode `0600` on Unix. Use `sslmode=verify-full` for remote databases.
This selection is exclusive with `--database` and `GOLDENHOOP_DATABASE`.

Configure an explicit [S3 artifact backend](artifacts.md) on the worker.
Use direct or session-pinned PostgreSQL connections. The worker keeps one writer
session and one read-only connection that checks the writer's lock. A second
worker cannot take over while the original writer holds that lock. If a check
cannot reach PostgreSQL, new dispatch waits; the worker exits if it loses the
lock or cannot verify ownership for five seconds. Restart it to recover.
Both processes still need access to the same loopback interface for their
private handoff. Local Firecracker image coordination still requires SQLite.
See [implementation progress](progress.md) for the verified scope.

## REST surface

The [HTTP API index](api-reference.md) lists stable and optional operations.
The [OpenAPI contract](../spec/domain.openapi.json) describes their fields,
authentication and replay headers. Rust clients use the protocol crate directly.
Regenerate the contract, Python TypedDicts, TypeScript wire models and both API
indexes from the repository root after editing a handler or public model.

```sh
cargo run --locked -p goldenhoop-control --example export_api > spec/domain.openapi.json
python -B scripts/api_contract.py --write
python -B scripts/api_contract.py --check
```

The check matches registered paths and methods in both directions and compares
the wire contract with the published v0.1.0-beta.3 baseline. To check a different
release, pass `--baseline path/to/domain.openapi.json`. The Rust integration test
also compares the exporter with the checked-in file and probes each HTTP method.

Authenticated requests require `Authorization: Bearer <token>`. The liveness probe `/livez` is public. JSON DTO schemas are in spec/domain.openapi.json. Mutating lifecycle and command creation requests require `Idempotency-Key`, scoped to that resource/action. Replaying the same key returns the existing resource; different content returns Conflict. File replacement uses ordinary PUT semantics.

[Sandbox batches](sandbox-batches.md) submit and stop multiple sandbox
intents in one control transaction and expose each member's operations.
[Warm pools](sandbox-pools.md) keep private ready instances and turn each
of them into an ordinary public sandbox at most once.

| Method | Path | Result |
| --- | --- | --- |
| GET | /healthz | Version, installation UUID and worker readiness |
| GET | /v1/quota | Installation-wide read of limits, reservations, available resources and revision |
| PUT | /v1/quota | Replace limits with the bootstrap token, installation ID and expected revision. See [quotas and recovery](operations.md). |
| GET | /livez | API process liveness (public, bodyless; on `main`) |
| GET | /readyz | Metadata access and worker registration (authenticated; on `main`) |
| GET | /metrics | Aggregate metrics (installation-wide read; on `main`) |
| GET | /v1/profiles | Effective profiles after actual worker probes |
| POST | /v1/sandboxes | 202, sandbox and create operation |
| GET | /v1/sandboxes?after=UUID&limit=100 | Stable UUID-ordered page, limit 1-1000 |
| GET / DELETE | /v1/sandboxes/{id} | Sandbox / 202 termination operation |
| POST | /v1/sandboxes/{id}/pause or /resume | 202 operation |
| GET | /v1/sandboxes/{id}/diagnostics | Durable state, actual runtime flags and optional cgroup usage |
| POST | /v1/sandboxes/{id}/commands | 202 execution, literal argv |
| GET | /v1/executions/{id} | Current durable execution result |
| POST | /v1/executions/{id}/cancel | Persisted cancellation intent |
| GET | /v1/executions/{id}/events | Resumable SSE |
| GET | /v1/operations/{id} | Asynchronous operation result |
| PUT | /v1/sandboxes/{id}/files | Binary replacement: path and data_base64 |
| GET | /v1/sandboxes/{id}/files?path=...&max_bytes=... | Bounded base64 file content |
| GET / PUT | /v1/sandboxes/{id}/files/content?path=... | Raw workspace bytes, up to 16 MiB per file |
| PUT / DELETE | /v1/sandboxes/{id}/files/upload | Probe, continue or discard a resumable upload |
| DELETE | /v1/sandboxes/{id}/files?path=... | Remove a workspace file |
| GET | /v1/sandboxes/{id}/directories?path=... | Workspace directory entries |
| POST | /v1/sandboxes/{id}/artifacts | 202 retained artifact and capture operation |
| GET | /v1/artifacts?sandbox_id=UUID&after=UUID&limit=100 | Retained artifact metadata page |
| GET / DELETE | /v1/artifacts/{id} | Metadata / 202 deletion operation |
| GET | /v1/artifacts/{id}/content | Integrity-checked binary download |
| POST | /v1/sandboxes/{id}/sessions | 202 long-lived shell/process or PTY |
| GET | /v1/sessions | Session metadata page |
| GET | /v1/sessions/{id} | Session specification and execution |
| POST | /v1/sessions/{id}/controls | Queue ordered input control |
| GET | /v1/sessions/{id}/controls/{sequence} | Read delivery receipt |
| POST | /v1/sessions/{id}/cancel | Persist cancellation intent |
| GET | /v1/sessions/{id}/events | Resumable execution SSE |
| GET | /v1/sessions/{id}/socket?after=SEQUENCE | Authenticated duplex WebSocket |
| POST | /v1/sandboxes/{id}/code-contexts | 202 private interpreter context |
| GET | /v1/code-contexts?sandbox_id=UUID&after=UUID&limit=100 | Context metadata page |
| GET / DELETE | /v1/code-contexts/{id} | Context / 202 durable close intent |
| GET / POST | /v1/code-contexts/{id}/runs | Run page / 202 code run |
| GET | /v1/code-runs/{id} | Durable kernel run observation |
| POST | /v1/code-runs/{id}/cancel | Close the context and cancel queued work |
| GET | /v1/code-contexts/{id}/events | Durable context SSE with optional run IDs |

Typed errors distinguish invalid input, authentication, forbidden access, conflict/state, unsupported capabilities, quotas and unavailable backends. Public errors do not expose raw runtime payloads. Input decoding failures use the same error envelope.

Diagnostics use a separately authenticated private worker route; they never forward a workload-supplied RPC method. See [sampling and missing-data semantics](diagnostics.md).

Retained artifacts use a separate UUID-only private content route. Capture reads an authorized workspace file and prepares immutable length/digest before uploading. The storage credentials remain in the worker. Source expiration does not delete captured output; explicit artifact deletion is required. Configure the private local root or explicit S3 backend on the worker; see [configuration, recovery and cleanup](artifacts.md). Artifact create/delete requests also require Idempotency-Key.

Interactive sessions share execution IDs/events/cancellation. The API durably queues ordered controls and the worker reconciles delivery receipts before acknowledging them. A delivered input is not a code-success verdict. The same bearer authentication protects WebSocket upgrades; closing an observer does not cancel the session. See [session sequencing, limits and reconnect](sessions.md). Session create requires Idempotency-Key; controls use their sequence and content as their identity.

Code contexts are optional. Start the worker with `--kernel-probe-image <cached-image>` (or `GOLDENHOOP_KERNEL_PROBE_IMAGE`) to run an actual kernel gate per available runtime; the default worker leaves this capability disabled. There is no image pull or runtime/interpreter fallback. A positive probe verifies a selected administrator fixture, not that every requested workload image contains a kernel. Missing workload dependencies produce a failed context with confirmed collection. Context/run creation and context deletion require Idempotency-Key. Existing requests replay before worker freshness checks; close/cancel intent and historical reads work during worker downtime. See [context execution and collection](development/workloads.md#stateful-code-contexts).

Code-context event IDs use `context-UUID:sequence`. A run's `events_after` is its public context cursor at acceptance and remains unchanged on create-key replay. Use that cursor to collect a previous result without missing its completion. Context events include late/background provenance; output after a completed run does not change that result. Reads are capped at 256 events and 16 MiB per store batch, and at most 16 context SSE connections remain open per API instance. Disconnecting a stream does not cancel the interpreter. EOF cannot establish kernel success or context collection.

Up to 128 execution and session SSE responses can remain open per API process.
Readers of one execution share the current page and retain their own cursors.
The worker sends a hint after commit. The API also checks the stored cursor
every two seconds in case a notification was lost. On HTTP 429 close unused
responses and reconnect with the last processed event ID.

### Stream a workspace file

Upload with `Content-Type: application/octet-stream`. To check the source
before replacement, include its lowercase SHA-256 in `X-Content-SHA256`.
The agent checks the length and digest before publishing the temporary
file. Success returns 204 and the digest. If the reply is lost, inspect
the destination before restarting the upload. Each API process allows
eight simultaneous binary transfers, with four per workspace.

On download save the strong `ETag` and `X-Content-SHA256`. To resume after
the first MiB, request the same file with `Range: bytes=1048576-` and
`If-Match` set to the original quoted ETag. Check the 206 response and
`Content-Range`, append the suffix to local staging and verify the digest
of the entire file. A changed file returns 412. An offset past the last
byte returns 416. Each request needs valid credentials for that sandbox.

Python supports `upload_file` and `download_file`, with `prefix` and `sha256`
for resuming. Rust exposes `upload_file`, `download_file` and `resume_download`.
In TypeScript use `uploadFile` and `downloadFile`, passing `{prefix, sha256}`
as the fourth argument to resume. Finish iteration to verify the combined file.

### Resume an interrupted upload

Save a UUID before starting. Reuse that UUID with the same credentials,
sandbox, destination and source bytes. With a connected Python client and
a running sandbox, a disconnected transfer can continue as follows.

```python
from uuid import uuid4
from goldenhoop import TransportError

upload_id = str(uuid4())
data = b"example\n" * 200_000
try:
    digest = client.upload_resumable(sandbox_id, "input.txt", data, upload_id)
except TransportError:
    digest = client.upload_resumable(sandbox_id, "input.txt", data, upload_id)
print(digest)
```

Use `client.upload_resumable(id, "input.txt", &data, upload_id).await?` in Rust
or `await client.uploadResumable(id, "input.txt", data, uploadId)` in TypeScript.
Call `cancel_upload` or `cancelUpload` with the same arguments to discard staging.
The agent expires an idle upload after 60 seconds. A later probe starts over.
The four workspace transfer slots share a 32 MiB reservation for resumable
uploads. Each file remains limited to 16 MiB.

For direct HTTP, PUT an empty `application/octet-stream` body to
`files/upload` with query parameters `path`, `upload_id`, `size` in bytes
and the full lowercase `sha256`. Verify the returned `offset` and
`prefix_sha256` against the same source. Send those two additional query
parameters and up to 1 MiB of the next bytes per PUT until `complete` is
true. If the response is lost, probe again. A 409 means a binding, offset,
digest or original destination changed. DELETE takes the original four
parameters and discards pending staging only.

### Desktop workspace bindings

Use the [Agent workspaces guide](agent-workspaces.md) for the operator-controlled
desktop network, guest Chromium and client preview workflow.

Open `/console/` on the same installation to inspect resources, start sandboxes,
work with files and shells, manage desktop generations, and inspect audit events.
Use `GET /v1/workspaces?limit=30` to page through enrolled workspaces (including
sleeping desktops), `GET /v1/host-resources` for capacity visible to the API
and `GET /v1/nodes` for the optional cluster observer. These collections require
installation-wide read access. Missing counters are null. Fresh managed K3s installs use a
separate, read-only account to list nodes. An unconfigured observer returns
`enabled: false`. When available, the response includes `server_version`,
`cluster_uid`, `namespace` and `observed_at` alongside node health, roles,
runtime details and Pod limits. Allocatable CPU and memory include resources
already assigned to Pods. Use the effective profile to decide whether a
runtime is available. See the [Helm deployment guide](helm.md).

Create with `Desktop.create(key=key, size="1280x720", idle_seconds=300)`
in Python, or pass `DesktopOptions` to `Desktop::create_with_options` in Rust.
The guest accepts 1024×768 (default), 1280×720 and 1600×900. Browser launchers
open a local blank page. The worker enforces any explicit proxy grant for the active generation.

An idle policy requires `desktop.policy=v1` and `desktop.idle_seconds` in the
creation metadata. New desktops accept 30–1080 seconds. The default 1200-second
lifetime budgets 60 seconds for startup and a 1140-second display process, with
the final 60 seconds reserved for snapshot admission. The worker discovers
eligible displays every ten seconds and wakes earlier for pending deadlines.
It processes only due retained checkpoints. A viewer, a foreground
execution or a new input command interrupts the quiet interval. A worker
restart begins a new interval. The original sandbox TTL still applies.
Set `desktop.retention_seconds` explicitly (minimum 3600) to permanently
collect the checkpoint after that many seconds of hibernation. Both policies
default off. `Desktop.connect(id, auto_resume=True)` and Rust
`Desktop::connect_or_resume` wait for the replacement before returning.

A workspace ID stays the same when a Firecracker desktop moves to a restored
sandbox. Read `GET /v1/workspaces/{id}/desktop` to find its current
`sandbox_id` and `generation`. The first generation is 1. A restore advances
the generation; bookmarks to the old generation cannot attach to its successor.
Ordinary sandboxes have no desktop binding, including sandboxes that existed
before the database upgrade. Looking up an ID never creates a binding.

Metadata requires the `read` permission. Input to the desktop can act as the
workload user, so the socket route requires `execute` even though the handshake
uses HTTP GET. A scoped key must cover both the workspace's original sandbox
and its current sandbox. Commands and files still use their existing sandbox
routes.

For a browser, call the SDK’s `desktop_viewer_link` with the current binding.
Open the resulting link within 60 seconds. The viewer removes the one-time
ticket from the URL fragment, exchanges it on the same origin, and opens its
socket with a short-lived, HttpOnly cookie. The API bearer stays in the SDK.
Opening a used link, or opening it after a restore, requires a fresh ticket.

To enable the viewer, set `GOLDENHOOP_DESKTOP_ORIGIN` to the exact HTTPS
origin serving the API. Plain HTTP is accepted only on loopback for local
testing. Install the pinned browser modules once on the API host. The installer
verifies the upstream archive; the API independently checks the bundle when it starts.

```sh
python3 scripts/install_desktop_viewer.py /var/lib/goldenhoop/novnc-1.7.0.json
export GOLDENHOOP_DESKTOP_ASSETS=/var/lib/goldenhoop/novnc-1.7.0.json
export GOLDENHOOP_DESKTOP_ORIGIN=https://sandbox.example.org
```

Set both variables in the API service environment and restart it. An offline host
can pass `--archive /path/to/noVNC-1.7.0.tar.gz` to the installer. The API now
serves the JavaScript under `desktop-assets/novnc/` on its own origin. If a reverse proxy
strips a prefix from API requests, it must also add that prefix to the socket
cookie’s Path on responses. Preserve the browser’s original Origin and
WebSocket Upgrade headers. A caller cannot select a worker address or VNC
port through the viewer.

The native worker must pin its fixed desktop image digest in
`desktop_rootfs_sha256` and have memory checkpoints enabled. Only the
desktop guest includes the launcher used by the guest-init bridge. A plain
guest, prepared image, or unsupported runtime cannot take its place. The
`novnc` transport value names the protocol; it is not a worker health check.

## Execution and recovery

API and worker restarts retain resource IDs, desired state, command IDs, results and event cursors. The worker recovers labeled runtime handles and does not recreate a sandbox that was previously observed running. A never-running create can be retried only after actual resource discovery/absence checks. Managed containers must not be externally restarted or modified; their restart policy does not restart exited workloads.

SSE event IDs have the form `execution-UUID:sequence`. Reconnect with `Last-Event-ID`, or use `?after=sequence`. Mismatched/ahead cursors are rejected. Stream disconnect does not cancel execution. Read a terminal execution result and matching completion event; stream EOF alone is insufficient. Output is binary-safe base64. The worker persists each batch before acknowledging it to the agent.

The worker escalates unconfirmed descendant cleanup to whole-sandbox termination. Cancellation gets a five-second observation window while the worker is available; inability to deliver/confirm it also triggers whole-sandbox termination. A runtime error leaves cleanup unconfirmed until actual removal is observed. This includes PID exhaustion that prevents launching a new RPC bridge. Expiration continues while paused and while the API is down; host/daemon availability and destruction latency affect final cleanup acknowledgement.

Worker heartbeat freshness is ten seconds. New operations requiring runtime support fail when it is stale. Read-only history and termination intent remain available through the API. The independent `goldenhoop-reaper` can additionally enforce expiration if the main worker is being maintained.

## Actual test

    python -B tests/api_contract.py --binary target/debug/goldenhoopd --runtime runc --work-dir .test-work --output evidence/api-runc.json

The suite launches separate services with a fresh installation and private random credentials. It exercises refusal, create/commands/files/events, stream resume, failures, timeout, cancellation, idempotency, real worker crashes, API restarts, paused expiration without the API, PID exhaustion, failed provisioning, diagnostics, retained artifacts and repeated deletion. Supplying the Rust client and CLI binaries also exercises four actual clients. The S3 option adds actual backend interruption and explicit committed/late-write fault injection. It removes its labeled containers and volumes, stops service processes, closes database/log handles and verifies temporary-directory removal. Failed cleanup is a failed test and retains a failure record rather than claiming a pass.

To check the PostgreSQL metadata path, cache the `postgres:17-bookworm`
image, the RustFS image pinned in [the S3 fixture](../tests/artifact_contract.py),
and the trusted test agent image. Build with `postgres-metadata`, then run:

    python -B tests/postgres_metadata_contract.py --binary target/debug/goldenhoopd --work-dir .test-work --image goldenhoop-agent:test

The test stops the exact worker's database session, checks the successor
recovers the original development container and retained artifact, and
verifies collection of its temporary fixtures.

Supply `--kernel-image goldenhoop-kernel-fixture:test` after building `images/kernel/Dockerfile` to add six actual public-context groups. `--contexts-only` runs those groups independently for diagnosis; it does not count as the full API/client suite. CI runs the full suite with this option on both runtimes and the S3-compatible backend.


## Isolated child sandboxes

POST /v1/sandboxes/{parent}/isolated-sessions accepts CreateIsolatedSession and requires Idempotency-Key. The parent must have an available child reservation and accept new work throughout its ancestor chain. Child resources use the parent's runtime profile, a separate native sandbox and a deadline bounded by the parent. GET on that route pages direct children; GET /v1/sandboxes/{id}/scope returns the immutable hierarchy, reservation and logical allocation observations. History and stable request replay remain available after closure.

A separate actual two-runtime probe gates IsolatedSessions after the mandatory runtime baseline. Failure withholds that capability and logs a bounded reason; it does not choose another runtime. The host projects only each node's own workload hard limits to the native driver. Root reservation, child accounting and immutable callable-feature ceilings remain host responsibilities.

Commands, sessions/input controls, code contexts/runs, workspace files and artifact capture check ancestor state/deadline and feature ceilings before accepting or dispatching work. Diagnostics and retained artifact content check the corresponding immutable feature ceiling while preserving post-expiry observation/retention. Termination and cancellation remain available for collection. Parent pause/resume operations settle only after descendant observations match effective desire, retaining separately requested child pauses. Parent termination/expiry/confirmed unexpected loss closes descendants; Complete parent cleanup requires their confirmed collection. A lost parent's code results remain Unknown; a surviving descendant deliberately removed by cascade receives known cancellation after collection.

The five additional public test groups cover concurrent allocations and rollback, actual workload limits without double charging, workspace separation, feature/profile/network refusal, failed provisioning, four-edge hierarchy, inherited and own pause, real API/worker restart, stable replay, failure cascade without replacement and paused tree expiry while the API is offline. Use --isolated-only for these groups. Existing native isolation, context and four-client gates remain separate. See [allocation and lifetime details](isolated-sessions.md).
