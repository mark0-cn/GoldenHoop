# Kubernetes placement for Firecracker

Kubernetes chooses the node. The Firecracker manager on that node owns
the guest, its resources and its absolute expiry. This follows the split
between scheduling and node-local VM management in
[KubeVirt's architecture](https://kubevirt.io/user-guide/architecture/architecture/)
and the separation between orchestration and the VM handle in
[firecracker-containerd](https://github.com/firecracker-microvm/firecracker-containerd/blob/main/docs/architecture.md).
GoldenHoop reuses its own jailed Firecracker manager and guest agent.

The private placement code builds a restricted reservation Pod with the
host CPU and memory charge, including runtime overhead. The Pod runs an
administrator-pinned inert image. It has no guest input, host mount,
service account token or privilege. Required node affinity selects only
registered Node names in the configured pool. Set the pool label as a
cluster administrator with the [Node authorizer and NodeRestriction
enabled](https://kubernetes.io/docs/concepts/scheduling-eviction/assign-pod-node/#node-isolation-restriction).

The placement reader requires the original namespace and Pod UIDs, the
requested host resources, a scheduled and ready reservation, and the
registered Node UID and boot ID. A pending Pod supplies no placement. The
configuration must protect Pod creation and binding through RBAC. The
receipt is an observation for the local worker to recheck before dispatch.

The [real scheduler fixture](evidence/m5-kubernetes-firecracker-placement-kind.json)
uses a new two-node kind cluster named `gh-m5-vm-<unique>` with a dedicated
kubeconfig and a digest-pinned image present on both nodes. Set
`GH_VM_FIXTURE_CONTEXT` to `kind-gh-m5-vm-<unique>`,
`GH_VM_FIXTURE_KUBECONFIG` to the kubeconfig path, and
`GH_VM_FIXTURE_HOLDER_IMAGE` to the preloaded digest reference, then run:

    cargo test -p goldenhoop-kubernetes --lib real_kind_places_only_on_the_registered_node -- --ignored --nocapture

The fixture temporarily changes scheduling on both nodes and creates a
namespace. Delete the owned cluster and kubeconfig after either result.

With the private `node-firecracker` feature, install
`crates/kubernetes/src/node_vm/native/journal-v1.sql` on the scoped,
writable PostgreSQL database. The journal commits the first original
placement and one stable submission identity before the node may start.
It also pins the node's native manager configuration and private data
directory identity. The worker checks the current reservation and its
local Linux boot ID and actual KVM before forwarding the fixed-image
request. The existing jailer manager applies its host quotas and owns the
guest's absolute lifetime.

The original node can recover a boot whose reply was lost using that same
submission. The approach preserves native ownership by UID, as
[KubeVirt's node reconciliation](https://github.com/kubevirt/kubevirt/blob/main/pkg/virt-handler/vm.go)
does when an identical object name appears with a different UID.
The private node service requires mutual TLS. The controller resolves the
destination from the original journal, then verifies the registered
node's DNS name and exact certificate. The node verifies the controller's
certificate pin and checks the original placement again. The service
accepts a fixed lifecycle and guest RPC protocol. Credentials stay on the
trusted node and controller.

Build the node listener with
`cargo build -p goldenhoop-kubernetes --features node-firecracker --bin goldenhoop-kube-firecracker-node`.
Run it on the registered Linux node with its fixed Firecracker config,
the original node name and UID, the matching scope, a read-only kubeconfig
and its TLS material. The key and PostgreSQL URL files must be private
and root-owned; the URL requires certificate and hostname verification
for a remote database.

Collection after a stop decision does not depend on finding a live Pod.
The manager confirms the original journal and physical absence, or
durably fences the original submission under the same launch mutex before
reporting that it never started. PostgreSQL stores that receipt before
the boot is closed. Neither pathway authorizes placement on another node.

The reservation Pod carries a GoldenHoop finalizer. The controller may
remove that finalizer only after the original native receipt is durable.
The API write uses the original Pod UID and current resource version.
Release is complete after a fresh API read establishes the original UID
is gone. A same-name replacement is left untouched.

The [private hardware workflow](https://github.com/mark0-cn/GoldenHoop/actions/workflows/kubernetes-firecracker-native.yml)
exercises the scheduler, PostgreSQL journal, local KVM, guest command and
files, original native process recovery and explicit/TTL collection.
The scoped controller still needs to record reservation creation before
the Kubernetes POST and connect this node lifecycle to the public
Gateway. Only a verified public lifecycle can publish the runtime
profile.
