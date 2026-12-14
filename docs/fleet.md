# Distribute sandbox jobs across servers

[简体中文](fleet.zh-CN.md) · [Host setup](interactive-installation.md#single-host) · [Kubernetes](helm.md)

Run `goldenhoopd fleet` in front of independent API/worker installations. The gateway selects an installation for each new sandbox and routes later operations to that installation. An existing [high-availability deployment](helm.md) counts as one member with a stable URL.

Use a development build with the fleet command and installation identity checks on every member. Each gateway serves a single trusted team. The gateway token authorizes access to all sandboxes created through that gateway. Give separate trust domains separate gateways, routing databases and member credentials.

## Prepare the members

1. [Run a sandbox](getting-started.md#first-sandbox) on each installation. Record the `installation_id` from its authenticated `/healthz` response.
2. Create a dedicated installation-wide key on each member with permission to read profiles, host resources and quota, create and delete sandboxes, run commands and read and write files. Check `/v1/profiles`, `/v1/host-resources` and `/v1/quota` with that key.
3. Store each key in a private file owned by the gateway account with mode `0600`. Prepare a separate gateway token and a new routing database. Give clients only the gateway URL and gateway token.

<a name="configuration"></a>

## Configure the gateway

Save this example as `/etc/goldenhoop/fleet.json` with mode `0600`. Replace the UUIDs, URLs and key paths. Supply 1 to 64 distinct installations. Use a trusted HTTPS origin for each remote member. Plain HTTP requires a loopback IP.

```json
[
  {
    "installation_id": "10000000-0000-4000-8000-000000000001",
    "endpoint": "https://workers-a.example.org",
    "token_file": "/etc/goldenhoop/worker-a.token",
    "reserve_disk_bytes": 10737418240,
    "cached_images": ["debian:bookworm-slim"]
  },
  {
    "installation_id": "10000000-0000-4000-8000-000000000002",
    "endpoint": "https://workers-b.example.org",
    "token_file": "/etc/goldenhoop/worker-b.token"
  }
]
```

For a single gateway, create a writable data directory and start the service with SQLite.

```bash
goldenhoopd --database /var/lib/goldenhoop-fleet/routes.db fleet \
  --workers /etc/goldenhoop/fleet.json \
  --token-file /etc/goldenhoop/fleet.token \
  --bind 127.0.0.1:18090
```

For multiple replicas, use a PostgreSQL-enabled build and replace `--database /var/lib/goldenhoop-fleet/routes.db` with `--postgres-url-file /etc/goldenhoop/fleet-db.url`. All replicas share the same routing database, inventory and gateway token. Each member has a separate database. Expose a TLS reverse proxy with event stream buffering disabled for remote clients.

## Verify placement

1. [Configure your client](clients.md#connect) to use `http://127.0.0.1:18090` on the gateway host. Run `goldenhoop profiles` with the gateway token. Check for an available profile.
2. [Run the CLI example](clients.md#cli) or use the SDK to create a sandbox, run a command, read the output, transfer files and delete it. Replaying the same creation key and request should recover the same ID.
3. Read authenticated `/metrics` and group `goldenhoop_fleet_ready`, `goldenhoop_fleet_draining`, `goldenhoop_fleet_inflight` and `goldenhoop_fleet_free_sandboxes` by `installation`. Check for `cleanup: complete` on the original member.

The gateway supports sandbox creation, listing, inspection, pause, resume, deletion, commands, output streams, files, directories and diagnostics. Use each installation directly for desktops, pools, snapshots, volumes, networking and administration. Follow `next_cursor` when listing sandboxes. Pages contain at most 100 entries.

If a member is unreachable, the default list request returns HTTP 503. Use `GET /v1/sandboxes?partial=true` to see reachable sandboxes and the IDs that could not be checked in `unavailable_ids`. Pass the returned cursor as `after` with `partial=true` even when `items` is empty. Stop when `next_cursor` is null. Event streams and file transfers have separate limits so you can still query task and cleanup status.

<a name="placement"></a>

## How the gateway chooses a worker

Health probes collect profiles, resource headroom and host observations concurrently. Stale, unavailable, full and draining members are excluded from new placements. Conflicting isolation or placement types under the same profile ID fail closed. The gateway scores eligible members using available capacity, in-flight requests, observed startup time, network latency and operator-maintained `cached_images`. Each member enforces its own resource limits and image policy. For Kubernetes, [sample capacity on the execution nodes](agent-workspaces.md#cluster-capacity) as well.

Set `reserve_disk_bytes` to stop new allocations if free disk space on a member falls below the threshold or cannot be confirmed. On throttling, honor `Retry-After` and reuse the original request key and payload.

<a name="recovery"></a>

## Recover from a member outage

- Set `"drain": true` for the member and restart or roll out the gateway replicas. Wait for work and cleanup to finish before stopping that member. Clear the flag and reload the configuration when the member is ready.
- If a member disappears, probes exclude it from new placements. A recorded assignment stays pinned to the original installation. Retry a lost response with the same request and key. A different key can duplicate an accepted request.
- On an identity mismatch, verify the member URL and restore the original installation and routing records. A fresh database at the same address cannot recover existing jobs.
- Keep a consistent backup of the routing database and [each member](operations.md#full-backup). Confirm all replicas use the same routing database before switching traffic.
