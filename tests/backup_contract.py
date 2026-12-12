"""Exercise recovery with independent PostgreSQL stores and a private S3 bucket."""
import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
from urllib.parse import urlsplit
from uuid import uuid4

from artifact_contract import Contract as S3Fixture, docker
from postgres_metadata_contract import PostgresFixture


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="gh-backup-contract-") as d, ExitStack() as fixtures:
        root = Path(d).resolve()
        repository = root / "recovery"
        repository.mkdir(mode=0o700)
        instance, pending, sandbox = (str(uuid4()) for _ in range(3))
        services = root / "pg_service.conf"
        for name in ("metadata", "journal"):
            db = PostgresFixture()
            fixtures.callback(db.clean)
            db.start()
            with services.open("a", encoding="utf-8") as out:
                out.write(f"[{name}]\nhost=127.0.0.1\nport={urlsplit(db.url).port}\n"
                          f"user=gh_control\ndbname=gh_control\npassword={db.password}\n")
            if name == "metadata":
                metadata_db = db
                db.query(f"""
                  CREATE SCHEMA goldenhoop_control;
                  CREATE TABLE goldenhoop_control.meta (key text, value text);
                  CREATE TABLE goldenhoop_control.artifacts (id text, state text, payload text);
                  CREATE TABLE goldenhoop_control.metadata (installation_id uuid, schema_version int, singleton bool);
                  INSERT INTO goldenhoop_control.metadata VALUES ('{instance}',5,true);
                  CREATE TABLE goldenhoop_control.operations (id text, state text);
                  INSERT INTO goldenhoop_control.operations VALUES ('{pending}','running');
                  CREATE TABLE goldenhoop_control.sandboxes (id text,cleanup text);
                  INSERT INTO goldenhoop_control.sandboxes VALUES ('{sandbox}','unknown');
                """)
            else:
                db.query(f"""
                  CREATE TABLE goldenhoop_kube_allocations_v1
                    (installation_id uuid, namespace_uid text, sandbox_id uuid, generation bigint, phase text);
                  INSERT INTO goldenhoop_kube_allocations_v1 VALUES ('{instance}','dedicated','{sandbox}',1,'bound');
                """)
        services.chmod(0o600)
        storage = S3Fixture(SimpleNamespace(remove_image=False))
        fixtures.callback(storage.cleanup)
        storage.start()
        marker = os.urandom(8192)
        digest = hashlib.sha256(marker).hexdigest()
        object_id = str(uuid4())
        key = f"goldenhoop/{instance}/{object_id}"
        namespace = {"kind": "s3", "endpoint": storage.endpoint.rstrip("/"),
                     "bucket": storage.bucket, "region": "us-east-1"}
        binding = hashlib.sha256(json.dumps(namespace, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        metadata_db.query(f"""
            INSERT INTO goldenhoop_control.meta VALUES ('artifact_backend','{binding}');
            INSERT INTO goldenhoop_control.artifacts VALUES
                ('{object_id}', 'available', json_build_object('sha256','{digest}')::text);
        """)
        storage.admin("PUT", key, data=marker)
        storage.admin("PUT", f"goldenhoop/{uuid4()}/foreign", data=b"other installation")
        roles = {}
        for name in ("config", "pvc", "node_disks", "snapshots"):
            folder = root / name
            folder.mkdir()
            (folder / "witness").write_bytes(marker)
            roles[name] = str(folder)
        plan = root / "recovery.json"
        plan.write_text(json.dumps({
            "installation_id": instance, "repository": str(repository), "directories": roles,
            "postgres": {"metadata_service": "metadata", "journal_service": "journal",
                         "drill_image": docker("image", "inspect", "postgres:17-bookworm", "--format", "{{.Id}}")},
            "s3": {"endpoint": storage.endpoint, "bucket": storage.bucket, "region": "us-east-1"},
            "witnesses": {"directories/pvc/witness": digest, f"objects/{object_id}": digest},
        }), encoding="utf-8")
        env = {**os.environ, "PGSERVICEFILE": str(services),
               "GOLDENHOOP_ARTIFACT_ACCESS_KEY": storage.access, "GOLDENHOOP_ARTIFACT_SECRET_KEY": storage.secret}

        def cli(command, *params, refuse=False):
            result = subprocess.run([args.cli.resolve(), "backup", command, "--config", plan, *params],
                                    capture_output=True, timeout=200, env=env)
            if refuse:
                assert result.returncode != 0, command
                return
            assert result.returncode == 0, (command, result.stderr.decode(errors="replace")[-340:])
            return json.loads(result.stdout)

        cli("create", refuse=True)
        original = plan.read_bytes()
        without_witness = json.loads(original)
        del without_witness["witnesses"]
        plan.write_text(json.dumps(without_witness), encoding="utf-8")
        storage.admin("PUT", key, data=b"corrupt original")
        cli("create", "--quiesced", refuse=True)
        assert cli("list") == []
        storage.admin("PUT", key, data=marker)
        plan.write_bytes(original)
        saved = cli("create", "--quiesced")["id"]
        assert cli("list")[0]["id"] == saved and cli("verify", saved)["verified"]
        wrong = json.loads(original)
        wrong["s3"]["bucket"] += "-another"
        plan.write_text(json.dumps(wrong), encoding="utf-8")
        cli("verify", saved, refuse=True)
        wrong = json.loads(original)
        del wrong["directories"]["pvc"]
        plan.write_text(json.dumps(wrong), encoding="utf-8")
        cli("drill", saved, refuse=True)
        plan.write_bytes(original)
        drill = cli("drill", saved)
        assert drill["isolated_drill"] and drill["database"]["unfinished_operations"] == [pending]
        assert drill["database"]["uncollected_sandboxes"] == [sandbox]
        target = root / "recovered"
        cli("restore", saved, "--destination", target)
        for name in roles:
            assert (target / "payload" / "directories" / name / "witness").read_bytes() == marker
        objects = target / "payload" / "objects"
        assert list(objects.iterdir()) == [objects / object_id]
        assert (objects / object_id).read_bytes() == storage.admin("GET", key) == marker
        cli("restore", saved, "--destination", target, refuse=True)
        (repository / saved / "payload" / "metadata.dump").write_bytes(b"tampered")
        cli("verify", saved, refuse=True)
        cli("restore", saved, "--destination", root / "bad", refuse=True)
        assert not (root / "bad").exists() and not list(repository.glob(".*ing-*"))
    print("Verified recovery of both databases, unfinished work, PVC, node disks, snapshots, S3 and fixture cleanup.")


if __name__ == "__main__":
    main()
