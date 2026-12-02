# Verify GoldenHoop

<a name="choose-a-ci-run"></a>

## How checks run

| Change or event | What GitHub runs |
| --- | --- |
| Open or update a PR to `main` | Documentation and the affected Rust, Python or real-backend cases. A pure documentation PR stays in the documentation job. |
| Change the test catalog or shared CI recipes | The same PR workflow runs a full audit, including installation and package verification, with read-only repository permissions. |
| Weekly on `main` | **Acceptance** runs the runtime and Kubernetes matrices, storage recovery and SQLite upgrade preflight. |
| Enter a version in **Release** | Acceptance tests the exact release commit and reports before the publishing jobs can start. See [start a release](release.md#start-a-release). |

The PR plans its work from the changed files. Examples: credential broker
changes check both network profiles, a Firecracker snapshot change checks
native recovery, and a Kubernetes installer change exercises the packaged
cluster paths. Read **Select cases** in the run to see what was selected.
The [case catalog](../../scripts/ci_cases.json) lists the validation cases.

Each case is selected once, even if multiple changed paths affect it.
A newer commit cancels the previous PR run, and a merge into `main` does
not repeat the PR checks. **GoldenHoop PR gate** requires the checks
selected for the change. Changes to workflows or actions also run
workflow lint.

Dependabot goes through the same PR gate. Only an allowed single patch
to `clap` or `httpx` can auto-merge; CI actions, compiler and base image
changes require review. Change the [Rust toolchain pin](../../rust-toolchain.toml)
and its pinned Docker build images together.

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

Check the existing coverage before adding a test. Extend the relevant
contract test or fixture when it can exercise the changed behavior. Add a
separate runtime case when the behavior depends on a distinct runtime boundary.

Use the same core create, execute, file, expiry and delete contract on
actual runtime families. Test failure, recovery and collection at the
relevant boundary. Acceptance verifiers check required jobs, run and attempt,
source fingerprints and actual observations. Missing reports, mixed
attempts, stale source and unconfirmed collection fail the gate.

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

The weekly job runs real runtime, network, storage, KVM, recovery and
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
