# Kubernetes managed volume provider

The Rust provider provisions and collects filesystem PVCs in a dedicated
namespace. It uses a separate storage identity and PostgreSQL journal.
Workload mounting, node unmount confirmation, and public volume admission
for Kubernetes are still open.

Configure the exact namespace and StorageClass identities. The class must
use a CSI provisioner, `Immediate` binding, the `Delete` reclaim policy,
and no volume expansion. Use a provisioner that returns the requested
capacity and installs the [CSI reclaim finalizer](https://kubernetes.io/docs/concepts/storage/persistent-volumes/#persistentvolume-deletion-protection-finalizer).
The claim requests filesystem `ReadWriteOnce`. GoldenHoop verifies the
original namespace, class, provisioner, claim and volume identities in
addition to the reported capacity and mode.

```json
{
  "installationId": "<installation UUID>",
  "namespace": "gh-managed-volumes",
  "namespaceUid": "<original namespace UID>",
  "storageClass": "approved-csi-immediate",
  "storageClassUid": "<original StorageClass UID>",
  "provisioner": "<CSI driver name>"
}
```

Install the output of `goldenhoop-kube-operator volume-admission --scope
volumes.json` before the service account and permissions from
`volume-writer-rbac --scope volumes.json`. The writer reads its namespace,
its StorageClass and bound PVs, and manages its original claims. It has
no grants for workload Pods, Secrets, or PV mutation. Admission reserves
`ghv-` claim names, protects the original receipt hold, and refuses Pod
mounts of those claims until the attachment lifecycle is enabled.

Install `KUBERNETES_VOLUME_JOURNAL_SCHEMA` (the SQL under
`crates/kubernetes/src/volume/journal-v1.sql`) before starting the
provider. The trusted PostgreSQL account needs SELECT, INSERT and UPDATE
on `goldenhoop_kube_volumes_v1`. Use a writable server with fsync enabled
and verified TLS for remote connections. Authorizing a request, closing
its create gate and publishing its receipts use synchronous commits.

Prepare the original volume and creation IDs with `DurableKubeVolumes`,
then reconcile the persisted record. A committed dispatch grants one
Kubernetes create call. After an uncertain result the provider reads the
original claim name and compares its contents. An absent claim after the
granted call remains unresolved, including after a collection request.
Before dispatch a stop withdraws the original intent without creating a
PVC, and a later preparation with that volume ID cannot reopen it.

After the claim binds, the journal stores both the PVC and PV UIDs.
Collection first records the stop, then deletes the original PVC with
its UID and current resource version. The writer removes its receipt
hold only after Kubernetes clears its own protection. The record stays
pending until both the original claim and the protected PV are gone.
An unresolved bind stays pending so a provisioner's late backing cannot
be mistaken for a complete cleanup. Drain owned volumes through this path
before removing the storage controller or the dedicated namespace.

[OpenSandbox](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/examples/kubernetes-pvc-volume-mount.md)
also distinguishes retained PVCs from the sandbox that consumes them.
GoldenHoop keeps creation, reuse decisions, and explicit collection under
its own original volume ID. Mount authorization will use the Pod's
original allocation and the existing public volume lease.

The [real kind fixture](evidence/m5-kubernetes-csi-volume-kind.json)
uses the upstream [CSI hostpath sample](https://github.com/kubernetes-csi/csi-driver-host-path/tree/v1.16.1/deploy/kubernetes-1.30)
as a single-node test driver. Run with the driver registered, the
[external-provisioner v5.2.0](https://github.com/kubernetes-csi/external-provisioner/tree/v5.2.0)
and reclaim protection enabled, and its state directory mounted at
`/var/lib/csi-hostpath-data` on the node. Use a dedicated
`gh-m5-res-vol-*` kind cluster, set `GH_VOLUME_FIXTURE_KUBECONFIG`,
`GH_VOLUME_FIXTURE_CONTEXT`, and `GH_VOLUME_FIXTURE_POSTGRES` to its
single-context kubeconfig and disposable loopback database, then run:

```sh
cargo test --locked -p goldenhoop-kubernetes --features postgres \
  real_kind_csi_recovers_original_volume_and_waits_for_backing_reclaim \
  -- --ignored --nocapture
```

Delete the fixture cluster, its PostgreSQL service and access files after
either result.
