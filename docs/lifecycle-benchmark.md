# Installed gVisor lifecycle benchmark

[简体中文](lifecycle-benchmark.zh-CN.md)

For manual load tests and historical results, see the [performance dashboard](performance.md).

The single-host installation workflow builds and verifies the candidate
archive, installs its API and worker as systemd services, and runs the
[installation contract](single-host-installation.md). It then benchmarks
the public API on actual `local-gvisor` sandboxes using the same installed
binaries. Failed attempts and cleanup observations stay in the raw report.

For the full sample set, use the `single-host-benchmark` artifact from
release acceptance for the revision being evaluated. PRs affecting the
installed host run a smaller sample set to verify the lifecycle.

Retain the raw samples,
revision, bundle hashes, image digest, host CPU and memory, OS, kernel,
Docker and runsc versions with any reported measurements. The same runner
also publishes the separate `single-host-install` functional receipt.

The image is already loaded and both services have exercised one sandbox.
The benchmark runs two recorded warmups, then 20 measured serial and 20
measured concurrent attempts by default. Each client creates a fresh
sandbox with one logical CPU, 256 MiB and a 128 PID limit, verifies a
16-byte nonce through guest file I/O, and runs a Python command that
updates the file. The workload does not use the network or a warm pool.
Concurrency bounds complete lifecycles, including observation and cleanup;
it does not claim that every create happens in the same instant.

| Measurement | Client clock boundaries |
| --- | --- |
| Create acknowledgement | Before `POST /v1/sandboxes` to HTTP 202 |
| Completed create operation | Same start to observed successful operation and `running` sandbox |
| Verified agent readiness | Same start to the first successful authenticated guest file round trip |
| Completed command | Before command submission to the observed terminal result, with exit status and exact file effect verified separately |
| Confirmed deletion | Before delete submission to API cleanup complete and absence of the original container and PID/start identity |

The polling interval is 120 ms. Each attempt also records a Docker stats
sample for the exact live container after the command. This is a host
observation of CPU, memory, I/O and PID usage at that point, not peak guest
usage. See [Docker stats](https://docs.docker.com/reference/cli/docker/container/stats/)
for its memory and PID accounting. The harness describes which boundaries
include HTTP, polling and cleanup, as in [OpenSandbox's performance methodology](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/architecture/fast-sandbox/performance.md).

Compare the serial and concurrent groups separately. The reported p50 and
p95 use the nearest rank of successful attempts; check the matching failure
and unconfirmed collection counts before comparing them. The evidence
describes this fresh-runner fixture and its preloaded image. It does not
measure image pulls, sustainable throughput, or a Kubernetes or KVM profile.

## Verified run

The [raw report](../tests/fixtures/milestone-receipts/m6-installed-gvisor-benchmark-46633913057.json)
for `03c8fc1` covers Ubuntu 24.04.5, Linux `7.0.0-1018-aws`, Docker
28.0.4, and runsc `release-20261123.2`. The x86-64 runner exposed four CPUs
and 16.46 GB of memory. Both groups passed all 20 measured attempts; the
two warmups passed as well. Every original container was collected.

| Milliseconds | Serial p50 / p95 | 4 clients p50 / p95 |
| --- | ---: | ---: |
| Create acknowledgement | 1.953 / 2.309 | 3.025 / 4.645 |
| Verified agent readiness | 286.870 / 290.664 | 325.110 / 358.866 |
| Command completion | 370.729 / 493.542 | 384.177 / 500.106 |
| Confirmed deletion | 261.896 / 263.186 | 148.045 / 271.589 |
