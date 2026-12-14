# Runtime diagnostics

[简体中文](diagnostics.zh-CN.md)

## Probe the service

The current `main` branch adds three HTTP probes. For Alpha 2 use
authenticated `/healthz` and `goldenhoop doctor`.

| Probe | What it tells you |
| --- | --- |
| `GET /livez` | `204` means the API process responds. It needs no credentials and does not contact metadata or the worker. |
| `GET /readyz` | `204` means metadata responds and a current worker is registered. `503` means one is unavailable. Use a read key. Check `goldenhoop profiles` separately for the requested runtime. |
| `GET /metrics` | Prometheus text with worker readiness and heartbeat age, create request time, and cleanup counts. Scrape with a dedicated installation-wide read key. |

The create duration measures server admission, which ends before sandbox
startup. It starts when a request reaches the create handler; counters reset
when the API restarts. The cleanup gauges distinguish `unknown`, outstanding
termination cleanup, observations over 300 seconds old, and missing
observations. The latter two describe when the worker observed the sandbox;
they do not measure time in cleanup. Overlapping gauges are not additive.
The heartbeat age metric is absent until the worker has registered. These
probes return no sandbox IDs, worker URLs or secrets.

## Monitor operations

Scrape one active API endpoint per installation, or its HA gateway. Use an
installation-wide read key and a private credentials file. Set Prometheus
to load [the alert rules](../packaging/monitoring/alerts.yaml), then import
[the dashboard](../packaging/monitoring/grafana.json) into Grafana and select
the Prometheus data source. The sample alerts assume the job name below.
Tune the thresholds after collecting a workload baseline.

```yaml
scrape_configs:
  - job_name: goldenhoop
    scheme: https
    scrape_interval: 30s
    scrape_timeout: 8s
    authorization:
      credentials_file: /run/secrets/goldenhoop-monitor
    static_configs:
      - targets: [lab-gh.control.svc.cluster.local:443]
```

| Series after the `goldenhoop_` prefix | What the observer measures |
| --- | --- |
| `lifecycle_seconds` | Histogram by operation and terminal outcome. Admission to committed create, termination, snapshot capture, restore or collection. Totals come from retained operations in the database. |
| `operations_pending`, `executions_pending` | Pending and running operations and executions. |
| `execution_stream_connections`, `execution_stream_executions` | Open command and session event streams and the number of distinct executions they follow. |
| `execution_stream_cache_hits_total`, `execution_stream_refreshes_total` | Requests served from a shared event page and page refreshes from storage. One refresh can use several SQL queries. |
| `file_transfers_active` | Binary transfers using the eight API slots, including aborts awaiting cleanup. Each workspace can also hold up to four active transfers. |
| `oldest_cleanup_seconds` | Age of the oldest outstanding termination or snapshot collection request. |
| `worker_action_seconds`, `worker_action_failures_total` | Per-worker reconciliation, Kubernetes placement attempts, and S3 list, read, write and delete requests. Placement includes runtime admission and retries. |
| `cleanup_failures_total`, `artifact_residues_total` | Failed termination reconciliation attempts and observed late artifacts. Retries can observe the same residue. |
| `quota_*_available` | Remaining installation capacity after outstanding reservations. |
| `nodes_sampled`, `nodes_cpu_millis`, `nodes_memory_bytes`, `nodes_*_utilization_ratio` | Count, aggregate usage and utilization against allocatable capacity for recent [capacity samples](agent-workspaces.md#cluster-capacity). |
| `checkpoint_disk_available_bytes`, `checkpoint_limit_bytes` | Free space on the Firecracker data filesystem and the configured checkpoint policy ceiling. |
| `disk_used_bytes`, `disk_available_bytes` | Usage and free space on the API process's root filesystem. |

Worker counters reset on restart or failover. If the worker or Node API
cannot be reached, its measurements are omitted. A scrape may still
report outstanding work using the metadata store. For startup P95 use
the successful create bucket rates over the selected time window.

```promql
histogram_quantile(0.95, sum by (le) (rate(goldenhoop_lifecycle_seconds_bucket{operation="create", outcome="succeeded"}[5m])))
```

Set `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` on the API and worker to an
OTLP/HTTP JSON collector such as `https://collector.example/v1/traces`.
Plain HTTP is limited to loopback. The optional exporter follows a W3C
`traceparent` across authenticated API and private worker HTTP calls.
Spans carry route templates, timestamps and status codes. The exporter
uses a bounded queue and drops spans on overload. Asynchronous lifecycle
completion is measured by the durable operation histogram.

## Check an installation

With an Alpha 2 or newer CLI, run `goldenhoop doctor` with a read key that
can list sandboxes. The result
reports the API's worker registration, the number of sandboxes scanned,
and a cursor for the next page. If the worker is unavailable, inspect the
worker service logs and its database connection before retrying a create.

- For a failed create, use the original IDs printed by the CLI:
  `goldenhoop doctor --sandbox ID --operation OPERATION_ID`.
  Check the operation state and error code; a retry uses the original
  idempotency key. With a resource-scoped key, name its sandbox explicitly.
- For collection, look at `cleanup`. `cleanup_unknown` requires an actual
  runtime observation. `cleanup_observation_stale` means the sandbox is
  retiring and its last observation is at least `--stale-seconds` old
  (default 300); that age is not the time spent in cleanup.
  Leave the worker and store in place until the original resources are
  confirmed absent. A missing observation is reported separately.

The command is read only. An empty page or a successful command exit does
not prove the installation is healthy or that other pages are clean.

`GET /v1/sandboxes/{id}/diagnostics` returns the durable sandbox record together with a fresh worker observation. The Rust/Python SDKs provide `diagnostics(id)`; the CLI provides `goldenhoop diagnostics <uuid>`. Authentication and ownership checks also apply to diagnostics. The API does not open a Docker connection.

`runtime` is null only after the worker confirms that no owned runtime exists. A stale/unreachable worker returns BackendUnavailable; it does not return a zero resource sample or claim the sandbox is gone. Runtime inspection and usage collection have separate timestamps because they are separate observations.

The runtime record includes running/paused flags, an exit code only after observed exit, and Docker's OOM flag. These do not prove why a runtime failed internally. The durable sandbox reason retains an observed unexpected exit after removal.

Usage fields are cumulative CPU nanoseconds, cgroup-accounted memory bytes and host task count. They include supervisor/runtime overhead, as described by the [Docker stats API](https://docs.docker.com/reference/api/engine/version/v1.53/) and [gVisor resource model](https://gvisor.dev/docs/architecture_guide/resources/). Memory is the raw cgroup usage, without the CLI's cache adjustment. Host tasks are not guest process counts.

Usage is not sampled for a paused or stopped runtime; it is null. A bounded metrics request failure leaves usage null and supplies `usage_error`. Missing counters remain null. No previous sample is presented as current, and missing data is never replaced with zero. Metrics are snapshots, not a retained time series.

The worker's actual startup probe only advertises Diagnostics when it can collect the three counters with a valid sample identity and timestamp. Supported runtime profiles may still encounter a later metrics error, which remains explicit in the response. Public diagnostics exclude Docker IDs, host PIDs, mount paths, daemon sockets, credentials and raw backend payloads.

The actual API suite allocates and touches 32 MiB, observes a memory/CPU increase, pauses and resumes the guest, cancels the workload, and verifies runtime absence after deletion. It also refuses fresh diagnostics while the worker heartbeat is stale. The driver suite verifies that another installation cannot inspect a resource's metrics. Each suite collects its own containers, volumes, processes and temporary files after both successful and failed runs.
