# Verify GoldenHoop

During development run the affected fixture. A targeted component pass
does not substitute for the full stage on the exact candidate. Use the
[stage acceptance workflow](../../.github/workflows/stage-acceptance.yml)
when accepting a milestone and the [release procedure](release.md) for
packages.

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
| M6 | Packaged runtime, installation, upgrade and benchmark checks. The published Alpha contains the accepted packages from an earlier candidate. | [Candidate run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46766771277) · [published Alpha report](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-alpha.1/m6-stage-report.json) |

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
