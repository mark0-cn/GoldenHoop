# Guest command task ownership

The first actual gate failed during the musl guest build, before task execution.
The [diagnosis and matching corrected checks](evidence/m4-agent-tasks-musl-diagnosis.json)
bind the libc ABI difference and exact conversion,405 Windows Rust/43 SDK,
23 GNU and23 musl agent/init tests, and four static guest release builds.
Normal musl CI now also compiles/lints the agent and runs its library tests.
A corrected-source actual gate is still required; build success is not runtime
task isolation acceptance.

This candidate supplies the process ownership prerequisite for template startup.
[Windows full checks](evidence/m4-agent-tasks-windows-kernfs-frozen.json) pass405 Rust/43
SDK tests; [GNU component checks](evidence/m4-agent-tasks-linux-kernfs-components.json)
pass23 agent/init tests plus workspace format and strict all-target Clippy on467
exact inputs. Two new Linux tests reject ordinary directories/redirects and
ambiguous kernel event observations. These software checks do not establish
actual task isolation, startup scheduling or complete M4-M6 acceptance.

Guest-init explicitly passes `--task-cgroups` to the trusted root agent. The
agent requires the actual protected cgroup2 directory at
`/sys/fs/cgroup/goldenhoop/workloads`, a domain hierarchy with no subtree
controllers, and a successful empty-group interface/collection probe. Commands
keep UID/GID1000 and ordinary0600 file ownership. Container profiles retain
their explicit single-command UID collection mode; the guest mode admits up
to four commands with separately owned groups. Commands in one sandbox still
share its workspace and workload identity.

Each admitted execution creates a fresh `task-<execution-uuid-hex>` group. An
existing group cannot be adopted. Before running user code, the child writes
to the original opened membership descriptor, then drops supplementary groups,
GID and UID. Directory and control descriptors use CLOEXEC. Workloads receive
neither cgroup migration/kill authority nor agent/control credentials.

Collection verifies the original parent and task device/inode, freezes the
group, samples member PID/start identities, writes `cgroup.kill`, waits the
direct child and sampled identities, verifies `populated=0` and empty membership,
then removes only the original directory and positively checks name absence
and the original kernel interface's absence through its retained descriptor.
[Pinned Linux6.18.62 kernfs source](evidence/m4-agent-tasks-kernfs-upstream-review.json)
shows why ordinary-filesystem `nlink=0` cannot establish this condition. Guest
PID1 reaps adopted descendants. Any unconfirmed creation
or collection remains Unknown and requires whole-sandbox collection. This mode
never applies a UID-wide command cleanup fallback. Best-effort Drop cannot
produce a positive cleanup acknowledgement.

The groups remain below the existing guest workload freezer. Rootfs/memory
snapshot and continuation acceptance must still validate the changed guest at
the combined stage. [Upstream review](evidence/m4-agent-tasks-upstream-review.json)
records the runc explicit subgroup interface, kernel kill/events semantics and
OpenSandbox ownership/signal/reaper coordination; their implementations are not
substitutes for observations of this guest.

The [static gate preflight](evidence/m4-agent-tasks-native-kernfs-preflight.json) checks
generated guest script syntax, strict mode mixing refusal and467 frozen runtime
inputs. It runs no generated workload and supplies no native identities. The
dedicated `firecracker-agent-tasks.yml` gate requires18 actual groups: six guest,
eight basic public lifecycle and four task ownership groups. These require two
live same-UID tasks, denied migration/control access and no leaked membership
descriptor, ordinary-command completion while another task remains live,
scoped setsid descendant cancellation/timeout, pause and same-generation hard
worker/manager recovery without replay, and positive original process/group
collection. Actual KVM acceptance remains unverified.

Template startup scheduling, public startup readiness/failure policy, durable
startup execution binding, volumes and complete M4-M6 remain required.
