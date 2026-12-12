# Install the Kubernetes control plane with Helm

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
  --wait --timeout 15m
kubectl -n control get pods,services
```

The default two replicas share the original PostgreSQL worker lock. Standbys
wait for ownership. Each API checks its pod-local registration against the
fresh database heartbeat. HAProxy probes `/console/` on the private peer
service and routes to the current owner with TLS verification and zero
automatic retries. During failover, retrieve the operation using its original
idempotency key. For single-pod operation use `replicas=1`. With
`observeNodes=false` the chart omits cluster-wide Node listing permission.

Connect to the HTTPS service and follow the [workload check](kubernetes-installation.md#verify-the-installation).
For a failover drill in a disposable cluster, retire the active pod, wait
for the replacement worker's profile and check the original installation ID,
stored artifact, a fresh workload and observed cleanup.
