# Sandbox batches

Check the [resource policy](agent-workspaces.md) and current capacity for the selected shape. Updated clients send batches larger than 16 to `POST /v1/workbench/sandbox-batches` on a shared deployment. Admission checks available resources and the selected template before allocating any of the requested members. The extended request envelope allows up to 256 members.

The original `POST /v1/sandbox-batches` accepts 1–16 independent sandboxes with one template and one `Idempotency-Key`.

```json
{
  "replicas": 3,
  "template": {
    "profile": "kubernetes-gvisor",
    "image": "<administrator-approved agent image digest>",
    "resources": {"cpu_millis": 250, "memory_bytes": 402653184, "pids": 256},
    "ttl_seconds": 180,
    "required_capabilities": ["commands", "files"]
  }
}
```

The control transaction reserves aggregate quota and persists the batch,
member order, per-member create operation IDs and one absolute expiration.
Nothing reaches a runtime before the transaction commits. Retrying the
same normalized request with the same key returns the original membership
and current observations, even while the Worker is unavailable. Different
content under that key is a conflict. A rejected quota or other admission
error commits no members.

`GET /v1/sandbox-batches/{id}` returns member observations and their
create and termination operations. Use `GET /v1/sandbox-batches?limit=20`
and its `next_cursor` for listing. Treat each member's result independently:
a committed batch can contain a member that fails to start. Commands and
files use the ordinary sandbox ID and API.

`DELETE /v1/sandbox-batches/{id}` with an `Idempotency-Key` commits one
permanent stop intent for all members. A replay returns the same member
termination operation IDs. Individual sandbox deletion remains available
and does not terminate siblings. Use each termination operation and the
member's cleanup state to verify collection; an accepted stop request by
itself is not cleanup.

Batch endpoints require an installation-wide key with the ordinary Read
or Write permission. A key limited to member sandbox IDs cannot read or
stop their batch. Network changes in a batch template also require the
existing Network permission and runtime capability.

Use `goldenhoop batch create --request batch.json`, `batch get`,
`batch list` and `batch terminate`. The CLI prints the accepted member
operations without waiting. Rust and both Python clients expose
`create_batch`, `batch`, `batches` and `terminate_batch`; pass the
same key when retrying an uncertain request.

Like [OpenSandbox BatchSandbox](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/architecture/control-plane/operator.md),
this API describes replicas with one template. GoldenHoop tracks each
member by its public sandbox ID and original runtime reservation. Batch
admission does not use or imply a warm pool. Kubernetes collection still
depends on the original Pod and native exit receipt for each member.

The [real kind fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-public-batch-kind.json)
records concurrent replay, a Worker restart while allocations were held,
per-member isolation and collection of each member's original Pod.
