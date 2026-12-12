# Kubernetes managed volume provider

[简体中文](kubernetes-managed-volumes.zh-CN.md)

The Rust provider provisions and collects filesystem PVCs in a dedicated
namespace. It uses a separate storage identity and PostgreSQL journal.
Guarded gVisor workloads can use these claims through the public
`/v1/volumes` and sandbox creation API when the Worker has verified the
provider and its original mounts.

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
`ghv-` claim names and protects the original receipt hold. With the default
volume scope, it refuses Pod mounts of those claims.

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
its own original volume ID.

For guarded reservations, add the original CSIDriver UID as
`mountDriverUid` and include that volume scope as `managedVolumes` in the
operator and node reader scope. The CSI driver must publish filesystem
mounts without a controller attachment or workload tokens. Install
`KUBERNETES_VOLUME_ATTACHMENT_SCHEMA` after both journals with their
writers stopped. The trusted database roles must allow the triggers to
lock the original volume row and write its lease in the allocation
transaction. The volume must be Ready and its original PVC and PV must
be verified. PostgreSQL grants one holder per volume, including for
read-only mounts, and refuses provider deletion while that holder is live.
Mounted submissions use `DurableReservations`; the direct reservation
submit method refuses them.

To enable the public volume capability, also add this optional block to
the Kubernetes Worker profile file:

```json
{
  "managedVolumes": {
    "writerKubeconfig": "/etc/goldenhoop/kubernetes/volume-writer.kubeconfig",
    "limits": { "count": 32, "capacity_bytes": 17179869184 }
  }
}
```

The volume writer uses a distinct Kubernetes identity and the same trusted
API server. Quota limits apply to public volume admissions, including
pending resources and resources awaiting collection. The Worker first
tests a private writable mount, then starts a different sandbox that reads
the same bytes and is refused writes. Both original Pods and the CSI
backing must be collected before `managed_volumes` is advertised. A failed
volume probe leaves that capability absent. Recover outstanding probes
and drain public volumes before removing their scope or credentials.

Create a volume with `POST /v1/volumes` using the Kubernetes profile and
the requested capacity. After it becomes `ready`, use its UUID as
`volumes[].volume_id` in the sandbox request, along with a `mount_name`
and optional `read_only`. The volume remains ready after the sandbox is
collected. `DELETE /v1/volumes/<id>` waits for original holders before
reclaiming the backing. This profile permits one holder even for a
read-only mount and does not advertise volume snapshots.

The operator reads the claim and its backing again, then mounts it only
in the guarded workload under `/workspace/volumes/<name>`. The node route
matches the original CSI publish in kubelet's mount namespace and checks
the original container's private bind and access mode in containerd's
runtime spec. It refuses nested host mounts under the CSI target. The
host CSI mount can be writable while the sandbox's bind is read-only.
Collection keeps the lease until the
original Pod has exited and disappeared, the authenticated node route
has checked the original CSI mounts and metadata are absent in kubelet's
mount namespace, and PostgreSQL has committed the allocation receipt and
acknowledgment. If the node is unavailable, collection stays pending.
[Kubernetes' CSI unpublish issue](https://github.com/kubernetes/kubernetes/issues/122342)
illustrates why a successful CSI response alone is insufficient.

The [real kind fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-csi-volume-kind.json)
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

To exercise attachment in the same type of disposable cluster, configure
the [guarded gVisor fixture](kubernetes-reservation.md) with the node route
and operator binaries, the pinned agent and guard images, and a kubelet
Pod PID limit of 256. Keep the loopback PostgreSQL connection in
`GH_VOLUME_FIXTURE_POSTGRES` and run the reservation fixture with
`GH_KIND_CSI_MOUNT=1`:

```sh
GH_KIND_CSI_MOUNT=1 cargo test --locked -p goldenhoop-kubernetes \
  --features postgres --lib real_api_preserves_original_reservation_and_collects_only_owned_uid \
  -- --ignored --nocapture
```

Delete the fixture cluster, its PostgreSQL service and access files after
either result.

For the [public HTTP contract](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-public-csi-kind.json),
also set the `GH_KIND_GATEWAY_BINARY` and installation identity used by
the guarded Gateway fixture. It checks capability publication after
probe cleanup, public API idempotency and quotas, restart recovery, both
mount modes, conflicting holders and final reclamation.
