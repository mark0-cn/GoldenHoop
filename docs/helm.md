# Install the Kubernetes control plane with Helm

[简体中文](helm.zh-CN.md)

Use the [Kubernetes installation guide](kubernetes-installation.md) to prepare
the dedicated workload namespace, approved runtime, node routes, operator,
PostgreSQL metadata and allocation journal, and S3 store. Use a separate
control namespace. Stop the existing API and worker for this installation
before moving them to Kubernetes. The chart runs these two roles together
because their private RPC uses loopback.

Build the control image from the verified Kubernetes archive using
[the control Dockerfile](../packaging/helm/Dockerfile) and the directory
containing `bin/` as the Docker build context. Push to your registry and
record the image digest. The chart also needs HAProxy 3.x by digest.

Create the following Secrets in the control namespace through your existing
secret management process. The chart references their names only.

| Default Secret | Keys |
| --- | --- |
| `goldenhoop-api` | `api-token`, `metadata-url` and any required database CA files |
| `goldenhoop-worker` | Same `metadata-url`, `worker.json`, scope, reader and writer kubeconfigs, journal URL, node routes, certificates and keys |
| `goldenhoop-s3` | `endpoint`, `bucket`, `region`, `access-key` and `secret-key` |
| `goldenhoop-gateway` | `server.pem` with certificate chain and private key, plus `ca.crt` for verifying peers |

Reference configuration files under `/private/` using the secret key as
the basename. Use TLS certificates covering the service and the peer DNS
name, for example `lab-gh.control.svc.cluster.local` and
`lab-gh-peer.control.svc.cluster.local`. For a different DNS suffix set
`clusterDomain`. Change the configuration Secret name to roll out a rotation.

```bash
helm upgrade --install lab packaging/helm/goldenhoop --namespace control \
  --set-string image="$CONTROL_IMAGE" --set-string proxyImage="$PROXY_IMAGE" \
  --atomic --wait --timeout 15m
kubectl -n control get pods,services,pdb
```

The default two replicas share the original PostgreSQL worker lock. Before waiting
for ownership, each standby checks its own private worker configuration, installation ID,
journal connection, artifact namespace and S3 listing. Only the owner starts
workload probes. Each API checks its pod-local registration against the
fresh database heartbeat. HAProxy probes `/console/` on the private peer
service and routes to the current owner with TLS verification and zero
automatic retries. During failover, retrieve the operation using its original
idempotency key. For single-pod operation use `replicas=1`. With
`observeNodes=false` the chart omits cluster-wide Node listing permission.

The deployment checks each API on the local peer port, the worker's verified
standby or active marker, and the gateway's service route independently.
During voluntary disruption the default PodDisruptionBudget allows one
unavailable Pod for two or more replicas. A single replica has no disruption
budget. The deployment's rolling update allows one surge Pod and zero
unavailable Pods. Reserve space for that additional Pod.

Use the same `--atomic --wait` flags when changing the version or Secret
names. Helm 3 rolls back failed upgrades and removes failed first installs.
Verify the deployed revision with `helm history lab -n control`, the worker's
profile and the existing installation ID before admitting new workloads.
Keep a recovery point for external PostgreSQL, journal, S3 and persistent
volumes. Helm rollback only covers Kubernetes release resources.

To export traces set `traceEndpoint` to the collector's HTTPS endpoint,
including `/v1/traces`. See [metrics and tracing](diagnostics.md#monitor-operations).

Connect to the HTTPS service and follow the [workload check](kubernetes-installation.md#verify-the-installation).
For a failover drill in a disposable cluster, retire the active pod, wait
for the replacement worker's profile and check the original installation ID,
stored artifact, a fresh workload and observed cleanup.

Run `python3 tests/helm_contract.py` with Helm 3 and PyYAML for offline lint
and rendering checks. The online installer cluster job also installs the
packaged chart on its disposable K3s host. It injects an invalid worker
configuration, checks automatic rollback, retires the primary Pod, and
interrupts the node's authenticated route during a running command. The
receipt binds the chart digest, the old and new control Pods, the original
workload Pod, the original execution and confirmed CRI collection. This
drill covers a temporary loss of the node route with the underlying Pod intact.
