# Keep a file after its sandbox is gone

[简体中文](artifacts.zh-CN.md) · [Client setup](clients.md)

Your task writes `/workspace/result.txt`. The sandbox expires in five minutes, but you need the file tomorrow. Capture the file while the sandbox is running. Once the artifact is `available`, you can delete the sandbox and download the file by its **artifact ID**. The workspace path disappears with the sandbox.

An artifact holds one file of up to **16 MiB**. To mount writable storage in a later sandbox, use a [managed volume](managed-volumes.md). To continue a running command, see [memory snapshot restoration](public-snapshot-restoration.md).

<a name="public-contract-and-clients"></a>

## Save a result and verify it after deletion

Use Bash, jq and the Linux release CLI installed on the machine **where you want the download**. A CLI invoked via `docker compose exec` writes the file inside the service container. [Connect the CLI](clients.md#cli) to a service. The example uses an available `local-gvisor` profile and a cached Debian image; substitute the profile and image your operator provides.

Create a sandbox just for this example and write one result. Requiring `artifacts` makes creation fail early if the worker has no working artifact store.

```bash
set -o pipefail
sandbox_id=$(goldenhoop create --profile local-gvisor --image debian:bookworm-slim \
  --require artifacts --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/sh -c 'printf "score=42\n" > /workspace/result.txt'
```

Capture the workspace-relative path. The CLI prints recovery information to stderr before waiting; its JSON output contains the verified artifact. Save the ID before releasing the source.

```bash
artifact_id=$(goldenhoop artifact-capture "$sandbox_id" result.txt --name result.txt \
  --idempotency-key save-score | jq -er 'select(.state == "available") | .id')
```

Continue only after capture succeeds. Delete the sandbox you just created and check that the worker collected it:

```bash
goldenhoop delete "$sandbox_id" >/dev/null &&
  goldenhoop get "$sandbox_id" | jq -e '.state == "terminated" and .cleanup == "complete"'
```

After the check prints `true`, download the result into a new directory:

```bash
download_dir=$(mktemp -d)
goldenhoop artifact-download "$artifact_id" "$download_dir/result.txt" &&
  cat "$download_dir/result.txt"
```

The file should contain one line: `score=42`. The CLI verifies the length and SHA-256 before writing and refuses to overwrite an existing file. When you no longer need the stored copy, delete the artifact separately:

```bash
goldenhoop artifact-delete "$artifact_id" --idempotency-key remove-score |
  jq -e '.state == "deleted" and .cleanup == "complete"'
```

The downloaded file is yours. You can now remove it and the empty local directory.

<a name="durable-recovery-and-cleanup"></a>

## If capture or deletion is interrupted

- **No reply to capture.** Send the same path, display name and key for the same sandbox. An exact replay returns the original artifact even after the source expires. If you have the ID, use `goldenhoop artifact-get "$artifact_id"`. If you only have the source ID, use `goldenhoop artifact-list --sandbox "$sandbox_id"`.
- **Capture is still pending when the worker restarts.** Leave the file in place. The worker first checks whether storage already holds the original bytes. If the object is absent it still needs a running, unexpired source; a changed file cannot replace the original. A paused sandbox may need resuming. See [how the worker recovers a capture](development/storage.md).
- **You can read metadata but cannot download.** Metadata comes from the control database. Content needs a live worker with access to the same storage. Check those before rerunning your workload.
- **Deletion failed or cleanup is unknown.** Read the artifact's `state`, `cleanup` and `error`. Once deletion is requested new downloads are refused. Cleanup is complete only after the worker confirms the object is absent; late writes are collected during reconciliation. Retained artifacts and those awaiting collection count toward the installation limit of **256**.

## Use the HTTP API or SDK

| Request | What to do with its response |
| --- | --- |
| `POST /v1/sandboxes/{id}/artifacts` with `{"path":"result.txt","name":"result.txt"}` | Save the artifact and operation IDs from the `202` response. Wait for `available` before releasing the source. |
| `GET /v1/artifacts/{id}` | Inspect state, byte count, SHA-256 and cleanup. |
| `GET /v1/artifacts/{id}/content` | Read the verified bytes as `application/octet-stream`. |
| `GET /v1/artifacts?sandbox_id=UUID&limit=100` | Read a page of metadata. Pass `next_cursor` as `after` for the next page. |
| `DELETE /v1/artifacts/{id}` | Follow the returned operation and confirm the artifact reports `deleted` and `complete`. |

Send an `Idempotency-Key` on both mutations. The display name defaults to `artifact.bin` and cannot be a path. In the Rust and Python SDKs, `capture_artifact` waits for availability and `artifact_bytes` verifies the download. Closing the sandbox lease or cancelling a local wait does not delete the artifact.

<a name="configuration"></a>

## Configure storage on the worker

For a single host using SQLite, the default is a private `artifacts` directory beside the database. To choose a different directory **before first use**, set `--artifact-root` or `GOLDENHOOP_ARTIFACT_ROOT`. On Unix the root must have no group or other permissions and must not itself be a symlink. Keep its parents under administrator control and never mount the directory in a workload.

For S3-compatible storage, create a dedicated bucket and configure `--artifact-backend s3`, `--artifact-endpoint`, `--artifact-bucket` and `--artifact-region` on the worker. Use HTTPS except on loopback. Supply `GOLDENHOOP_ARTIFACT_ACCESS_KEY` and `GOLDENHOOP_ARTIFACT_SECRET_KEY` in the worker environment, plus `GOLDENHOOP_ARTIFACT_SESSION_TOKEN` for temporary credentials. The worker does not pick up ambient AWS credentials or switch to local storage on error. PostgreSQL deployments require S3; see the [Kubernetes install guide](kubernetes-installation.md).

You can rotate credentials for the same backend. Pointing an existing database at a different root, endpoint, region or bucket is refused: its artifact IDs still refer to the original storage namespace.

<a name="actual-validation"></a>

The worker checks write, read, list and delete before advertising support. The [storage contract](../tests/artifact_contract.py) exercises a pinned RustFS fixture; check other S3 providers in your deployment. To change recovery or cleanup behavior, start with the [storage architecture](development/storage.md) and [public API tests](../tests/api_contract.py).
