# Agent workspaces

[简体中文](agent-workspaces.zh-CN.md)

On the unified workbench, [pair a sandbox](#pair-agent). For a standalone SDK, [set the service URL and token](clients.md) on the machine running your app. [Connect an MCP client](#connect-an-mcp-client) to let an assistant use the sandbox, or [try the TypeScript example](#typescript) in your own program. To add software to an image, [build a template](#prepare-templates) on the Linux Docker host.

Choose the CLI and SDK for your server version. The client can run on Windows. Build images and adjust desktop network access on the server.

For a preconfigured QEMU system disk, see [import and retention](#qemu-disks). You can inspect a local file without transferring it.

## Team projects

Select a project in the sidebar or create one. Project home shows your pending tests, environments and recent builds. Star a project in its settings. A copied link to a project, file version or report requires the recipient to have access. Personal grants stay in personal space.

**Platform administrators** can browse all active and archived team projects from the sidebar or project switcher. Search by name or owner. Projects without membership open in the platform view, which shows members, image assignments, instance counts and storage totals. Administrators retain image distribution controls. Project visibility alone grants no file access, sandbox launch or project deletion rights. The recycle bin lists recoverable projects separately. Only the original owner can restore them. Personal spaces stay private.

### Assign image versions

1. As platform administrator, open **Environment library → Platform images**. Review each restricted display-only Windows image and remove personal accounts, keys and automatic sign-in settings. Select projects, versions and the permission ceiling. Linking an image adds a reference to a read-only base disk.
2. As project owner, open **Environment library → Project images** or **Members and permissions**. Select versions and choose **Batch permissions**. Grants can target roles, groups or individuals. A dash means mixed values. Unchanged fields retain their values. Snapshot access requires use access. Individual restrictions take precedence. Only permanent rights may be delegated.
3. Invite activated accounts. Each invitation defaults to read-only. Starting a sandbox also requires developer access on the installation. Inspect each member’s effective grants and sources. Owners can configure file sharing, template publishing and test processing by role.
4. Maintenance access covers the project’s default CPU and memory. Members with use, snapshot and maintenance rights may prepare a new version from a stopped working disk. This copies and verifies the whole disk. Only the administrator can review the new version for distribution. Removing a project reference preserves the base disk.
5. Members can request use or snapshot access. Native live snapshots remain unavailable for guests with a separate data disk. Review individual variables and startup commands before publishing a template. Sharing a configuration confers no image, credential or file access.

### Submit a build

Select a file version in **Storage → Files and artifacts**. Create a manual or verification test using new environments. Choose a tester. The recipient reviews the inputs, network and outputs before accepting. Acceptance starts the run using their own permissions and quota. Reassigning a verdict for an existing instance keeps control with its original operator. Review each result and retry only confirmed failures.

- Share a running Windows display for a limited time. Recipients need the corresponding image permission. The view is read-only and expires on revocation, expiry, generation change or shutdown. Hide sensitive information first.
- Open the attached **GH-Projects** data disk in Storage to create folders, drop files, download, save, rename or delete. Only empty folders can be removed. Sharing saves the selected versions first. The disk requires a running guest, QEMU Guest Agent, Windows PowerShell and WMI. The public desktop remains a separate destination.
- Project settings include quotas, transfer, archival and deletion. Resolve pending tests, uploads, live instances and retained disks before deletion. The project recycle bin retains data for 30 days by default. Review access and invite members again after restoring. Previous shares, integration credentials and revoked grants stay inactive.

### Client access

Use `goldenhoop workflow team <space>` and `goldenhoop workflow catalog <space>` to inspect your role and effective launch choices. Python and Rust support `project_team`, `project_catalog`, `team_change` and `test_submit`. TypeScript uses the equivalent camelCase names. Supply the expected revision and a stable request key with each team edit. Reload before resolving a conflict. Include `storage.space` when launching in a project, even without attachments. The server enforces the scope of service, paired and integration credentials.

<a name="project-storage"></a>

## From development to test environments

Select or create a project in the sidebar. Open the development sandbox file browser and save a file to the project. Specify a version and source revision for a build, or publish a version from an existing file. Every version has an immutable ID and checksum. Personal files are private by default. Saving from a sandbox keeps you on the current page.

Space owners and authorized project members can select one or more versions under **Storage → Files and artifacts** and choose **Share**. Select an active account. The recipient can download the referenced versions under **My files → Shared with me**. Recipients with write access can save independent copies. Revoke access under **Shared by me**. Deleting the original version or reaching its retention deadline also ends access. Previously downloaded and saved copies remain available.

Hover over a failure badge or focus it with the keyboard to read a failure reason. Select the badge to inspect the full report.

1. **Deliver to running machines.** Select files and choose one or more running targets, or start from the sandbox file menu. The controller transfers and verifies files. User-supplied sandboxes are never automatically released by a workflow. Import retained artifacts below the file list.
2. **Stage files at launch.** Select the project, inputs and output paths under project files and snapshots. Check the delivery run in the task center after startup. Missing outputs block an explicit stop until corrected or unlinked. Expiry does not wait for file collection.
3. **Test a build.** Choose existing sandboxes or templates. New targets default to offline. Leave concurrency empty for capacity-based scheduling. Server-side work continues after disconnects. Submit a verdict for manual tests. Automatic commands require a managed guest. A display-only Windows desktop supports manual testing or file verification. Delivery alone cannot prove application success.
4. **Inspect failures.** Check each target's exit code, log and outputs. A retained failure cannot outlive its sandbox. Open the desktop, fix missing outputs, retry collection or submit a new run for confirmed failures. Download the JSON report for comparison.
5. **Manage snapshots under Storage.** Native points roll the same running VM back in place and disappear on collection. Personal disk snapshots survive termination and restore into a new desktop. Hibernation and system recovery points are also available here. File versions remain under project archives. Compatible managed-volume runtimes also offer independent data disks from the launch page.

### Access and retention

Select several versions to move, download, delete or copy them to another project. A cross-project copy requires edit access on both ends. It has an independent ID, retention policy and chunk storage. The original stays in place. In **Files and storage**, choose the direction and select files. Use **Save before stop** to choose existing files or enter paths for files that a later step will create.

Manual tests on display-only Windows desktops can opt in to a screenshot when the operator submits a verdict. This is off by default. Hide sensitive information first. The project can read the captured image. The controller reports a collection failure if the KubeVirt screenshot API is unavailable. Tests can also declare screenshot and report files in their output lists.

Project managers can invite activated accounts and assign project roles. Only the administrator can share with an API key ID. Project members can see build data, logs and test outputs. Keep secrets out of files, arguments and output. A project invitation alone conveys no desktop control or personal image grant. New operations and queued steps recheck authorization after revocation.

The storage view shows logical and deduplicated sizes. Matching 4 MiB chunks are reused within a project. Resume with the identical request key and file within 24 hours. Retention settings apply to new versions. Running inputs are pinned. Quotas charge logical versions, and background collection removes unreferenced chunks after a grace period. The Windows public desktop is visible to other Windows accounts on the same VM. Linux development sandboxes normally receive files under `/workspace/project`. Large file staging requires a compatible Linux development image and sufficient writable space. Other runtimes retain their agent-specific size limits.

### Clients and CI

Use `GET /v1/workflow` for project discovery, `POST /v1/workflow/{space}` for actions, and the dedicated chunk and download endpoints. Every mutation requires a stable idempotency key. The Rust, synchronous Python and async Python clients expose `storage_list`, `storage_import`, `storage_upload`, `storage_distribute`, `artifact_publish`, `test_plan_create`, `test_run`, `test_results` and `test_retry_failed`. TypeScript uses camelCase. Project tools preserve the restrictions of an existing agent grant.

```bash
goldenhoop workflow spaces
goldenhoop workflow list "$GH_PROJECT_ID"
goldenhoop workflow plan "$GH_PROJECT_ID" plan.json --key "$GH_BUILD_ID-plan"
goldenhoop workflow run "$GH_PROJECT_ID" "$GH_PLAN_ID" --key "$GH_BUILD_ID-run" --wait-seconds 1800
```

Save a reviewed, offline, auto-releasing template plan in a team project. The administrator can issue a limited-duration trigger under the test plans in the task center. Keep its one-time secret in a masked CI variable. A trigger can upload inputs, run its fixed plan and inspect its own results. It has no console login or command editing rights. Restricted Windows images permit CI file verification only, with no output paths. Revoke unused triggers.

See the [enterprise CI step](../packaging/ci/goldenhoop-test.sh) and [GitHub Actions template](../packaging/ci/goldenhoop-github-actions.yml). The runner needs a trusted server certificate and network access to the service. In wait mode the CLI returns 0 only when all targets pass, 1 on test failure and 2 on timeout. API errors also return a nonzero code. Retain the run ID for investigation.

<a name="console-accounts"></a>

## Sign in to the shared workbench

Use the shared HTTPS endpoint. Sign in with the installation administrator token and open **System administration → Accounts**. Members can then use their email and password. Standalone instances and older gateways retain their existing token sign-in.

1. **Create account** generates a temporary password shown once and valid for 24 hours. Deliver it privately. Resetting the temporary password invalidates that account's previous sessions.
2. On first sign-in, choose a password of 15 to 128 characters. Select the email at the bottom of the sidebar to change it later. Email sign-in survives a reload in the same tab when site cookies and tab storage are available. Reloading keeps the original eight-hour expiry. Sign out on shared computers. A token login requires the token again after a reload.
3. Accounts start with read-only access to their own projects. Choose **Grant developer access** to allow sandbox creation, code execution and desktop access. Sign in again after changing roles. New environments start offline by default. Developers may select an allowlist or the controlled public web gateway. Administrators can limit the available modes per account. Project ownership follows a stable account ID. Changing permissions or passwords and disabling an account invalidate existing sessions. Signing out leaves running sandboxes intact.
4. Email accounts do not confer system administration, key issuance or network policy privileges. Existing API keys, the administrator token and paired Codex projects keep their scopes. Never use an email password as a CLI or MCP token.

### Optional email delivery

Administrators can create accounts without SMTP. Under **Registration and email**, configure the exact company email domain, SMTP host, sender and application password. Use TLS on 465 or STARTTLS on 587. The service requires the installation vault key to protect the credential. Enter a new credential when changing the host or sender.

In **System administration → Accounts**, verify delivery before enabling registration.

1. Save the settings. **Test SMTP connection** checks authentication without sending mail.
2. **Preview templates** shows activation and password reset messages. Real links are single-use and default to 15 minutes.
3. Choose **Send test email**, enter an address in the configured domain and review the sample before sending it. The recipient needs no account. Tests never create accounts, change passwords or issue usable links. Without a domain, only the sender address is eligible.
4. Open **Mail delivery history**. Submitted means the SMTP server accepted the message. Check the inbox to confirm delivery. Skipped messages show why no mail was sent, for example a missing or inactive account. Failures include troubleshooting guidance. Only administrators can see these records, filtered from the last 100 account events. Connection checks appear in the sign-in and account history.

Enable self-registration only after confirming that recipients can reach the shared HTTPS address. A subdomain needs an exact match. New users confirm activation from their email. The sign-in screen offers password recovery when mail is configured. Existing activated accounts can sign in during a mail outage.

<a name="project-work"></a>

## Resource policy

Select **System administration → Instance settings → Manage resource policy** in the shared console. The same editor opens from **Overview → Manage quota**. Only the installation administrator can change ceilings.

1. Check the last sample and the number of eligible nodes. The automatic budget leaves one sixth of CPU and one fifth of memory for other services. The scheduler also checks the fit on a single node. A desk or a prewarmed sandbox consumes the same shared budget as other work.
2. Choose **Global**, **User** or **Template**. An empty field inherits the automatic or global ceiling. Zero blocks new allocations for that dimension. Each scope has its own usage counter. The smallest remaining amount wins. For example, if five global slots, two user slots and one Python slot remain, this user can request one more Python instance, subject to CPU, memory, storage and placement.
3. Save and wait for confirmation. A concurrent policy change requires a new read. Lowering a limit does not terminate work. History is trimmed on a successful save, after subtracting only the versions removed by that transaction. Limits on new connections do not evict active viewers.
4. To reclaim a disabled account's data, choose that user, inspect the resource IDs, then explicitly confirm one stopped project or snapshot. Re-enabling a user does not restore earlier image grants.

Use `GET /v1/sandboxes/catalog` for the caller's effective capacities. The control API rechecks each request under the installation writer lock. A sample older than three minutes pauses new allocations. When troubleshooting, inspect node readiness, pressure, routing and storage before raising a ceiling.

For automation, read `GET /v1/resource-policy`, update its complete `policy` object, then send `PUT` with `installation_id`, `expected_revision` and `policy`. Use integer millicores, MiB and seconds. The Python and Rust methods are `resource_policy` and `update_resource_policy`. TypeScript exposes `resourcePolicy` and `updateResourcePolicy`. Clients choose the shared workbench endpoints for larger batches or pools. A single atomic batch can include up to 256 targets and a single pool can request up to 128 idle members. These are request envelopes. The original endpoints still accept 16 and 8 respectively.

## Move builds and dependency installation off your computer

Use a matching CLI or SDK with the unified HTTPS endpoint. Run `goldenhoop capabilities`. When the service advertises `sandbox_launch`, use **Sandboxes** for commands, graphical sessions and saved projects. One PostgreSQL control store tracks identities, history, quota and grants. Kubernetes schedules workloads. The gateway serves HTTPS and interactive previews.

Open **Sandboxes** and choose a project next to the page title. Use **Terminal**, **Desktop**, **Files** or **Resume** directly from an existing row. Select **Reclaimed** to find past runs. On small screens, use the status menu above the list.

1. If no sandbox is active, choose a **Quick start** action or a template. You can also choose **New sandbox** for development, project import, an available desktop or a temporary task. Review the files before uploading a folder. The console detects Cargo, Node.js, Python and declarative development container hints. Common secrets, dependencies and build directories are skipped. Git import uses an HTTPS URL without credentials and requires AI coding or VS Code. It does not run repository setup hooks.
2. Choose what to keep. Temporary runs are disposable. Saving files preserves the project and dependency caches after releasing compute. Hibernation requires an approved offline base desktop and also restores programs and windows. A development image can offer a desktop with file retention. Compatible running sandboxes can enable a desktop without replacing the run.
3. Choose offline, default allowlist or public access. The proxy supports HTTPS on public IPv4 port 443. Public access also supports HTTP GET and HEAD on port 80. Private addresses, host and metadata destinations remain blocked. Review blocked domains under **Network management**. Add or remove exact hostnames with permission.
   On shared installations, administrators can review the default software sources under **System management → Network policy**. Changes affect existing allowlist connections and new requests. Removing a default does not remove a separate project exception. The service checks the revision before applying and recording a change.
4. Supply ordinary variables individually or import reviewed .env values. Task variables override sandbox variables, which override template defaults. Existing processes and submitted jobs keep their values. Online projects can reference protected HTTPS services. The platform injects a Bearer credential only for matching targets, methods and paths. Workloads receive a `NAME_URL` proxy address. Trust both the service and the people allowed to run commands.
5. Edit in `/workspace/project`. Dependency caches use `/workspace/.dev-cache`. Open terminals, the editor, the display and discovered web services in the same workbench. Find artifacts and project versions under **Storage**. **Sync and export** checks conflicts or exports changed files, a deletion list and text patches where available. A change archive is limited to 16 MiB.
6. Use **Save version** or **Save and stop** before expiry. Stop active writers before archiving. Check **Project archives** for space and **History** for retention. A compressed revision can be at most 256 MiB. A lower project, account or installation ceiling may apply. Opening an older revision saves a new head so the next save can continue normally. Use history to download, restore or copy a version. A clone starts offline with no compute allocation, service references or startup command. Archives and caches can contain private files.
7. Use **Expand** on eligible Kubernetes 1.37 nodes. The RAM-backed directory starts at half of sandbox memory, capped at 4 GiB. Live growth can exceed 4 GiB when the sandbox has enough memory and the administrator permits it. Check the measured maximum first. Files consume the same RAM as programs. **Save and reopen** explicitly obtains a larger memory budget. It needs an extra slot and stops old processes. The logical ID stays fixed. The physical run ID changes.
8. Choose **Connect Agent**. [Pair a device](#pair-agent) for project save permissions or use a short-lived run-only key. A run-only key needs fresh authorization after a restart. Use `GOLDENHOOP_CA_FILE` for a private trust root.

```bash
goldenhoop sandbox catalog
goldenhoop sandbox launch python --keep files --key "$REQUEST_KEY"
goldenhoop sandbox list
goldenhoop sandbox binding "$LOGICAL_ID"
goldenhoop mcp --sandbox "$SANDBOX" --config
```

Use one unique `REQUEST_KEY` per launch intent. Preserve the original key and parameters on retries. Use the returned `id` for `LOGICAL_ID` and its current `sandbox_id` for `SANDBOX`. Commands, files and jobs target that specific run.

```python
from goldenhoop import Client, Sandbox

with Client.from_env() as client:
    sb = Sandbox.create("python", client=client, name="reports", persistent=True,
                        desktop=True, cpu=2, memory="2GiB", network="offline")
    print(sb.id)
    sb.files.upload("demo.py", b"print(6 * 7)\n")
    result = sb.exec(["python3", "demo.py"])
    assert result.execution["exit_code"] == 0 and result.stdout.strip() == b"42"
    sb.stop()
```

To continue, call `Sandbox.connect(logical_id, client=client)` and then `resume()`. Memory desktops support `hibernate()`. On compatible development images use `enable_desktop()` and `desktop.open()` for a private single-use viewer URL. Keep it out of logs. If an older installation only advertises `dev_workspace`, use the following commands.

```bash
goldenhoop dev new reports --environment python --network allowlist
goldenhoop dev run "$WORKSPACE" -- python3 -c 'print(6 * 7)'
goldenhoop mcp --workspace "$WORKSPACE" --config
goldenhoop dev resize "$WORKSPACE" "$SANDBOX"
# For example, increase a 1024 MiB workspace on a 2048 MiB sandbox.
goldenhoop dev resize "$WORKSPACE" "$SANDBOX" --workspace-mib 1536
goldenhoop dev close "$WORKSPACE" "$SANDBOX"
```

Check the measured size with `workspace.capacity()` in Python. Call `workspace.resize(1536)` to wait for live growth, or `workspace.expand(4096)` to explicitly replace the session with a larger memory budget. In Rust use `dev_workspace_capacity`. In TypeScript use `developmentCapacity`. When polling, omit the target and check that `workspace_mib` matches `requested_mib`. A timeout is inconclusive. Query again before deciding what to do.

Use the returned workspace and current sandbox IDs for `WORKSPACE` and `SANDBOX`. MCP tools `dev_run` and `dev_write` save after their operation. The creator key owns the history and network policy. Export your work before key rotation or expiration.

In Python, review `source_manifest(path)` for a trusted Git checkout. Open `workspace = Development(client, workspace_id).open()` and send the approved manifest via `workspace.push(path, approved=manifest)`. This includes dirty and non-ignored untracked files, skips common secrets and output directories, detects concurrent edits, and requires explicit permission for deletions. Export changes with `workspace.export_changes(new_path)` into a new directory. Automatic environment detection recognizes Cargo, Node and Python manifests and declarative devcontainer JSON image hints and non-secret variables. It never executes repository setup hooks. On legacy Rust images use `workspace.cargo_locked("test")` to verify crates.io dependencies against Cargo.lock before an offline build. The project must support the available compiler.

## Volume-backed projects

These commands require a development build with the jobs API. Choose **Storage → Volumes → New project**. A managed-volume runtime is required. For Kubernetes gVisor, [prepare the CSI storage](kubernetes-managed-volumes.md) first.

1. Select an approved image and a data volume. A new disk consumes persistent storage even after you close compute.
2. **Start workspace** opens a terminal in `/workspace/volumes/project`. Save long-lived files there. Other directories and processes do not follow the disk.
3. Under **More → Invite a member**, choose a role and lifetime. An execution grant can modify files through a program. The key is scoped to this sandbox and ends with the lease.
4. Use **Storage → Files and artifacts** for retained artifacts and verified copies between running workspaces. Wait for file verification before stopping compute. Only one sandbox may hold the disk at a time.

Open a sandbox's settings and choose **Save as template**. Retention for personal and team configuration templates follows resource policy. They contain settings and ordinary variables only. Review commands and variables before team publication. For shared file contents, use project archives or verified artifacts. A team or agent label is for attribution. For tenant isolation give each organization a separate namespace, installation identity, database and object prefix. See `goldenhoop workspace tenant-plan --help` to render a gVisor namespace, quota and read-only observer group. Review the generated objects before applying them. Estimate project reservation costs with `goldenhoop workspace usage --core-hour 0.15 --gib-hour 0.02` using your own rates. The estimate excludes storage and ordinary sandbox charges.

## Schedule work and hand over control

The shared task center reads `GET /v1/workbench/tasks?limit=50` for both commands and system disks. Use the returned `next_cursor` verbatim as `after` until the cursor is null. Search and filter within a page. Each item includes `kind`, `id`, `state`, timestamps and either the public job or the disk receipt. A scoped key cannot list personal disk tasks. To resume a failed or interrupted disk job after checking the cause, use `POST /v1/disk-tasks/<id>/retry` with the same authorized account. A conflicting source or generation requires a new review.

**Run batch** submits a separate job to each selected running instance. Each job retains its own review decision, execution ID and result. The shared batch ID is for filtering. Inspect failed items in background operations. Retrying an item uses its original key. You can export status and attempts for the filtered page.

Choose **Task center → New task**. Select a sandbox, enter a command, then set the start time, repetition count, priority and approval requirements. Console commands use the sandbox's `/bin/sh`. Keep passwords and tokens out of arguments. Administrators review exact arguments before approving a task. High priority only affects task center scheduling. A job must opt into interruption before another job from the same principal on the same sandbox may request its cancellation. The next job waits for a confirmed terminal state.

The server keeps the schedule after the browser closes. The next delay starts after a successful execution. You can run up to 100 times at intervals of at least 60 seconds. Expiration, grant revocation or failure stops future runs. Inspect the queue delay, runtime, exit code and output for each attempt, or export a timeline without command arguments.

Save this definition as `job.yaml`. Set `SANDBOX` to the running sandbox ID. Retain your original request key across network errors.

```yaml
title: Check interpreter
project: reports
agent: assistant
command:
  argv: ["python", "--version"]
  timeout_seconds: 60
runs: 1
```

```bash
goldenhoop workspace submit "$SANDBOX" job.yaml --key reports-check-1
goldenhoop workspace jobs --sandbox "$SANDBOX"
```

Use `goldenhoop workspace schedule-plan --help` for calendar schedules. It prints a Kubernetes CronJob referencing a ConfigMap with `job.yaml` and a Secret with `GOLDENHOOP_ENDPOINT` and `GOLDENHOOP_API_TOKEN`. Provide a digest-pinned image containing the matching CLI. Each trusted submitter runs `goldenhoop workspace run-once python job.yaml`, leases a fresh environment, observes the result and confirms cleanup. Do not depend on an earlier temporary directory.

Choose **Take control** on a running cloud desktop and connect as the administrator. This holds new commands, terminal input and scheduled dispatch, and ends delegated viewer connections. Already running programs continue. Hand the desktop back or let the control window expire. Check handoff state again after a restore.

## Git, files and notifications

Online import needs Git in the guest and a network policy allowing the destination. Use an HTTPS URL without credentials. For private code, inspect a trusted local checkout and import the committed HEAD tree. Local Git configuration and client credentials stay on the client. The sandbox needs Git, tar, a shell and core utilities including sha256sum. The destination directory must be new.

```bash
goldenhoop workspace import "$SANDBOX" . --destination repo
goldenhoop workspace diff "$SANDBOX" changes.patch --directory repo
goldenhoop workspace upload "$SANDBOX" input.zip input.zip
goldenhoop workspace download "$SANDBOX" output.zip ./output.zip
```

Use `volumes/project/repo` for a persistent project. Exported binary patches contain tracked changes. Check the patch in a private Git index on a trusted client. Set `SOURCE_COMMIT` to the imported revision and `REPO` to the GitHub owner and repository in `owner/name` form.

```bash
goldenhoop workspace review-patch . changes.patch --repo "$REPO" --base-commit "$SOURCE_COMMIT"
```

Inspect the patch content and listed paths before approving. Publication requires both `--publish --approved-sha256 "$REVIEWED_SHA256"`. This creates a fresh branch and opens a draft PR via your local GitHub CLI. A changed base, an existing branch or protected paths block publication. If pushing succeeds but PR creation fails, inspect the branch in GitHub before retrying.

 Single file API calls retain the 16 MiB limit. The CLI transfers up to 1 GiB in 8 MiB parts and verifies SHA-256. Keep the original sandbox, source and destination unchanged for a retry. Transfers use temporary disk space and command history. Downloads refuse existing destinations.

Run `python -m goldenhoop.job_events --checkpoint ./deliveries.db` on a trusted client with the Python SDK. Set `GOLDENHOOP_WEBHOOK_URL` to an HTTPS endpoint and `GOLDENHOOP_WEBHOOK_SECRET` to an independent signing secret of at least 32 bytes. Verify `X-GoldenHoop-Signature` using HMAC-SHA256 over the timestamp, a literal period and the original body. Enforce freshness of `X-GoldenHoop-Time` and deduplicate by `Idempotency-Key`. Only 2xx replies advance the checkpoint. Polling reports the latest state, so fast transitions can coalesce. Commands, output and API credentials are excluded.

For common creation, command, file and cleanup calls, use `from goldenhoop.compat import Sandbox, Daytona`. These adapters use GoldenHoop credentials and workspace paths. Use native clients for the full API.

<a name="qemu-disks"></a>

## Use a QEMU disk as a sandbox

Select **New sandbox → Windows desktop** to choose an environment and check its image version. When multiple system groups are available, filter by **Windows system** first. You can also search the **Environment library** by system, software, version or ID. **Use template** opens the configuration form. Resources are allocated only after confirmation.

GoldenHoop includes no operating system disk. Administrators import versions under **Environment library → Platform images**. Users launch the approved versions under **Environment library** or **Sandboxes → New sandbox**.

### Inspect locally

Shut down the source VM and select one standalone raw or qcow2 system disk. Verify your rights to distribute it, remove personal data and credentials, and follow the operating system's image preparation procedure. Do not use a live disk, an overlay referencing a backing file or a disk tied to an external TPM state.

```bash
goldenhoop qemu inspect ./system.qcow2
```

Inspection reads the local file and reports the format, length, virtual capacity and SHA-256 digest. It sends no network requests. A separate boot test is required. Match the original firmware and disk controller. Use VirtIO only if the guest already contains the corresponding driver.

### Choose connectivity for a display-only desktop

Choose a network mode when launching an eligible template, starting a trial desktop or preparing a configuration draft. Offline remains the default. The selection applies to this workspace and leaves the base image and other users' workspaces unchanged.

Administrators can preselect a mode for an image version under **Images → Boot defaults → Default network mode**. This preference affects the console form only. It never grants network permission. Newly saved image versions start offline, as do API requests that omit `network`. If the private check page works but HTTPS shows a certificate error, check the guest clock, browser and trusted roots. Keep certificate verification enabled.

| Network mode | Desktop access |
| --- | --- |
| Offline | A new VM has no network interface. The web console can still display and control it. |
| Default allowlist | HTTPS to approved public domains. Add exact names on creation or review blocked domains and edit the list under **Network settings**. |
| Public web | HTTPS to public domains plus single HTTP GET and HEAD requests. Check the image for sensitive data and automatic sign-ins first. |

Use **Network settings** to change a connected desktop's mode. Switching to offline closes gateway streams but retains the interface. A desktop launched offline has no NIC. Start a new temporary desktop, or stop a retained working disk and set its next boot mode.

Leave IPv4 and DNS on automatic. No browser proxy setup is required. Open `http://network.goldenhoop.test/` to check the private gateway without contacting an external site, then visit an approved site. The guest DNS server returns the internal gateway address. The gateway checks TLS SNI or the HTTP Host header. Direct IP connections, private destinations, other ports, external DNS and QUIC are unsupported. Use an SNI-capable browser.

Requires [desktop web access](helm.md#vm-web), enforced isolation and the network permission. Import checks and disk copies remain offline. Managed guest commands continue to use the existing proxy.

### Set boot defaults for an image version

Administrators can set default CPU and memory in **Images → Boot defaults**. Start a trial desktop and verify that the operating system actually loads. The display can connect while Windows is in recovery. For example, some 32-bit Windows images fail to start with 4 GiB. Try two cores and 2 GiB first.

Trials, template launches and new working disks use the version's defaults. Explicit resource values override the corresponding fields for one request. Quotas still apply. Saving a new version copies the source defaults, which can then be edited independently. Changing defaults leaves existing instances, disk contents and access grants intact.

Administrators can send the current `sha256`, `previous` and `boot_defaults` to `PUT /v1/qemu/images/{id}/boot-defaults`. Use `{"cpu_millis":2000,"memory_mib":2048}` for a resource pair and `null` for an unset previous value. Set `boot_defaults` explicitly to `null` to restore system defaults. On HTTP 409, refresh the version and previous settings before retrying.

### Configure a Windows desktop and share a version

In **Environment library → Platform images**, choose **Administrator review** for a verified, display-only Windows disk. Check the digest. The base volume stays in place and the staging files are released. No other account is entitled to use the disk yet.

| Goal | Action | What survives shutdown |
| --- | --- | --- |
| Check sign-in and applications | **Create review desktop** | Changes are discarded |
| Install software or change settings | **Create configuration draft** | A private working disk |
| Let selected users start configured desktops | **Save as new version → Assign users** | An independent version with an empty initial access list |

1. Select **Create configuration draft** and choose a name, CPU, memory and lifetime. Return to **Sandboxes** to check progress, even after closing the browser. Start the desktop when the disk is ready.
2. Configure the desktop, save your files and shut down from Windows. Wait for the disk to be released. To stop from the console, save first and select **More → Stop and retain disk**.
3. Select **Save as new version** next to the stopped draft. Use a descriptive version name. Verify the new entry with a temporary review desktop. Saving leaves the source and draft intact.
4. Check automatic sign-in, personal files, browser sessions, certificates, credentials and licensing before sharing. Deleted data may still be recoverable. If in doubt, use a sanitized master. A private layer does not hide existing base content.
5. Select **Personal access** on that exact version. Search by email, choose the rights and review the recipients before saving. Only active developer accounts are eligible. Promote a read-only account in **Accounts** first.

| Use | Snapshots | Member access |
| --- | --- | --- |
| Off | Off | Cannot launch the template or connect |
| On | Off | Temporary desktops, private project disks and existing personal working disks. Network access follows the account policy. Cannot create working disks or take or restore snapshots |
| On | On | Can also hibernate a desktop, take native snapshots of temporary desktops or keep a working disk and take personal disk snapshots after shutdown |

Revoking use also revokes snapshots. Access changes affect the selected version only. The viewer disconnects on the next authorization check. Existing disks and snapshots remain. Personal snapshots cannot be distributed directly to other accounts. API keys, agents and warm pools cannot use restricted versions on behalf of an account.

### Choose what to retain when Windows stops

Choose the Windows template, then select the stop behavior. The available choices depend on the node and your permission on that image version.

| Goal | Choice | Result |
| --- | --- | --- |
| Run a one-time installation test | Temporary data | Stopping or expiring the desktop removes this run and its native snapshots |
| Keep code, dependencies and test data | Project disk | Save the files on **GH-Projects**. Opening the sandbox again attaches the same data disk and starts with a fresh Windows system disk |
| Continue using open programs | Hibernate | Select **Hibernate** before expiry. Wait for the hibernated state, then wake it from Sandboxes or Storage → Snapshots |
| Keep installed applications | Working disk or configuration draft | Shut down normally and restart with the retained system disk |

A working disk or a configuration draft requires a full system disk copy and verification. This can take tens of minutes, including queue time. Choose **Cancel copy** in **Sandboxes** or **Task center** while waiting, allocating or copying. Wait for cancellation to finish. Cleanup removes only the incomplete target. Cancellation is unavailable once final verification begins. For native live snapshots, use a temporary desktop without a separate project disk.

The countdown above a running QEMU desktop shows time left. Choose **Extend** to review and confirm the new deadline. Per-run limits apply across the installation, user, image and runtime, with a 24-hour ceiling. Under **All projects** the installation administrator can filter by owner to view member sandbox status and resources. Keep the original console signed in for automatic reconnection to the same desktop run. A standalone one-time SDK link requires a new ticket from its issuer.

The private NTFS data disk defaults to 16 GiB and uses sparse allocation. Windows assigns the drive letter. Deleting the sandbox also deletes its data disk. Copy important files to project storage first. Desktop transfers use the public desktop on the system disk. Use the dedicated data-disk browser for files on GH-Projects.

Hibernation requires snapshot access. It saves RAM, disk and device state before releasing compute. Shutting down inside Windows or letting the instance expire does not request hibernation. Waking needs the same image version, a compatible node and sufficient compute quota. Network connections may need to reconnect.

### Send files to Windows

When an administrator [enables desktop tools](helm.md#desktop-tools), take control of your Windows desktop. Drop one or more files onto the screen or choose **Upload files**. Compress folders first. Keep the original console signed in if you use a separate viewer window. Offline guests are supported.

Files appear on the Windows public desktop at `C:\Users\Public\Desktop`. Other Windows accounts in that VM can see them. Files retain their original names. GoldenHoop verifies the staged bytes before delivery and refuses to overwrite an existing name. If the file service is unavailable, wait for Windows to boot and check that QEMU Guest Agent file and process operations are enabled. The console offers only fixed file operations.

### Roll back a running desktop in place

On a running temporary desktop, open **Native snapshots**, optionally enter a name and choose **Create snapshot**. Each point includes disk contents, RAM and device state. Wait for confirmation. Use **Restore** or **Delete** on a specific point and confirm the action. After a connection problem, reopen the same desktop and refresh the list before retrying.

**Restoring discards changes since that point.** The display may pause briefly and network connections may need to reconnect. Permissions, network policy, expiry and external systems do not roll back. Collection on expiry or termination removes these snapshots. For longer retention, select a working disk when creating the sandbox.

### Take and restore a personal snapshot

In **Templates → Use template**, keep temporary mode for short sessions. To retain changes, select **Retain working disk** before creation. Once copying finishes, open **Sandboxes** and start the desktop. A running temporary session cannot be converted into a working disk.

After shutdown select **Take snapshot**. Administrators can use **More → Create personal snapshot**. Open **Sandboxes → My Windows snapshots** or **Project archives** and select **Restore to new desktop**. Choose a new name. The original desktop remains available. Only data saved to disk survives. Running programs and unsaved memory do not.

Each working disk, version and snapshot requires additional storage. The creation panel shows how many copies fit after accounting for reserved space, the owner's budget and the version's budget. Copies wait in the worker queue if concurrency is exhausted. In **Tasks**, review the worker, node, last check and result. Resume the original task after correcting the cause. No retry may replace a changed source. Deleting a working disk leaves personal snapshots intact. To permanently remove a retired version, revoke grants, retire it and remove dependent working disks and restore points first. If working disks are unavailable, check the account permissions and [offline copy configuration](helm.md#offline-system-disks).

### Sharing a disk across users

Import a system disk once and reuse the published version. In temporary mode KubeVirt mounts the same read-only backing volume and gives each VM its own copy-on-write layer. Writes stay private to that VM. Collection removes the layer. Managed guests can save project files separately. Public templates need a clone-capable storage class to retain a machine. Restricted Windows versions can use the offline copy helper.

The image page shows virtual capacity and the number of private layers. Launching three guests from one 40 GiB template does not allocate three full 40 GiB copies up front. Actual usage includes the base, private writes and runtime overhead. With the local free-space reserve enabled, admission budgets for potential growth, pending imports and reserved space without preallocating those bytes. A ReadWriteOnce base may constrain concurrent guests to the same node. See [KubeVirt ephemeral volumes](https://kubevirt.io/user-guide/storage/disks_and_volumes/#ephemeral) and [Kubernetes access modes](https://kubernetes.io/docs/concepts/storage/persistent-volumes/#access-modes).

### Import, verify and publish

1. As administrator, choose **Images → Import system disk** and select the file, OS, firmware and bus. Choose **Display only** for a regular image. Only select the managed mode for a prepared Windows guest.
2. Only **Upload and verify** transmits the data. Uploads use 8 MiB chunks. To continue, select the same file in the pending import. The browser checks each committed chunk. After upload, the server verifies the complete digest, imports the volume with CDI and starts a trial guest.
3. A display handshake confirms display transport only. Managed mode additionally requires the guest protocol handshake. Both modes require a verified KVM device and confirmed removal of the trial. Inspect failed imports, retry verification or cancel an unpublished import.
4. For named recipients, follow the review workflow above. Select **Publish to all members** only when every member with creation rights should be able to launch the image. Each import has a new version ID. Retiring a version blocks new allocations and keeps the source disk available for republication.
5. Choose whole CPU cores, memory and a lifetime. A display-only guest offers screen and input, with optional file uploads and native snapshots. A managed Windows guest also offers PowerShell, files, tasks and artifacts with or without a visible desktop.

| Mode | What survives release |
| --- | --- |
| Temporary | Export results first. The instance disk changes are discarded. |
| Files | Managed Windows saves the project subdirectory as a versioned archive. Save and stop before expiry. The compressed size limit is 256 MiB per revision. |
| Machine | Public templates require a verified clone-capable CSI storage class. The private system disk consumes storage until permanent deletion. Warm claims are unavailable for this mode. |

All three modes start a fresh operating system after a stop. Save open files before restarting. Check readiness again after a reboot request. Warm claims require a matching template, runtime and resources and inherit the original expiry. Networking defaults to offline. Managed commands can use the controlled proxy when authorized. Desktop applications do not automatically inherit proxy settings.

### What the QEMU status tells you

The sandbox list and detail view show separate observations. The binding API adds an optional `vm_status` object to QEMU responses. Check the current generation and `sandbox_id` before using these signals.

| Field | What it confirms |
| --- | --- |
| `machine` | `running` requires a live VMI and a matching launcher with an allocated KVM device. |
| `display` | `verified` means the enrolled display returned the expected RFB greeting. The viewer reports its own current connection separately. |
| `guest` | `agent_ready` confirms a response from the GoldenHoop service. `guest_agent_connected` reports a KubeVirt guest-agent connection only. `unverified` means no current proof of OS readiness. |
| `observed_at` | Last worker observation in UTC. Stale observations expire after 90 seconds. |

A reboot request invalidates earlier observations. The guest may still be starting when you connect to the screen. Verify the login and applications in the guest. For automation, wait for the managed service and check the expected application explicitly.

### Enable the provider

Use a shared installation with the Kubernetes worker, x86-64 KVM nodes, [KubeVirt](https://kubevirt.io/user-guide/cluster_admin/installation/), [CDI](https://kubevirt.io/user-guide/storage/containerized_data_importer/) and a Filesystem storage class. Review these cluster-wide dependencies separately. Disable software emulation and verify allocatable KVM devices. Local volumes may restrict placement to one node. Verify CSI cloning before enabling retained systems.

```bash
goldenhoop qemu plan --installation "$INSTALLATION_ID" --namespace goldenhoop-qemu
```

The command prints a namespace, service account and RBAC plan without applying it. Have the cluster administrator confirm that the namespace is unused before applying the plan. Provision a rotating token file for that account. Keep administrative credentials out of the provider. Prepare one private directory shared by the API and worker with mode 0700. Replace the placeholders below and set `qemuConfig` in the shared service settings to the absolute path of the resulting private file. Review and apply a new service plan using the existing installer.

```json
{
  "installation": "<installation UUID>",
  "namespace": "goldenhoop-qemu",
  "namespace_uid": "<namespace UID>",
  "root": "/var/lib/goldenhoop/qemu",
  "api_server": "https://<cluster endpoint>",
  "ca": "/etc/goldenhoop/qemu/api-ca.pem",
  "token_file": "/etc/goldenhoop/qemu/token",
  "storage_class": "<storage class>",
  "upload_proxy": "https://<CDI upload service hostname>",
  "upload_ca": "/etc/goldenhoop/qemu/upload-ca.pem",
  "windows_optimizations": "auto",
  "local_free_reserve_gib": 16,
  "clone_storage": false
}
```

Use mode 0600 for the configuration and token files. For controllers outside the cluster, optional `upload_address` pins the reachable CDI IP while retaining hostname verification. Staging defaults to the private directory. Optional `object_storage` points to a private JSON file with endpoint, bucket, region, access_key_file and secret_key_file. Use credential file paths only. Temporary blocks use a separate prefix from artifacts. Existing runtimes can operate without configuring this provider.

This example uses a shared local filesystem. Leave `max_upload_gib`, `max_disk_gib` and `max_staging_gib` out for automatic sizing. Remove these keys from older configurations on **both the API and the worker** to opt in. Explicit administrator limits still apply. When both disk and staging limits are set, the upload limit defaults to the smaller one. If storage is independent, omit the local reserve and specify both disk and staging budgets. The server cannot measure another storage system from the registry volume.

The console reads the first 512 bytes and estimates space for the upload, a temporary copy and the expanded disk rounded up to whole GiB. For example, a 14 GiB file with an 80 GiB virtual disk needs 108 GiB after reservations. The server checks again and accounts for paused transfers, other operations and writable layers. Storage classes and volume quotas still apply. The image list exposes administrator settings in `configured_limits`, measured shared headroom in `local_budget_bytes` and protocol ceilings in `max_bytes` and `max_disk_bytes`.

**Image versions.** When importing a file such as `desktop_v4.0.1.qcow2`, check the suggested release label before submitting. The CLI accepts `--image-version v4.0.1` on `goldenhoop qemu import`. Repeat the same label on resume. To fill an old, blank label once, check the full SHA-256 in image management or use `goldenhoop qemu label-version <UUID> --sha256 <digest> --image-version v4.0.1`. This operation cannot change the disk or its permissions. Saving a configured desktop creates an independent version with its own label. Use the immutable `version_id` for selection. The optional `image_version` is a display label.

Image management reports the current profile. The API returns `windows_profile` as `optimized`, `standard` or `unavailable` after a successful check. The default `auto` policy applies [Windows virtual clock and interrupt optimizations](https://kubevirt.io/user-guide/user_workloads/guest_operating_system_information/) when one ready KVM node advertises all required features. Node selectors keep the guest on compatible hardware. Use `required` to reject Windows starts on an incompatible cluster or `off` to use the ordinary virtual hardware. Linux guests are unchanged. These options affect newly created VMs.

### Prepare a Windows guest

Build the matching agent on Windows with `cargo build --release --locked -p goldenhoop-agent`. Inside a dedicated isolated guest only, register the executable as the `GoldenHoopGuest` Windows service with argument `windows-service`. Use a non-administrative service identity with access to COM1 and its own workspace, which defaults to `C:\Workspace`. Set `GOLDENHOOP_ISOLATED_AGENT=1` in the service environment only. Use `GOLDENHOOP_GUEST_WORKSPACE` to select another guest-local path. Keep this service off the host and never install control credentials in the guest.

The controller uses the private serial interface. File tools take project-relative paths. Discover the actual versions using `environment_list` or `sandbox_catalog`. A global creation grant can use `sandbox_allocate`. A paired grant stays bound to the original project. Reboot and stop require a separate explicit grant. Existing grants retain their permissions.

## Windows desktops and offline archives

Use a dedicated KubeVirt namespace and a licensed, preinstalled SATA-compatible Windows disk on a bound Filesystem PVC. Run `goldenhoop windows --help`. This command only prints the planned object.

```bash
goldenhoop windows --context "$CONTEXT" --namespace "$NAMESPACE" manifest --id "$VM_ID" --pvc "$WINDOWS_PVC" --uefi
```

Choose a fresh UUID for `VM_ID`. Change `manifest` to `start` to submit the object. Retain the Kubernetes UID. Use the same context and namespace with `status "$VM_ID"`, `connect "$VM_ID" --uid "$UID_FROM_KUBERNETES"` or `stop "$VM_ID" --uid "$UID_FROM_KUBERNETES"`. Save any work before stopping the VM. The [ephemeral disk](https://kubevirt.io/user-guide/storage/disks_and_volumes/#ephemeral) discards writes on stop. Pod network attachment is disabled. Check Windows readiness through virtctl. This path has no Linux sandbox API or Firecracker hibernation.

Use `goldenhoop backup archive --store "$COLD" pack "$SOURCE"` on a quiesced disk or image in a private storage area. Save the archive ID. Subsequent captures reuse identical compressed 4 MiB chunks. Use `restore "$ARCHIVE_ID" "$NEW_PATH"` for a new output file, or `extract "$ARCHIVE_ID" "$NEW_PATH" --offset 0 --length 4096` to read a verified range. Keep storage separate from active files and protect it with encryption and backups. Archive extraction does not transfer ownership of a live VM. Memory snapshots retain the [single-resume rule](public-snapshot-restoration.md).

<a name="scheduled-images"></a>

## Supervised Kubernetes images

The trusted cluster installer accepts an administrator-prepared Linux amd64 OCI archive. Each image contains the release's verified static supervisor at `/usr/local/bin/goldenhoop-agent` and the workload tools. Validate the entire image and its provenance before approval. A plain local Docker export cannot substitute for this archive.

The root-private JSON object maps each selected name (`python`, `nodejs`, `rust`, `browser`, `office`, `ai-coding`, `data-analysis`, `vscode`) to a complete repository reference pinned with `@sha256:` and the manifest digest. Set `io.containerd.image.name` on every descriptor in `index.json` to that same reference. The archive must contain precisely those descriptors. The installer checks CRI identity and config hashes. A node without an approved image cannot run that environment.

To build graphical development environments use `scripts/build_supervised_catalog.py` from the source tree with a reviewed digest-pinned source catalog, the matching static agent, containerd and a verified read-only desktop root filesystem. Supply `environments.tar`, `environments.json` and `desktop-environments.json` together to the installer. Only list environments tested with a working graphical session. A command-only image needs the actual display binaries and session support before it can be advertised.

<a name="pair-agent"></a>

## Pair a sandbox and continue development

1. Select a development environment such as Python and **Keep project files and dependency caches**. As the administrator, select **Connect Agent**. Review the role, lifetime and optional permissions.
2. Generate a pairing invitation, select the client and operating system, then copy the prompt to the agent. Setup verifies the CLI and Skill files and registers MCP. Windows uses the current user's Credential Manager. Linux needs an unlocked Secret Service and `secret-tool`. Keep credentials out of prompts and configuration files.
3. Within ten minutes, compare the 12-character client code with the one in the console. Approve only when both the code and the permissions match. Complete confirmation with `goldenhoop agent confirm --profile <name>`. Use the absolute CLI path in the setup receipt if the CLI is outside PATH. Reload MCP or start a new session.
4. Start with `sandbox_connect`. Use `files_list`, `files_read_batch`, `files_write_batch` and `sandbox_exec`. For existing files supply the last verified digest. Batched writes verify each file separately. Reconcile partial results before retrying.
5. With automatic saving enabled, a successful synchronous execution with confirmed cleanup attempts to save a revision. If saving fails, check the version before trying again. Use `workspace_save` with the observed expected_version and one stable request key. For longer jobs use `execution_start`, resume `execution_events` from the last confirmed cursor and save separately.

| Setting | Effect |
| --- | --- |
| Viewer | Read the authorized project's files and status. |
| Developer | Edit and execute. Saving, automatic saving and following a project across wake are separate choices. |
| Maintainer | Optionally change the project allowlist or delete a stopped project. |
| Submission budget | Each distinct command or terminal start counts once. Zero gives unlimited submissions. Interactive keystrokes do not count. A finite budget disables scheduled jobs. |

Review recent communication, expiry and remaining budget under **Agent access**. Rotation preserves the project, expiration and used budget. Each agent can have a separate grant. Agents using one project share files. Use separate sandboxes for isolation. Executing in an online project also gives access to its approved network and service proxies.

```bash
goldenhoop agent profiles
goldenhoop agent doctor
goldenhoop agent connect
goldenhoop agent exec -- python3 -m unittest
goldenhoop agent sync ./project
goldenhoop agent sync ./project --apply
goldenhoop agent sync ./project --pull
```

Select a default with `agent use <name>`. Sync previews changes unless you add `--apply`. It writes changed files, stops on conflicts and never propagates deletion. Review the selected directory even though common credential, dependency and build paths are skipped. Folder import and Agent sync accept up to 4,096 files, 16 MiB per file and 256 MiB in total. Agent sync also bounds traversal to 16,384 entries including directories. These checks do not guarantee that a compressed revision with dependencies will fit.

Use `goldenhoop agent launch codex -- "Run project tests remotely"` for a separate read-only session with built-in shell execution disabled and a paired MCP configuration. You can also choose `claude-code`. Use `--dry-run` to inspect the arguments. Ordinary client settings stay unchanged. External orchestrators can use `goldenhoop agent remote-only` with one JSON request per line, such as `{"tool":"sandbox_connect","arguments":{}}`. It accepts only permitted remote tools. Bound any extra plugins or hooks separately in the host client.

### Publish verified CLI downloads

The administrator can provide the matching CLI through the same HTTPS origin as the console. Build the `goldenhoop-cli` package for each client platform from the approved revision. Compute the SHA-256 of each executable separately. Place the binaries next to the shared control settings file, using the full lowercase digest in each name.

| Platform key in `agent_clients` | File name |
| --- | --- |
| `windows-x86_64` | `goldenhoop-windows-x86_64-<sha256>.exe` |
| `windows-guest-x86_64` | `goldenhoop-windows-guest-x86_64-<sha256>.exe` (optional Windows guest service, built from `goldenhoop-agent`) |
| `linux-x86_64` | `goldenhoop-linux-x86_64-<sha256>` |

In that JSON file set `agent_clients` to a map from each published platform key to its full digest. Reload the control service during a maintenance window. Verify `/console/clients/manifest.json` and compare each published download with its original digest. These files are public. Keep credentials and private configuration out of them. If a platform is omitted, install a verified matching CLI on that client first.

<a name="skill-updates"></a>

## Check the Skill periodically

Paired clients share `goldenhoop agent check`. Use `--force` to refresh immediately, or `--watch` to stay in the foreground. Use a single check if a scheduler is already active. After reviewing a change, run `goldenhoop agent update` and reload the client. The CLI and MCP share a binary. Checks use public data without an API key.

For manual Skill installations, choose an interval under **Agent access**. Copy the installation prompt for a new agent or the check prompt for an existing installation. Both use the current service address. If the installed Skill lacks `scripts/updates.py`, review and update the complete bundle once. Set `GOLDENHOOP_ENDPOINT` and run one of these commands inside the installed Skill.

```bash
python -B scripts/updates.py
python -B scripts/updates.py --force
python -B scripts/updates.py --watch --interval-hours 12
```

The default interval is 24 hours. An on-demand agent checks at the next use after the interval expires. The third command stays in the foreground until interrupted. Interrupted transfers and invalid manifests leave the last successful check time unchanged. Watch mode retries after five minutes. Set `GOLDENHOOP_SKILL_CHECK_HOURS` to a value between 1 and 720. Checks compare public digests and local changes without sending an API key or replacing files. Exit code 0 means a match, 10 means differences and 1 means verification failed. Verify the same-origin manifest, archive and individual SHA-256 values before approving any replacement.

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

Start the web app in a supported local container, Kubernetes gVisor or Kata sandbox. A read-only preview link loads the root UTF-8 document up to 2 MiB with scripts and external resources disabled. Keep this link private and revoke it when finished. It expires within ten minutes. For an interactive app, choose **More → Service preview → Open app** next to its port. The browser opens a separate origin for scripts, styles, forms, server sessions and WebSocket traffic. Choose **Close preview** to disconnect it without stopping the app. Keep the single-use URL private. The HTTPS gateway needs a reachable temporary TCP port on its existing IP with the same client allowlist. Direct loopback API previews run on the API host. If the network allows only the console port, use the local command below. In the console, select **More → Service preview**. Alternatively, set `SANDBOX` on your computer to its sandbox ID and run `goldenhoop preview "$SANDBOX"`. The command lists ports owned by the workload user.

If the app listens on port 5173, run `goldenhoop preview "$SANDBOX" --port 5173 --seconds 600`. Open the temporary local address in Edge or Chrome on the same computer. Preview supports HTTP and WebSocket. Press Ctrl+C to revoke access. Expiration, sandbox termination or loss of permission also closes the connection.

See [record and replay](desktop.md#replay) to save a desktop video. The task timeline replays retained execution output and shows the last 128 file API changes, desktop lifecycle requests and operator handoffs. It does not track filesystem activity inside a command. Full audit history requires administrator access.

<a name="fork"></a>

## Run independent experiments from a snapshot

Set `SNAPSHOT` to the ID of a [ready root disk snapshot](public-snapshot-api.md) and run `goldenhoop fork "$SNAPSHOT" --count 3 --key experiment-17`. This starts three independent sandboxes with a 600-second lifetime each. Use a new key for each experiment and reuse the original key after an interruption.

Check each sandbox ID and error. Run `goldenhoop delete ID` for each sandbox when finished. Python, Rust and TypeScript support `client.fork(snapshot, target, key)` to start one copy at a time. To continue a running process, use a [memory snapshot with independent copies](public-snapshot-restoration.md).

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

Under **System administration → Cluster and nodes**, administrators can see separate estimates for regular sandboxes and hibernating desktops. Both draw on one quota. A development sandbox with a graphical display still counts as a regular sandbox. Warm instances and pending cleanup continue to consume quota.

For example, if the shared budget allows six regular sandboxes and the node has two available VM slots, it can start at most two hibernating desktops. The estimates cannot be added together. Scheduling and actual resource usage can reduce availability. If there is no estimate, check the node and the desktop worker. The shared API checks the registered worker, installation, node identity, boot ID and pool before showing its capacity.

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
