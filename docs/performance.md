# Sandbox performance

[简体中文](performance.zh-CN.md)

How long does a new sandbox take to become usable? How many tasks actually finish when requests keep arriving? This benchmark exercises the public API of a single Linux host running `local-gvisor` and SQLite, with the agent image already loaded. The results describe that fixture, not a production capacity limit.

## Results

<!-- benchmark-results -->

The [live dashboard](https://mark0-cn.github.io/GoldenHoop/docs/performance.html) shows up to 12 successful manual baselines from the past 90 days. Each point is the median of five rounds at four concurrent clients: one series for per-round readiness p95, another for lifecycle throughput. Disconnected points indicate different host or runtime conditions. Open a run to download the original JSON with all samples and cleanup observations.

## Run a measurement

In [Checks and documentation](https://github.com/mark0-cn/GoldenHoop/actions/workflows/ci.yml), select **Run workflow** on `main`. Choose **quick** to inspect one run in Actions or **baseline** to update this dashboard. One installation serves all scenarios. Normal PRs, scheduled checks and releases do not start this suite.

| Scenario | Quick | Baseline |
| --- | --- | --- |
| Burst of complete lifecycles | 40 each at 1, 2 and 4 concurrent clients | Five rounds of 40 at 1, 2, 4 and 8 clients |
| Steady arrivals | 1 task/s for 60 seconds | 1, 2 and 4 tasks/s for five minutes each |
| Offline Agent task | 10 independent sessions of 10 steps | 50 independent sessions of the same 10 steps |

Readiness ends after a real file write and verified read through the sandbox API. Latency percentiles use successful samples. Always read them alongside failures and unconfirmed cleanup. Burst throughput counts successful, fully collected lifecycles per wall-clock second. For steady arrivals, the throughput numerator counts only tasks finished within the submission window; a full client queue counts as **not submitted**. Tasks finished while draining appear separately in the final success count. One Agent session runs all ten steps on one sandbox, including a code edit and test, and counts as one task.

## Measure API requests, commands and file transfers

Select **matrix** in the manual workflow above. To keep creating, using and collecting fresh sandboxes after the measurement, set **soak_seconds** to 1–3600. Download `matrix.json` from **Artifacts → performance-matrix-…**. Check for `result: passed` and `cleanup: complete`. Each `unmeasured` entry gives its reason.

| Question | Report field |
| --- | --- |
| How many requests finish per second? | `api` reports QPS and p50, p95 and p99 latency for concurrent reads of running sandboxes. Each request opens a connection, so timing includes client and network overhead. |
| How long does provisioning take? | `cold` measures a fresh start with an image already on the host. `pool` measures a claim from ready inventory. Each measurement ends after checking the running state and is validated with a command. |
| When does the command respond? | `commands` times both the first nonempty stdout event and verified successful completion with cleanup, starting at submission. |
| What do transfers cost? | `files` reports upload and download times and aggregate throughput for a 4 MiB round trip per client. It checks length and SHA-256, and reports CPU seconds and peak resident memory sampled every 50 ms for the API and worker. |
| Where does work wait? | `metrics` includes pending database records in `operations_pending` and `executions_pending`. Scheduler `queue_depth` counts buffered IDs waiting for a slot. The `create_dispatch` and `command_dispatch` histograms measure time from record creation to dispatch. |

To measure your own installation, use Python 3.11 or newer in the checkout. [Configure the endpoint and API token](clients.md), then set `AGENT_IMAGE_ID` to the approved local image ID (`sha256:` followed by 64 lowercase hex digits). This command creates temporary sandboxes and a standby pool and checks collection. On the same Linux machine, add `--api-pid` and `--worker-pid` to sample the service processes.

```bash
python3 -B tests/performance_matrix.py --image "$AGENT_IMAGE_ID" \
  --concurrency 4 --samples 6 --file-mib 4 --soak-seconds 60 --output matrix.json
```

Run again with a fresh output filename and `--baseline matrix.json`. Match the hardware, runtime and service configuration before interpreting `change_percent`. Positive latency changes mean slower responses. Positive throughput changes mean faster transfers. On a dedicated host, use `--soak-seconds 259200` for a 72-hour run. Supply local `--api-pid` and `--worker-pid` values to record initial, final and peak sampled resident memory and CPU time under `soak.processes`. The soak samples both processes every five seconds.

- For root disk capture and restore, use `--profile local-firecracker --snapshot` and pass the required resource limits as JSON with `--resources`. A restored sandbox must read the original marker.
- To time the first frame, hibernation and the first frame after resume, add `--desktop` on a Firecracker desktop installation with the current [Python SDK](clients.md). This uses the server's default desktop image.
- To measure placement, use `--profile kubernetes-gvisor --kube-context CONTEXT --namespace WORKLOAD_NAMESPACE` with the approved image and resource limits. The script checks Pods and nodes with `kubectl` and reports per-node command times when at least two ready nodes actually run the batch.

## Read the hardware and recovery measurements

Open **Artifacts** on a GitHub Actions run that exercised the corresponding fixture. Each artifact name includes the run ID and attempt. Its `acceptance_sha256` matches the original acceptance JSON from that attempt. Upload requires a passing exercise and confirmed resource collection.

| Artifact | Measured intervals |
| --- | --- |
| `performance-desktop-…` | Three browser connections to a KVM desktop, including two after resume. The first frame must show a real desktop. Each sample times a click and typing until a changed frame, then checks the text inside the guest. The first two also time hibernation and resume. |
| `performance-helm-…` | Rollback after an invalid upgrade, election of the replacement primary, access to the original sandbox, node service restart through successful completion of the original command, and workload collection. |
| `performance-multinode-…` | Join, restart, maintenance and retirement of a peer in a two-VM private K3s cluster. The selected node runs sandbox creation, installer reapplication, a command that reads back the original file and sandbox removal. |

The desktop fields `received_bytes_per_second` and `sent_bytes_per_second` average binary WebSocket payload bytes from viewer navigation to the first verified frame change after input. Input timing includes the mouse action, paced typing and browser screenshot. The CLI's SDK screenshot measures a separate path.

Recovery timings include polling and service readiness checks. The two-node exercise verifies that the original peer process survives. For per-node timings under distributed load, use the `--kube-context` measurement above. The manual workflow uses the single-host fixture. Helm and two-node samples come from full audit or release acceptance.

## Recover from overload

Each API process normally admits 64 requests and queues up to 64 more in arrival order. A full queue or a wait exceeding 100 ms produces HTTP 429. For a retryable rejection, wait for `Retry-After` and repeat the same request with its original idempotency key. For HTTP 408, check client upload progress. The API waits at most 25 seconds for the next chunk and 300 seconds in total for incoming body bytes.

Set `GOLDENHOOP_API_CONCURRENCY` (1 to 4096) in the API service environment and restart the process to change the limit. Cleanup and management requests each reserve one eighth of that limit, rounded down and clamped to 1–16 slots. With the defaults, each reserve has 8 slots even when all 64 ordinary slots are in use.

Check `goldenhoop_api_queued` and `goldenhoop_api_rejected_total` in the [dashboard](../packaging/monitoring/grafana.json). If `goldenhoop_scheduler_pressure` stays at 1, inspect host memory, disk IO and metadata query latency. The worker lowers dispatch limits and pauses standby replenishment but keeps two collection slots. Scheduling resumes automatically when pressure clears. The [alert rules](../packaging/monitoring/alerts.yaml) cover recurring rejection, slow uploads and sustained throttling.

## Compare runs and investigate CPU use

Compare the latest run with the median of the last three comparable baselines. A readiness p95 increase of both 20% and at least 50 ms, or a throughput decrease of 20%, is a prompt to investigate. These thresholds do not gate merges. For a release-to-release claim, run the revisions on equivalent hardware; a comparison of shared runners cannot establish causation.

To investigate a particular workload, select its optional flame graph when launching the benchmark. After the timed run, CI replays that workload for up to 120 seconds while sampling API and worker CPU separately. Frame width represents a share of that process's user-space CPU samples, not time waiting on Docker or SQLite. Graphs are tied to the run and commit shown; unavailable diagnostics do not alter the official timing. The [release acceptance benchmark](lifecycle-benchmark.md) is a separate measurement.

To inspect steady arrivals for the first time, select **quick + steady** on `main`. Read **CPU profile** in the Actions summary, then open **Artifacts → benchmark-quick-…** to download whichever of `api.svg` and `worker.svg` were generated. Choose **baseline** when you also want the results on the English and Chinese performance pages.

Each process must pass its own quality checks. For example, if more than half the API samples have unknown leaf frames, you can still open a qualifying worker graph. The summary names the affected process. In the same artifact, `report.json` lists empty stacks, unmapped addresses, missing function names and other causes under `profiling.diagnostics` for processes that failed the quality checks. A process or binary identity mismatch invalidates the entire capture. Raw stacks are never uploaded, so a graph cannot be recovered from an old run.
