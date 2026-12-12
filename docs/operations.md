# Installation quotas and recovery

[简体中文](operations.zh-CN.md)

## Adjust the installation budget

In a matching release use installer option **13** or **调整配额** in the console overview. CLI users set `GOLDENHOOP_ENDPOINT` and `GOLDENHOOP_API_TOKEN` securely. Global readers can inspect charges. Changes require the bootstrap token. Save this example as `quota.yaml` and set `INSTALLATION_ID` and `REVISION` from the GET result.

```yaml
quota:
  max_sandboxes: 500
  cpu_cores: 256
  memory_gib: 1024
  max_pids: 131072
```

```bash
goldenhoop quota get
goldenhoop quota set quota.yaml --installation "$INSTALLATION_ID" --revision "$REVISION"
```

The initial limits are 16 sandboxes, 16 cores, 32 GiB and 4096 processes. Limits persist in the installation database. The server checks policy and usage in the admission transaction. Pending cleanup still counts. It refuses a decrease below any reservation or a conflicting edit. Reload the policy and review the change before retrying. GET reports CPU in millicores and memory in bytes under `used` and `available`. Actual placement also depends on runtime and node capacity.

## Prepare a consistent recovery set

Use installer option **14** or the CLI on a trusted Linux backup host. Create a private repository outside all sources with `install -d -m 0700 /srv/recovery`. Keep it on protected storage separate from the installation. Record the real UUID reported by authenticated `/healthz`. Adapt the paths and save the plan as `/etc/goldenhoop/recovery.yaml` with mode 0600.

```yaml
installation_id: 11111111-1111-4111-8111-111111111111
repository: /srv/recovery
sqlite: /var/lib/goldenhoop-api/control.db
directories:
  config: /etc/goldenhoop
  artifacts: /var/lib/goldenhoop-worker/artifacts
```

The plan defines the entire scope. Include a `config` directory and add every required `snapshots`, `volumes`, `pvc` and `node_disks` directory under its own name. Mount retained PVCs and node disks as consistent offline copies. Use ordinary files and directories with UTF-8 names. Symlinks and special files are rejected. Protect the backups as credentials and retain the manifest ID separately.

For a PostgreSQL and S3 installation replace the top-level `sqlite` field with the following fields. Use libpq services in a private `PGSERVICEFILE`, matching `psql`, `pg_dump` and `pg_restore` tools, and a local digest-pinned PostgreSQL image on the drill host. Set `GOLDENHOOP_ARTIFACT_ACCESS_KEY`, `GOLDENHOOP_ARTIFACT_SECRET_KEY` and optionally `GOLDENHOOP_ARTIFACT_SESSION_TOKEN` for capture. Only the installation's object prefix is copied. Optional top-level `witnesses` maps payload paths such as `directories/pvc/marker` or `objects/<uuid>` to expected SHA-256 hex digests.

```yaml
postgres:
  metadata_service: gh_meta
  journal_service: gh_journal
  drill_image: "postgres@sha256:<digest>"
s3:
  endpoint: https://storage.example.org
  region: us-east-1
  bucket: sandbox-artifacts
```

Drain and stop all writers, including both control replicas, workers, guests, storage jobs and external clients. Keep the database servers and object store available. Close SQLite cleanly after checkpointing. Any WAL, SHM or rollback journal blocks capture. Keep writes paused until create succeeds. The flag confirms this operational step. Each command must succeed before proceeding.

```bash
plan=/etc/goldenhoop/recovery.yaml
id=$(goldenhoop backup create --config "$plan" --quiesced | jq -er .id) || exit 1
goldenhoop backup list --config "$plan"
goldenhoop backup verify "$id" --config "$plan"
goldenhoop backup drill "$id" --config "$plan"
goldenhoop backup restore "$id" --config "$plan" --destination "/srv/restore-$id"
```

Verify checks the manifest, inventory, object namespace, configured directory roles, witnesses and database readability. Drill restores a private copy, checks SQLite integrity or loads both PostgreSQL archives into a network-isolated Docker server, compares installation identity, pending operations, uncollected sandboxes and the allocation ledger, and removes the rehearsal. Record the JSON result and `elapsed_ms`.

Restore requires a new absolute destination. Review its `payload/directories` and `payload/objects` against the original mounts and `goldenhoop/<installation_id>/` prefix. Rebuild in isolation with `payload/metadata.sqlite` or load `metadata.dump` and `journal.dump` into clean databases using `pg_restore --exit-on-error --single-transaction` for each. Reapply ownership, access controls and storage bindings. Fence the old installation before restarting a single writer. Check the original UUID, reconcile unsettled IDs, read a retained witness and run a create/execute/delete cycle before opening traffic.

For local artifact storage, map `directories.artifacts` to the root containing `goldenhoop/<installation_id>/`. Creation compares every available artifact with the digest committed in the database, including when no witnesses are configured. A missing or damaged original blocks publication of the backup.

## Schedule the latest backup drill

On the recovery host install the verified client at `/usr/local/bin/goldenhoop` and prepare the same plan. Run from the source tree. The timer runs Sundays at 03:00 local time and catches up missed runs. Monitor the service exit status and backup age separately. A drill uses an existing backup and needs space for another copy.

```bash
sudo install -m 0644 packaging/systemd/goldenhoop-backup-drill.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl start goldenhoop-backup-drill.service
sudo journalctl -u goldenhoop-backup-drill.service -n 20
sudo systemctl enable --now goldenhoop-backup-drill.timer
```
