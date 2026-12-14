"""Replace three independent, owned storage services while their writers are stopped."""

import hashlib
import re
import socket
import time
from types import SimpleNamespace
from urllib.parse import urlsplit
import xml.etree.ElementTree as ET

from artifact_contract import Contract as S3Fixture
from postgres_metadata_contract import PostgresFixture


class Owned:
    def __init__(self, fixture, cleanup):
        self.fixture, self.cleanup = fixture, cleanup

    def close(self):
        if self.cleanup is not None:
            self.cleanup()
            self.cleanup = None


def private_port(endpoint, scheme):
    parts = urlsplit(endpoint)
    assert parts.scheme == scheme and parts.hostname == "127.0.0.1" and parts.port
    return parts.port


def observe_outage(port):
    end = time.monotonic() + 8
    failures = []
    while time.monotonic() < end:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.5):
                failures.clear()
        except ConnectionRefusedError:
            failures.append("connection_refused")
        except TimeoutError:
            # Desktop's forwarding proxy may drop connections while its port
            # binding is being removed. The owned container was already reaped.
            failures.append("connect_timed_out")
        if len(failures) == 3:
            return failures
        time.sleep(0.1)
    raise AssertionError("the original fixture endpoint did not stay unavailable")


def object_keys(store):
    listed = ET.fromstring(store.admin("GET", query={"list-type": "2", "max-keys": "16"}))
    keys = [e.text for e in listed.iter() if e.tag.rsplit("}", 1)[-1] == "Key"]
    assert all(keys) and len(keys) == len(set(keys))
    truncated = [e.text for e in listed.iter() if e.tag.rsplit("}", 1)[-1] == "IsTruncated"]
    assert truncated == ["false"], "the test bucket listing is not complete"
    return set(keys)


class ExternalBackends:
    """Each active backend is registered before start, including replacements."""

    def __init__(self, resources):
        self.resources = resources
        self.owned = {}

    def __getitem__(self, role):
        return self.owned[role].fixture

    def _register(self, role, fixture, cleanup):
        assert role not in self.owned or self.owned[role].cleanup is None
        owned = Owned(fixture, cleanup)
        self.resources.callback(owned.close)
        self.owned[role] = owned
        return fixture

    def postgres(self, role, *, prior=None, port=None):
        assert role in ("metadata", "journal")
        fixture = PostgresFixture()
        if prior is not None:
            fixture.password = prior.password
        self._register(role, fixture, fixture.clean)
        fixture.start(port=port)
        return fixture

    def s3(self, *, prior=None, port=None):
        fixture = S3Fixture(SimpleNamespace(remove_image=False), bucket=prior.bucket if prior else None)
        if prior is not None:
            fixture.access, fixture.secret = prior.access, prior.secret
        self._register("s3", fixture, fixture.cleanup)
        fixture.start(port=port)
        return fixture

    def restore(self, *, assert_quiesced, metadata_witness, journal_witness, expected_objects):
        """Destroy only these fixtures, then restore one service at a time at its original address.

        A witness is a read-only SQL query and its expected output. The caller
        supplies the exact object keys and bytes observed before quiescing.
        """
        assert set(self.owned) == {"metadata", "journal", "s3"}
        originals = {role: self[role] for role in self.owned}
        ids = {role: x.container if role == "s3" else x.container_id for role, x in originals.items()}
        assert all(re.fullmatch(r"[0-9a-f]{64}", identity or "") for identity in ids.values())
        assert len(set(ids.values())) == 3 and 0 < len(expected_objects) <= 4
        assert all(isinstance(data, bytes) and 0 < len(data) < 1024**2 for data in expected_objects.values())
        metadata, journal, store = (originals[x] for x in ("metadata", "journal", "s3"))
        ports = {"metadata": private_port(metadata.url, "postgres"), "journal": private_port(journal.url, "postgres"),
                 "s3": private_port(store.endpoint, "http")}
        assert len(set(ports.values())) == 3
        witnesses = {"metadata": metadata_witness, "journal": journal_witness}

        def check(roles):
            found = []
            for role in roles:
                if role == "s3":
                    assert object_keys(self[role]) == expected_objects.keys(), "fixture object keys differ"
                    for key, value in expected_objects.items():
                        assert self[role].admin("GET", key) == value, "fixture object bytes differ"
                else:
                    sql, expected = witnesses[role]
                    assert self[role].query(sql) == expected, "fixture database witness differs"
                found.append(role)
            return found

        def require_quiesced():
            assert assert_quiesced() is True, "writers must be stopped during external restore"

        require_quiesced()
        check(ports)
        backups = {role: originals[role].backup() for role in witnesses}
        assert all(data.startswith(b"PGDMP") for data in backups.values()), "custom PostgreSQL backup missing"
        objects = {key: store.admin("GET", key) for key in expected_objects}
        assert objects == expected_objects
        evidence = {}
        for role, original in originals.items():
            require_quiesced()
            self.owned[role].close()
            outage = observe_outage(ports[role])
            healthy = check(r for r in ports if r != role)
            if role == "s3":
                fresh = self.s3(prior=original, port=ports[role])
                assert fresh.container != ids[role]
                assert (fresh.endpoint, fresh.bucket) == (original.endpoint, original.bucket)
                assert not object_keys(fresh), "restore destination is not an empty bucket"
                for key, data in objects.items():
                    fresh.admin("PUT", key, data=data)
                replacement = fresh.container
                bytes_sha256 = {key: hashlib.sha256(value).hexdigest() for key, value in objects.items()}
            else:
                fresh = self.postgres(role, prior=original, port=ports[role])
                assert fresh.container_id != ids[role] and fresh.url == original.url
                assert fresh.query("SELECT count(*) FROM pg_catalog.pg_tables "
                                   "WHERE schemaname IN ('public','goldenhoop_control');") == "0", (
                                       "restore destination is not an empty database")
                fresh.restore(backups[role])
                replacement = fresh.container_id
                bytes_sha256 = {"pg_dump": hashlib.sha256(backups[role]).hexdigest()}
            require_quiesced()
            check(ports)
            evidence[role] = {"original_container": ids[role], "replacement_container": replacement,
                              "endpoint_unavailable": outage, "other_services_healthy": healthy,
                              "empty_destination": True, "same_address": True,
                              "restored_sha256": bytes_sha256, "restored_readback": True}
        return evidence
