# Verify GoldenHoop

## Choose a CI run

| When | Use |
| --- | --- |
| Open or update a PR | **Pull request checks** runs automatically. Documentation-only changes run link and example checks. Python SDK changes run the SDK suite; internal Rust and Cargo changes run the Linux and Windows Rust suite. Shared or mixed changes run both suites. Changes to Actions also lint the workflows. The required **GoldenHoop PR gate** checks the selected result. |
| Change a runtime, image, install or upgrade path | Run **Focused checks** on the candidate branch and select the specific area and case. |
| Accept a milestone | Run [Stage acceptance](../../.github/workflows/stage-acceptance.yml) on the exact candidate. It runs the full software suite and the runtime and installation checks required by the chosen stage. |
| Verify or publish packages | Follow the [release procedure](release.md) using a passing M6 run for that revision. |

A newer update to the same PR supersedes the running checks for its older
commit. Merging a checked PR into `main` does not launch a second test run.
The same PR gate applies to Dependabot. Auto-merge is limited to a single
verified patch to `clap` (`Cargo.lock`) or `httpx` (the Python SDK manifest).
Other changes require review. Run the affected focused check for updates
to CI actions or runtime base images. Update the [Rust toolchain pin](../../rust-toolchain.toml)
and its two pinned Docker build images in the same PR when changing the compiler.

In GitHub Actions, select [**Focused checks**](../../.github/workflows/focused-checks.yml),
pick a branch and area, then set a case if needed. The first case in each row
is the default. A new run for the same branch and case cancels the older
focused run; other areas and cases can run independently.

| Area | Cases |
| --- | --- |
| `software` | `rust`, `python` |
| `agent` | `full`, `kernel` |
| `network` | `full`, `creation`, `credentials` |
| `storage` | `artifacts`, `recovery` |
| `firecracker` | `core` (boot, driver, lifecycle, recovery and checkpoint), `prerequisites`, `agent`, `restore`, `restore-cut`, `memory-public`, `memory-prepared` |
| `image` | `prepare`, `recovery`, `boot`, `placement` |
| `rootfs` | `inspection`, `barrier`, `producer`, `inspector`, `coldboot`, `public`, `prepared` |
| `template` | `catalog`, `pins`, `allocation`, `startup` |
| `volume` | `kvm`, `public`, `format`, `backing`, `aliases` |
| `kubernetes` | `gvisor`, `gvisor-volumes`, `kata`, `kata-public`, `firecracker`, `firecracker-public`, `install` |
| `host` | `install`, `release`, `upgrade`, `published` (public Python, Rust and CLI Quickstart) |
| `firecracker-install` | `volumes`, `upgrade`, `namespace`, `packaged` |
| `sqlite` | `upgrade` |

For example, check the credential broker and native convergence on your branch:

```sh
gh workflow run focused-checks.yml --ref <candidate-branch> -f area=network -f case=credentials
```

Use a focused run to verify the changed behavior. Formal acceptance still
requires the same-revision stage report with all required receipts.

## What makes a run acceptable

Record the commit, runtime/image versions, operating environment, input,
expected and observed outcome, and confirmed cleanup. Separate passed,
failed, unknown, environment unavailable and capability unsupported.
Mocks and skipped runtime jobs do not establish a real capability.

Use the same core create, execute, file, expiry and delete contract on
actual runtime families. Test failure, recovery and collection at the
relevant boundary. Stage verifiers check required jobs, run and attempt,
source fingerprints and actual observations. Missing reports, mixed
attempts, stale source and unconfirmed collection fail the gate.

## Retained acceptance by milestone

| Stage | Scope of the historical result | Canonical record |
| --- | --- | --- |
| M3 | The tested Linux Docker runc-development and gVisor, policy and credential enforcement, and S3 baselines; seven jobs and 63 source-verified reports. | [Combined run](https://github.com/mark0-cn/GoldenHoop/actions/runs/45839996451) · [report](https://github.com/mark0-cn/GoldenHoop/blob/d22cdb990116217247ffe43b8f883a42a0ccce6b/docs/evidence/m3-native-45839996451-archive.json) · [summary](https://github.com/mark0-cn/GoldenHoop/blob/d22cdb990116217247ffe43b8f883a42a0ccce6b/docs/evidence/m3-stage-acceptance-final-summary.json) |
| M4 | 28 required jobs and 91 reports. Real KVM guest and lifecycle recovery, prepared images, memory/rootfs, templates and volume capture/restore with retained runtime, network and S3 checks. | [Combined report](https://github.com/mark0-cn/GoldenHoop/blob/d22cdb990116217247ffe43b8f883a42a0ccce6b/docs/evidence/m4-stage-46451195398-report.json) · [verifier](../../tests/m4_stage_report.py) |
| M5 | Retained M4 plus actual cluster reports: gVisor public lifecycle and CSI, Kata QEMU, and private plus public Firecracker node paths. | [Verified report fixture](../../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) · [verifier](../../tests/m5_stage_report.py) |
| M6 | Packaged runtime, installation, upgrade, SDK compatibility and benchmark checks for Alpha 2. | [Candidate run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46806726710) · [published report](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-alpha.2/m6-stage-report.json) |

The [roadmap](../roadmap.md) defines the complete scope. The
[runtime matrix](../runtime-capabilities.md) distinguishes platform tests
from optional capabilities that need a deployment probe.
[Physical NVIDIA acceptance](../kubernetes-gpu.md) is still pending and
required for the stable release. Keep generated reports in CI artifacts;
keep a raw fixture in Git only if a test reads it.

## Run the retained stages

Run M4 after the focused volume contract passes. Supply actual KVM
evidence for image, volume, snapshot, restore and template paths. Keep
the retained software, runc-development, gVisor, network and S3 cases.
Verify native VM and fixture collection independently; a diagnostic trace
is not an extra passing capability.

For M5 select the same Stage acceptance workflow with the M5 input:

```sh
gh workflow run stage-acceptance.yml --ref <candidate-branch> -f milestone=m5
```

Use independent fixture jobs where runtime dependencies differ. The final
report must bind the retained M4 and all Kubernetes reports to the same
source and run attempt, with actual VM, backing and fixture collection.
For M6 and post-install verification see [release](release.md).
