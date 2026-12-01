# Kubernetes installation foundation

Use a fresh, dedicated workload namespace for each installation. A
trusted administrator supplies the namespace, profile, runtime or node
pool, and approved images. The bundle supplies the Linux x86-64 programs,
SQL schemas and this guide. It contains no kubeconfigs, database
credentials, workload images or runtime downloads.

Verify the archive against the digest published with the candidate
before unpacking it into an empty directory. Then verify the contents:

```sh
sha256sum --check goldenhoop-kubernetes-linux-amd64.tar.gz.sha256
tar --no-same-owner -xzf goldenhoop-kubernetes-linux-amd64.tar.gz -C "$install"
(cd "$install" && sha256sum --strict --check SHA256SUMS && cat SOURCE_REVISION)
```

Compare `SOURCE_REVISION` with the tested commit from the same workflow
run. Start with the intended Kubernetes 1.36 context and a CNI that
enforces ingress and egress NetworkPolicy. Enable Pod Security admission
and, for the Firecracker pool, Node authorization and NodeRestriction.
Use the `restricted` enforcement label on the dedicated namespace and
keep unrelated objects and workloads out of it. The cluster operators
remain responsible for preserving this boundary.

1. For gVisor or Kata, configure and verify the RuntimeClass on the
   target nodes. Register the CRD before applying any scoped grants:

   ```sh
   "$install/bin/goldenhoop-kube-operator" crd |
     kubectl --kubeconfig "$config" --context "$context" apply --server-side -f -
   kubectl --kubeconfig "$config" --context "$context" wait --for=condition=Established \
     crd/podallocations.goldenhoop.io --timeout=60s
   ```

   Follow [Pod reservation](kubernetes-reservation.md) for the scope's
   pinned class UIDs, exact runtime handlers and trusted guard image.
   For managed volumes, also pin the storage class and CSI driver UIDs
   and use the `Delete` reclaim policy. See
   [managed volumes](kubernetes-managed-volumes.md) for the storage
   journals and node prerequisites.
2. For Firecracker, configure the trusted node manager and label the
   registered pool from an administrator identity. Use the original
   namespace and Node UIDs, isolated journal and inert reservation
   image from [Firecracker placement](kubernetes-firecracker.md). This
   profile does not use PodAllocation or a RuntimeClass.
3. Generate the scoped Kubernetes declarations from the administrator's
   certificate-verified kubeconfig. Set `profile` to `pod` or
   `firecracker` and use the matching scope file.

   ```sh
   "$install/bin/goldenhoop-kube-operator" installation-manifests \
     --profile "$profile" --scope "$scope" --kubeconfig "$config" --context "$context" > "$manifest"
   kubectl --kubeconfig "$config" --context "$context" apply --server-side -f "$manifest"
   ```

   Stop if either command fails. Discard stale output and render it
   again before an install or reapply. Keep cluster mutations quiescent
   between rendering and applying; this is a read-only preflight
   followed by a separate administrative apply. The renderer refuses
   objects with different UIDs and any existing NetworkPolicy besides
   the exact default deny. Use a different dedicated namespace for each
   profile.
4. Keep the control services and node processes outside the workload
   namespace. When a host process needs a Kubernetes identity, use a
   scoped kubeconfig with the cluster CA and a short-lived TokenRequest
   for the corresponding generated service account. Arrange renewal
   before expiry. Keep kubeconfigs, PostgreSQL and S3 credentials, and
   node mTLS keys readable only by their trusted services. Workload
   Pods need none of those credentials.
5. A database administrator installs the supplied journals in their
   intended PostgreSQL databases before starting services. Use
   `allocation-journal-v1.sql` for PodAllocation placement,
   `node-vm-journal-v1.sql` for Firecracker placement, and both
   `volume-journal-v1.sql` and `volume-leases-v1.sql` for managed
   volume placement and collection. The schema files distinguish these
   authorities; follow the runtime guides for the service roles
   and connection settings. Configure the public control service's
   PostgreSQL metadata and S3 artifact store separately.

The Pod profile applies the default deny and fail-closed admission
declarations before granting access to the operator, control worker and
optional volume writer. The node reader can observe the original
objects it needs and has no write access. The Firecracker profile
creates a separate reservation writer and node observer. The observer
can read only the registered Nodes and scoped reservations; neither
identity binds Pods, reads Secrets or lists the cluster's Nodes.

The [package workflow](../.github/workflows/kubernetes-installation.yml)
uses the unpacked operator in a disposable real Kind cluster. It applies
both profiles twice, checks that their object UIDs remain stable, checks
permissions using the actual scoped accounts, and verifies that the Pod
gate rejects an ungated preview. It also tests refusal of drift in
namespace, class, CSI and node identities and an unexpected NetworkPolicy.
Use the runtime receipts linked in the [M6 gate](m6-release-gate.md)
for actual workload, storage and deployment acceptance.
