# Project status

[简体中文](progress.zh-CN.md)

Use the [quickstart](quickstart.md) to build from source, or check the
[runtime matrix](runtime-capabilities.md) before deploying on Linux x86-64.
The old Alpha downloads have been withdrawn. Future releases start in
[GitHub Actions](development/release.md#start-a-release) with a version number
and run acceptance on the exact candidate before tagging.

[CI](development/verification.md) selects affected checks automatically for
PRs. A daily audit covers the runtime, Kubernetes, packaging and installation matrix.

| Area | Historical acceptance result |
| --- | --- |
| Local workloads | [M3](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-native-45839996451-archive.json) passed the tested Docker runc and gVisor profiles and S3-compatible storage contracts. |
| Firecracker | [M4](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m4-stage-46451195398-report.json) passed its combined Firecracker/KVM stage and retained runtime checks. |
| Kubernetes | [M5](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) passed its cluster stage on the tested gVisor, Kata and Firecracker configurations. |
| Installation and upgrades | [M6](https://github.com/mark0-cn/GoldenHoop/actions/runs/46806726710) passed for the original Alpha 2 candidate, including the clean install and SDK package compatibility checks. |

The NVIDIA GPU implementation is available for validation on `main`.
**Physical GPU acceptance is pending.** The [stable v1.0 release
procedure](development/release.md) requires a signed report from the real
hardware run.

For feature work and release requirements see the [roadmap](roadmap.md).
For the original development log and per-run references, see the
[historical progress record](https://github.com/mark0-cn/GoldenHoop/blob/58dfad8ad6e9c6534d7e318b14255edef8170556/docs/progress.md).
