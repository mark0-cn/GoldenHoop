<a name="kubernetes-installation-foundation"></a>

# Install GoldenHoop on Kubernetes

Run gVisor or Kata sandboxes as Kubernetes Pods, or run native
Firecracker microVMs on a registered KVM node pool. Use a dedicated
workload namespace and choose one profile per installation.

## Prerequisites

| Sandbox profile | What to prepare | Installer `--profile` value |
| --- | --- | --- |
| `kubernetes-gvisor` | Approved gVisor RuntimeClass and trusted agent and guard images. See [Pod reservation](kubernetes-reservation.md#public-gvisor-profile). | `pod` |
| `kubernetes-kata` | Approved Kata RuntimeClass, KVM/QEMU nodes, and the detached CNI and guard setup. See [Kata profile configuration](kubernetes-reservation.md#public-kata-profile). | `pod` |
| `kubernetes-firecracker` | Registered KVM node pool, trusted node manager, pinned guest assets, and an inert reservation image. See [Firecracker placement](kubernetes-firecracker.md). | `firecracker` |

- A certificate-verified `kubectl` context, a CNI that enforces ingress
  and egress NetworkPolicy, and Pod Security admission. The package
  installation was tested on Kubernetes 1.36 with Linux x86-64 execution
  nodes. Firecracker also needs Node authorization and NodeRestriction.
- A fresh workload namespace with no other workload writers. Set
  `pod-security.kubernetes.io/enforce` to `baseline` for a scoped
  supervisor (`agentImage` or `kataDetached.agent`), and to `restricted`
  for ordinary Pod reservations and Firecracker.
- PostgreSQL for the placement journals, approved images and credentials
  for the trusted services. The tested package setup uses PostgreSQL for
  API metadata and an S3-compatible store for artifacts.

## Install and configure

<a name="verify-the-release-bundle"></a>

### Verify the installation bundle

Use the Linux x86-64 bundle for the exact revision you want to deploy.
Use the bundle from the matching GitHub Release, or the candidate artifact
from a passing PR check on the packaged installation:

```sh
gh run download <passing-run-id> -n goldenhoop-kubernetes-linux-amd64-candidate
```

The [package recipe](../.github/actions/ci-installation/action.yml) lists
the Linux build commands for local development.
The download includes `goldenhoop-kubernetes-linux-amd64.tar.gz` and its SHA-256 file.
The bundle supplies the Linux x86-64 control and guest programs, guest
image recipe, init configuration and SQL schemas. It also ships the
image tool and unit for the [standalone native Firecracker installation](firecracker-installation.md).
You supply the kubeconfigs, database and storage credentials, workload
images and runtime binaries.

Run from the download directory with `install` set to the path of an
empty directory you created for this bundle:

```sh
sha256sum --check goldenhoop-kubernetes-linux-amd64.tar.gz.sha256
tar --no-same-owner -xzf goldenhoop-kubernetes-linux-amd64.tar.gz -C "$install"
(cd "$install" && sha256sum --strict --check SHA256SUMS && cat SOURCE_REVISION)
```

Compare `SOURCE_REVISION` with the commit in the release manifest, or
with the tested workflow commit if you are using a candidate bundle.

### Prepare the runtime and apply its scope

Use `config` for the administrator's kubeconfig path, `context` for the
target Kubernetes context, `scope` for the runtime's scope file, and
`manifest` for the rendered declarations.

#### RuntimeClass for gVisor and Kata

Configure and verify the RuntimeClass on the target nodes. Register the CRD
before applying any scoped grants:

```sh
"$install/bin/goldenhoop-kube-operator" crd |
  kubectl --kubeconfig "$config" --context "$context" apply --server-side -f -
kubectl --kubeconfig "$config" --context "$context" wait --for=condition=Established \
  crd/podallocations.goldenhoop.io --timeout=60s
```

Follow [Pod reservation](kubernetes-reservation.md) for the scope's pinned
class UIDs, exact runtime handlers and trusted guard image. For managed
volumes, also pin the storage class and CSI driver UIDs and use the
`Delete` reclaim policy. See [managed volumes](kubernetes-managed-volumes.md)
for the storage journals and node prerequisites.

#### Firecracker KVM node pool

Configure the trusted node manager and label the registered
KVM pool from an administrator identity. Use the original namespace and
Node UIDs, isolated journal, and inert reservation image from
[Firecracker placement](kubernetes-firecracker.md). This path does not use
PodAllocation or a RuntimeClass.

#### Prepare trusted assets

For Kata, use the supplied static agent and
guard in trusted, digest-pinned images selected by the scope. For gVisor
or Firecracker, set `target` to `packaged-agent` for the gVisor image or
`packaged-microvm-rootfs` for the Firecracker guest filesystem. Set
`trusted_image` to the image tag and build using the verified bundle:

```sh
docker build --target "$target" --build-context "goldenhoop_bundle=$install" \
  --file "$install/config/agent.dockerfile" --tag "$trusted_image" "$install"
```

Approve and pin the resulting image or guest disk with the runtime guide.

**Apply the scope.** Set `profile` to `pod` for gVisor or Kata, or to
`firecracker` for the KVM node pool. Render and apply the corresponding
scope file:

```sh
"$install/bin/goldenhoop-kube-operator" installation-manifests \
  --profile "$profile" --scope "$scope" --kubeconfig "$config" --context "$context" > "$manifest"
kubectl --kubeconfig "$config" --context "$context" apply --server-side -f "$manifest"
```

Stop if either command fails. Discard stale output and render it again
before an install or reapply. Keep the cluster configuration unchanged
between the read-only preflight and the administrative apply. The renderer
refuses objects with different UIDs and any existing NetworkPolicy besides
the exact default deny.

### Configure and start the services

Keep the control services and node processes outside the workload
namespace. For host processes that need a Kubernetes identity, use a
scoped kubeconfig with the cluster CA and a short-lived TokenRequest
for the generated service account. Arrange renewal before expiry. Keep
kubeconfigs, PostgreSQL and S3 credentials, and node mTLS keys readable
only by their trusted services.

Before starting services, install the supplied journals in their intended
PostgreSQL databases: `allocation-journal-v1.sql` for gVisor or Kata
placement, `node-vm-journal-v1.sql` for Firecracker placement, and both
`volume-journal-v1.sql` and `volume-leases-v1.sql` for managed volumes.
Use the service roles and connection settings in the runtime guides.
Configure the public service's
[PostgreSQL metadata and S3 artifact backend](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/control.md#postgresql-metadata)
separately from the placement journals.

Start the packaged operator and node routing services for a
[Pod scope](kubernetes-reservation.md), or the registered node service for
a [Firecracker scope](kubernetes-firecracker.md). Run the API and worker
with the same metadata configuration. Set the worker runtime to `kubernetes`
and use the worker configuration for
[gVisor](kubernetes-reservation.md#public-gvisor-profile),
[Kata](kubernetes-reservation.md#public-kata-profile) or
[Firecracker](kubernetes-firecracker.md#public-worker).

## Verify the installation

Point the [CLI](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/clients.md#cli)
at the API endpoint with a token authorized to manage test sandboxes.

1. Authenticated `GET /healthz` responds with the installation UUID that
   matches the scope and reports `worker_ready: true`.
2. `goldenhoop profiles` lists your chosen `kubernetes-gvisor`,
   `kubernetes-kata`, or `kubernetes-firecracker` profile with
   `availability: available`. Pod or service readiness alone does not
   confirm sandbox runtime availability.
3. Create a test sandbox with that profile and its approved image or
   pinned root disk digest. Use the limits specified by the runtime guide,
   including the configured PID limit where required. Run a simple command
   in the guest and check its exit status and output. Delete the sandbox
   even if the command fails, then check `goldenhoop get` for
   `state: terminated` and `cleanup: complete`.

## Troubleshoot

- **Scope preflight fails:** Check the context, namespace UID, Pod
  Security label, and existing NetworkPolicies. Correct the cause and
  render a new manifest before applying it.
- **Profile unavailable:** Read `reason` if the profile is listed. For
  gVisor or Kata, check the registered RuntimeClass and scoped images;
  for Firecracker, check the original node identity, KVM, and trusted
  node manager. Check the worker logs and journal connectivity for either
  path.
- **Cleanup is incomplete:** Keep the original worker and placement
  journal available. Debug the original Pod allocation or VM reservation
  before changing the runtime or deleting the namespace.

## Back up and recover an installation

1. Stop accepting new writes and allow in-flight operations to settle.
   Record the original installation ID and any outstanding operation and
   resource IDs. Stop the API and its worker before taking the backup cut.
   Keep the placement journal and actual workloads available for reconciliation.
2. Take a PostgreSQL custom-format dump with `pg_dump --format=custom`
   and snapshot or export the S3 objects referenced by it, preserving their
   keys and verifying checksums. Retain the matching placement and runtime
   state, including Kubernetes scope and storage identity and any Firecracker
   node journal and backing disks. Keep the service configuration, vault key
   where used, and backup access credentials in the platform secret store.
3. Restore into an empty PostgreSQL database with `pg_restore --exit-on-error`
   and restore the S3 objects under their original endpoint and bucket. When
   replacing S3 servers, keep the service address stable. The worker rejects
   a changed artifact namespace. Start one worker with the restored configuration
   and original scope, then restore API traffic after checking the installation
   ID and runtime profiles. Look up outstanding operations and retained
   artifacts by their original IDs. Retry an ambiguous request with its
   original idempotency key; do not create a second installation or manually
   discard a placement journal to clear an unknown cleanup result.

The [storage recovery check](development/verification.md#what-acceptance-covers)
quiesces an API and worker, replaces PostgreSQL and S3, and verifies the
original sandbox, operation and execution IDs, a non-duplicated command,
retained bytes and cleanup. It uses an actual Docker sandbox. Rehearse your
Kubernetes placement journals, PVCs and Firecracker disks in your own
recovery environment before promising their recovery.

## Tested configurations

The `installed-foundation` case in [release acceptance](development/verification.md#what-acceptance-covers)
checks scoped installation in a fresh Kind cluster. Runtime checks then
run the packaged gVisor, Kata and Firecracker paths separately with
PostgreSQL and RustFS. See the
[release gate](development/release.md#what-release-acceptance-verifies)
for the configuration and evidence for each path.

This ordering follows the separation between cluster prerequisites,
controller and lifecycle service in the
[OpenSandbox deployment guide](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/deployment/index.md).
