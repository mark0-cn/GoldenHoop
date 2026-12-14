# Maintain GoldenHoop

[简体中文](README.zh-CN.md)

Start with the [architecture](../design.md) and the [contribution guide](../../CONTRIBUTING.md).
For installation and SDK use, see the [user documentation](../README.md).
For changes to a guide, read [Write a GoldenHoop guide](writing.md) or [Chinese writing guide](writing.zh-CN.md).

| If you are changing … | Review |
| --- | --- |
| Create, command output, worker restart or uncertain cleanup | [Requests, execution and recovery](control-flow.md) |
| A driver capability, profile probe or transport to the sandbox agent | [Runtime internals](runtime-internals.md) |
| Runtime profiles or installed Firecracker | [Firecracker lifecycle](firecracker.md) and [runtime contracts](../runtime-capabilities.md) |
| Egress, credentials or policy recovery | [Network and credential enforcement](network.md) |
| Artifacts, volumes, snapshots or templates | [Storage and template ownership](storage.md) |
| Interactive workloads or durable dispatch | [Workload execution](workloads.md), the [agent](../agent.md) and [persistent control state](../store.md) |
| Tests, installation gates or release packages | [Verification](verification.md) and [release procedure](release.md) |

[Project status](../progress.md) records what has passed. The [roadmap](../roadmap.md)
defines the M0–M6 scope. For an old implementation note or run link, use the
[previous documentation tree](https://github.com/mark0-cn/GoldenHoop/tree/dd52799debc599c98d040f22080080a898cf4158/docs).
