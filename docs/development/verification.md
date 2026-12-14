# Verify GoldenHoop

[简体中文](verification.zh-CN.md)

<a name="choose-a-ci-run"></a>

## How checks run

| What you need | How it starts | Where to look |
| --- | --- | --- |
| Check a proposed change | Open or update a PR to `main`. **Checks and documentation** selects cases from the changed files. | The PR's **Checks** tab. Start with **GoldenHoop PR gate**. |
| Update the documentation site | The PR checks the HTML and runs the applicable tests. On `main`, Actions builds the merged site, verifies the merged PR's successful gate, then deploys. | **Actions → Checks and documentation → Verify merged PR gate → Deploy documentation**. |
| Audit the CI catalog or a shared test recipe | Open or update the PR as usual. The same workflow runs the full audit, including package and install checks, with read-only permissions. | **Affected checks → Select cases** in the PR run. |
| Check for regressions on `main` | **Acceptance** runs daily at 18:19 UTC (02:19 UTC+8) with the full audit matrix. | **Actions → Acceptance → Daily regression**. |
| Verify and publish a version | Start [**Release**](release.md#start-a-release) on `main`. It starts **Acceptance** on the exact release candidate. | Follow the Acceptance link in the Release request summary, then check the promotion run. |
| Review the weekly dependency batch | Dependabot groups scheduled updates, and a successful PR run triggers the automatic merge decision. | **Merge eligible Dependabot updates → review** and the PR's ordinary **Checks** tab. |

The PR gate links directly to failing jobs and steps. Runtime and installer
jobs include a summary of the stage, exception type and cleanup when a
failure receipt is available. Treat unknown cleanup as unverified.

CI selects each case once, even if several files match it. A new commit cancels
the older run for the same PR, and merging into `main` does not repeat PR
checks. Changes to workflows or actions also run workflow lint. The PR and
daily runs can test packages but do not publish them. The manual dispatch
for **Acceptance** is reserved for release candidates started by **Release**.

Dependabot opens one weekly PR for routine version updates across Cargo, the
Rust toolchain, Python and npm SDK dependencies, GitHub Actions and the Docker images under
`images/agent`, `images/host` and `images/server`. Including
[`rust-toolchain.toml`](../../rust-toolchain.toml) in the group lets CI check
the compiler against both Docker builders in the same PR. Security alerts
can still produce separate PRs without waiting for the weekly batch.

After the ordinary PR gate passes, **Merge eligible Dependabot updates**
verifies the bot's signed commits and inspects every changed file using
policy from `main`. A batch containing only recognized minor, patch or image
digest updates merges automatically at the exact tested commit. A major
upgrade, a new package maintainer reported by Dependabot, a change to
permissions, workflow commands or configuration beyond
dependency references, or a change the policy cannot classify leaves the
**whole PR** open for a maintainer. See the `review` job for the reason.
Failed checks still block merging. If the head changes, the new head needs
its own checks; a branch behind `main` needs a normal rebase first.
When an automatic merge changes a Pages input, it requests the same merged-PR
gate and site deployment as a push to `main`. This does not start a benchmark.

## What CI caches

CI reuses build inputs; every selected runtime case still runs against the
candidate. If a failure happens during setup, the job that produced the input
is the first place to look:

| Input | How it is reused |
| --- | --- |
| Six-language dependencies and agent | **Prepare shared Maven dependencies and agent** builds the agent once per run. The runc, gVisor and S3 API cases verify the image archive and Maven seed by immutable ID and digest before running independently. |
| Rust dependencies | Jobs restore compatible dependencies by platform, compiler, Cargo inputs, build profile and target. Successful builds on the default branch populate the shared caches; a miss on a PR is a normal cold build. |
| Routed IPv4 network tests | The runc and runsc policy and packet suites run independently using the same checked host binaries and fixture images. The verifier requires both producers for each runtime. |
| Kubernetes gVisor tests | Lifecycle and volume tests share a compiled test harness. Source tests also share the server binaries, guard and agent image. Installation tests run the server, guard and agent from the verified candidate package. |
| kind, gVisor and CNI tools | Each runner checks the downloaded or restored tool against the [pinned upstream digest](../../.github/actions/ci-tool-archive/pins.txt) before using it. |
| Firecracker guest tests | Continuation, restore, placement, template and image tests share the same checked Rust binaries, rootfs, image builder, VMM and kernel. Each job loads its own images. The browser desktop uses its dedicated image. |

The preliminary report starts four online and seven offline installer jobs on
independent VMs. The final release report is generated after all eleven succeed.
It binds each receipt to its exact execution and checks the workload and cleanup.
The cluster case also installs the packaged Helm chart and exercises failover.
TypeScript-only pull requests run the package build and tests in the scope job.
Scheduled and release jobs use the same `python -B scripts/check.py typescript`
entry point as the local `all` check. It installs locked dependencies in a
temporary project to preserve the working copy.

Maven, shared binaries and Firecracker guest jobs download fixtures by the
artifact ID from their producer in the same workflow run. A retry can reuse
that ID even when the run has more than 100 artifacts.

Acceptance reports, sandbox state and release candidates are never supplied by
a dependency cache.

## Timing and cache statistics

**Select cases** summarizes the five most recent completed, single-attempt
daily audits. The table shows elapsed and runner minutes, longest delay from
job creation to start, and failed or timed-out jobs as a fraction of executed
jobs. Start delay includes waits for dependencies. The planner queues longer
jobs first within each matrix using median successful execution times. New
cases and runs without GitHub history use estimates derived from the timeout.
History only affects the order. **Verify selected checks and acceptance
reports** shows Cargo and tool cache hits over recorded matrix lookups.

## Read a PR check

**GoldenHoop PR gate** tells you whether the applicable checks passed. In
**Documentation and change scope**, find the documentation and scope checks.
For code changes, open **Affected checks → Select cases → Build the test matrix**
to see the job IDs and then open the relevant job log.

| If the PR changes only … | What runs |
| --- | --- |
| `README.md` | Documentation checks. **Affected checks** is expected to be skipped. |
| Quickstart prose or homepage styling | Documentation and site checks. |
| A command, SDK example, manifest or expected output used by the quickstarts | Documentation and site checks, plus `host-quickstart` on Linux with Docker. It runs both SDK examples against the same service and compares their output to the guide. |
| `crates/core/src/lib.rs` | Documentation plus `rust-linux` and `rust-windows`. |
| `crates/firecracker/src/lib.rs` | Documentation, both Rust jobs, `kvm-prerequisites` and `kvm-core`. |

If the code needs a fix, push it to the PR. For a transient failure on the same
commit, [rerun the failed jobs](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs).
For a full PR audit or daily regression, the verifier uses the last actual
execution of each case within that run. If only runc reruns, its new result
and reports replace the old ones; the other cases keep their verified results.
A failed rerun, a missing report or an expired artifact still blocks the gate.
Release candidates require a complete attempt; follow the
[release retry procedure](release.md#retry-a-failed-release).

## Add or change a CI case

Extend an existing test or fixture if it can cover the change. If you need a new
case, define its job ID, inputs, and phase in the [case catalog](../../scripts/ci_cases.json).
Update the [shared planner](../../scripts/ci_plan.py) if changed paths should
select it. Register each new top-level `tests/test_*.py` in
[the test registry](../../scripts/check.py). Regular tests run in the Python
suite. Separate fixtures declare their own entry point and prerequisites.
The documentation gate rejects missing and unregistered files and checks
OpenAPI compatibility and generated SDK types. Keep the daily and release
coverage in the catalog and planner.

From the repository root, test the routing and preview the selection for the
commits in your PR. Use the PR's base ref in place of `origin/main` if different:

```sh
python -B tests/test_ci_plan.py
python -B scripts/check.py scope "$(git rev-parse origin/main)" "$(git rev-parse HEAD)"
```

## Run the quickstart from source

On an Ubuntu 24.04 x86-64 test host with Docker, Bash, curl, jq, OpenSSL,
Python 3.11+ with venv, rustup and a C toolchain, run the following from the
repository root with port 18080 free:

```sh
python3 -B scripts/check.py source-quickstart
```

This builds the API, CLI, agent and both SDKs from your checked-out commit, then runs the
Python, Rust and CLI examples and verifies cleanup. To check the installation
instructions exactly as a reader sees them, use
`python3 -B scripts/check.py published-quickstart` on the same host. That
path takes its binaries, agent and SDKs from the published release.

## Before running real-backend checks

Use the PR's selected cases for routine changes. For a local investigation,
start with the existing fixture for the affected runtime or installation path.

Before running a fixture locally, confirm the Docker context or daemon and,
for Kubernetes, the cluster and namespace. Use a dedicated kubeconfig for a
disposable cluster. Run checks that install or upgrade services or change
host configuration in CI or on an explicitly authorized test target. If no
suitable environment is available, record the case as unverified.

## What makes a run acceptable

Record the commit, runtime/image versions, operating environment, input,
expected and observed outcome, and confirmed cleanup. Separate passed,
failed, unknown, environment unavailable and capability unsupported.
Mocks and skipped runtime jobs do not establish a real capability.

Use the same core create, execute, file, expiry and delete contract on
actual runtime families. Test failure, recovery and collection at the
relevant boundary. Acceptance verifiers check required jobs, run and attempt,
source fingerprints and actual observations. Each result must match its own
execution, including the tested revision and run. Missing reports, stale
source and unconfirmed collection fail the gate.

## Retained acceptance by milestone

| Stage | Scope of the historical result | Canonical record |
| --- | --- | --- |
| M3 | The tested Linux Docker runc-development and gVisor, policy and credential enforcement, and S3 baselines; seven jobs and 63 source-verified reports. | [Combined run](https://github.com/mark0-cn/GoldenHoop/actions/runs/45839996451) · [report](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-native-45839996451-archive.json) · [summary](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-stage-acceptance-final-summary.json) |
| M4 | 28 required jobs and 91 reports. Real KVM guest and lifecycle recovery, prepared images, memory/rootfs, templates and volume capture/restore with retained runtime, network and S3 checks. | [Combined report](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m4-stage-46451195398-report.json) · [verifier](../../tests/m4_stage_report.py) |
| M5 | Retained M4 plus actual cluster reports: gVisor public lifecycle and CSI, Kata QEMU, and private plus public Firecracker node paths. | [Verified report fixture](../../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) · [verifier](../../tests/m5_stage_report.py) |
| M6 | Packaged runtime, installation, upgrade, SDK compatibility and benchmark checks for Alpha 2. | [Candidate run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46806726710) (historical) |

The [roadmap](../roadmap.md) defines the complete scope. The
[runtime matrix](../runtime-capabilities.md) distinguishes platform tests
from optional capabilities that need a deployment probe.
[Physical NVIDIA acceptance](../kubernetes-gpu.md) is still pending and
required for the stable release. Keep generated reports in CI artifacts;
keep a raw fixture in Git only if a test reads it.

## What acceptance covers

The daily audit runs real runtime, network, storage, KVM, recovery and
Kubernetes cases on the scheduled revision of `main`. Release acceptance
tests those core runtime and cluster paths and adds packaged install,
upgrade, benchmark and SDK compatibility checks on the exact release
candidate. The separate NVIDIA hardware gate still applies to stable
releases from 1.0.0.

The Firecracker guest cases load shared binaries and images from the
same run, check their digests and use separate runtime fixtures. Installed
Kubernetes and native upgrade jobs use the archive verified in that run.
The final check rejects missing or mismatched case results, and keeps
acceptance reports in Actions artifacts.
