# Kubernetes installation foundation

Use a fresh, dedicated workload namespace for each installation. A
trusted administrator supplies the namespace, profile, runtime or node
pool, and approved images. The bundle supplies the Linux x86-64 control
and guest programs, the guest image recipe and default init config,
SQL schemas and this guide. It also includes the image tool and unit for
the [standalone native Firecracker installation](firecracker-installation.md).
It contains no kubeconfigs, database credentials, workload images or
runtime downloads.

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
Use a dedicated namespace with no other workload writers. Set its
`pod-security.kubernetes.io/enforce` label to `baseline` for a scoped
supervisor (`agentImage` or `kataDetached.agent`), and to `restricted`
for ordinary Pod reservations and Firecracker. The supervisor starts
with a fixed set of guest capabilities and launches user commands
under a separate UID. The installed Pod admission accepts Pod creation
only from that installation's operator and checks the approved image,
guard and supervisor shape. Keep other workloads out of this namespace.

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
   To assemble the trusted gVisor agent image or Firecracker guest
   root filesystem with Docker BuildKit, select `packaged-agent` or
   `packaged-microvm-rootfs` and use the verified archive as the input:

   ```sh
   docker build --target "$target" --build-context "goldenhoop_bundle=$install" \
     --file "$install/config/agent.dockerfile" --tag "$trusted_image" "$install"
   ```

   Approve and pin the resulting image or guest disk with the runtime
   guide. For Kata, use the supplied static agent and guard in trusted
   digest-pinned images selected by the scope.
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
builds one archive. The administrative fixture unpacks it in a fresh
Kind cluster, reapplies both profiles, and checks stable UIDs,
scoped authorization, and refusal of unexpected writers, ungated
previews, incompatible Pod Security levels and resource identity drift.
Independent jobs install the same archive on fresh clusters with
PostgreSQL and RustFS. gVisor checks the original workload and artifact
after worker takeover and uses a separate CSI case for data and backing
collection. Kata checks the packaged Operator, guard and agent with
detached QEMU. Firecracker checks the generated scoped roles, packaged
node manager and journal, and guest programs and config from the booted
VM. These jobs keep separate receipts under the
[M6 release gate](m6-release-gate.md).

This ordering follows the separation between cluster prerequisites,
controller and lifecycle service in the
[OpenSandbox deployment guide](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/deployment/index.md).
