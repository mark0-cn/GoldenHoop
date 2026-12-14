# Prepare an offline SQLite upgrade

[简体中文](single-host-upgrade.zh-CN.md) · [Backups and recovery](operations.md#backup)

This procedure is for a native service on Linux. For installer-managed Docker, [upgrade or roll back the Docker installation](operations.md#upgrade).

Use the candidate `goldenhoopd` to prepare and verify a migration before
installing it or changing the original database. This Linux command reads
an offline SQLite database and runs the included migrator on a private
copy. It never switches the installed binary, changes the live database,
or moves blobs or volume backings.

For a guided check, choose **7 Upgrade → 2 Offline SQLite migration check** in the management menu. Supply the verified target executable and its digest, the original installation ID and schema, the database path and a fresh private output directory.

The offline upgrade check starts at schema 29
(revision `40cf9eb7b18b48330749566cff857c152911ba46`). The current target is schema 33.
This is a metadata preparation check, not a promise of compatibility
between released packages. The full [release gate](development/release.md)
also requires a populated installed-runtime upgrade with actual artifact
and volume readback and fencing checks.

1. Stop external admission. Collect all sandboxes, retire warm pools and
   finish pending commands, volume attachment closure and storage
   operations. Retain the original installation settings, credentials,
   artifact storage and detached data volumes. Native operation and
   namespace drains have [their own receipts](firecracker-installation.md).
2. Stop both installed services and verify that neither process remains.
   Record the installation UUID from the old API's `/healthz` before its
   shutdown. The old worker's stable `control.worker.lock` file must stay
   in place. If any SQLite `-wal`, `-shm` or `-journal` file remains, recover
   and close the database using the old version. SQLite may keep committed
   state in its [write-ahead log](https://sqlite.org/wal.html); manually
   dropping these files can lose data.
3. Verify the candidate binary and create an owner-only staging parent
   on a local filesystem. Run the candidate as the operator who can read
   the stopped installation database and take its worker lock. Use a fresh
   destination beneath that private parent:

   ```sh
   sudo install -d -o root -g root -m 0700 /var/lib/goldenhoop-upgrade
   sudo /path/to/verified/goldenhoopd --database /var/lib/goldenhoop-api/control.db \
     prepare-sqlite-upgrade --installation <original-uuid> --from-schema 29 \
     --output /var/lib/goldenhoop-upgrade/verify-29-to-33
   ```

The complete result contains `backup.sqlite3` (byte-identical to the
stopped source), `migrated.sqlite3`, and an `upgrade.json` receipt with
both digests, the schema versions and the original installation UUID.
It also records counts for the retained sandbox, operation, execution,
idempotency, artifact, volume and attachment rows. The files are private;
the backup can contain installation metadata and should be treated the
same way as the source. Preserve the separate blob, config and volume
backups when preparing a release migration.

Ordinary errors remove their scratch directory and publish no result. A
process killed before publication can leave a `.goldenhoop-upgrade-*`
scratch directory beneath the chosen parent. Once its process is gone,
remove only the directory identified as belonging to that attempt and
rerun. Verify `upgrade.json` and both hashes before relying on an existing
result. Do not use an older binary against a migrated database, or use the
backup to roll back after admitting new writes without a reconciliation
procedure.

## Version change acceptance

The `single-host-version-upgrade` workflow tests the exact M4 source
revision against the candidate Linux package. It builds both binaries
separately and checks their digests. The pinned older binary uses a
fixture-only systemd launcher compatible with its bootstrap interface;
the candidate starts with the actual packaged units. These are two
source versions of a prerelease, not an upgrade between tagged releases.

The old service creates a real gVisor sandbox and artifact. The fixture
collects the sandbox but keeps its metadata and original blob before
stopping both services. It verifies that the old binary refuses the new
schema on a separate copy, then exercises a rollback to the exact backup
before the candidate serves requests. On the final switch it verifies the
unchanged installation and configuration, original on-disk artifact and
served bytes, and an old create request that returns its original identity
without allocating a runtime. A new command for the collected sandbox
must be refused. A fresh sandbox must run and collect on the candidate.

A PR affecting the upgrade path runs the installed upgrade check
automatically. Open the PR's checks to find its same-run receipt.

The receipt covers the SQLite/local artifact installation. Actual volume
backing preservation through a native version change and Kubernetes
installation remain distinct gates.
