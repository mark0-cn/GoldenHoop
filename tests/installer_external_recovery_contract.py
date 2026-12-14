"""Recover an installed Kubernetes service against replacement external storage."""

import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from uuid import UUID, uuid4

from installer_bootstrap_contract import K3S, k, output, run, selected_state, wait_for_cri_collection, workload
from installer_external_recovery_fixture import object_keys, observe_outage, private_port


def fence_units(state, installed, namespace):
    owner = json.loads((state / "owner.json").read_bytes())
    assert owner["identity"]["namespace"] == namespace and owner["identity"]["mode"] == "existing"
    assert re.fullmatch(r"[0-9a-f]{16}", owner["owner"])
    prefix = "goldenhoop-" + owner["owner"]
    units = [prefix + "-" + role + ".service" for role in ("service", "operator", "node")]
    assert installed["service"] == units[0]
    assert all(Path("/etc/systemd/system", unit).is_file() for unit in units)
    for unit in units:
        run("systemctl", "stop", unit, timeout=95)
    return units


def recover_external(namespace, backends, sentinel, sentinel_content, *, upgrade=None):
    state, installed = selected_state(namespace)
    scope = json.loads((state / "scope.json").read_bytes())
    pids = json.loads((state / "worker.json").read_bytes())["podPidLimit"]
    assert type(pids) is int and 0 < pids <= 2**32 - 1
    assert k("get", "namespace", namespace, "-o", "jsonpath={.metadata.uid}") == installed["namespace_uid"]
    token_file = Path(installed["token_file"])
    token = token_file.read_bytes()
    env = {name: value for name, value in os.environ.items() if not name.startswith("GOLDENHOOP_")}
    env["GOLDENHOOP_API_TOKEN"] = token.decode().strip()
    installation = str(UUID(installed["installation_id"]))
    profile, image = "kubernetes-gvisor", scope["agentImage"]
    witness = (f"restore-verified:{uuid4().hex}\n").encode()

    def cli(*args):
        executable = upgrade.cli if upgrade else state / "bundle/bin/goldenhoop"
        return run(executable, "--endpoint", installed["endpoint"], *args, env=env, timeout=180).stdout

    def live(sandbox):
        selector = "goldenhoop.io/sandbox=" + sandbox
        pods = json.loads(k("get", "pods", "-n", namespace, "-l", selector, "-o", "json"))["items"]
        pod, = pods
        assert pod["spec"]["nodeName"] == installed["node"]
        assert pod["spec"]["runtimeClassName"] == installed["runtime_class"]
        assert k("get", "runtimeclass", installed["runtime_class"], "-o", "jsonpath={.handler}") == "runsc-loopback"
        assert cli("exec", sandbox, "--", "/bin/sh", "-ec",
                   "test -r /proc/gvisor/kernel_is_gvisor; test \"$(awk 'NR>2 {print $1}' /proc/net/dev)\" = 'lo:'") == b""
        uid = str(UUID(pod["metadata"]["uid"]))
        if upgrade:
            native = [item["id"] for item in json.loads(output(
                K3S / "crictl", "pods", "--namespace", namespace, "-o", "json"))["items"]
                if item["metadata"]["uid"] == uid]
            [pod_id] = native
            assert re.fullmatch(r"[0-9a-f]{64}", pod_id)
            view = json.loads(output(K3S / "crictl", "inspectp", pod_id))
            assert view["status"]["state"] == "SANDBOX_READY" and view["info"]["runtimeType"] == "io.containerd.runsc.v1"
            return {"selector": selector, "uid": uid, "cri_id": pod_id, "runtime": view["info"]["runtimeType"]}
        return {"selector": selector, "uid": uid}

    def absent(runtime):
        assert not json.loads(k("get", "pods", "-n", namespace, "-l", runtime["selector"], "-o", "json"))["items"]
        states = wait_for_cri_collection(namespace, runtime["uid"])
        assert states[-1] == "absent"
        return states

    def settled(sandbox):
        public = json.loads(cli("get", sandbox))
        assert (public["id"], public["state"], public["cleanup"]) == (sandbox, "terminated", "complete")

    def check_identity():
        status = json.loads(cli("doctor", "--limit", "1"))["health"]
        assert status["installation_id"] == installation and status["worker_ready"] is True
        assert token_file.read_bytes() == token

    with tempfile.TemporaryDirectory(prefix="gh-external-recovery-") as temp:
        path = Path(temp)
        upload = path / "input"
        upload.write_bytes(witness)
        create_args = ("create", "--profile", profile, "--image", image, "--ttl", "1200",
                       "--memory-bytes", str(384 * 1024**2), "--cpu-millis", "250",
                       "--pids", str(pids), "--idempotency-key", str(uuid4()))
        result = json.loads(cli(*create_args))
        original = str(UUID(result["sandbox"]["id"]))
        execution = None
        try:
            old_runtime = live(original)
            cli("file-put", original, str(upload), "external-recovery.bin")
            if upgrade:
                command = json.loads(cli("exec", original, "--json", "--", "/bin/cat", "/workspace/external-recovery.bin"))
                execution = command["execution"]
                assert (execution["state"], execution["exit_code"], execution["cleanup"]) == ("succeeded", 0, "complete")
                assert base64.b64decode(command["stdout_base64"], validate=True) == witness
            else:
                assert cli("exec", original, "--", "/bin/cat", "/workspace/external-recovery.bin") == witness
            capture = json.loads(cli("artifact-capture", original, "external-recovery.bin", "--name", "retained-recovery.bin"))
            artifact = str(UUID(capture["id"]))
            store = backends["s3"]
            keys = object_keys(store)
            assert sentinel in keys and len(keys) == 2, "expected exactly the old object and the retained artifact"
            artifact_key, = keys - {sentinel}
            assert store.admin("GET", artifact_key) == witness
        finally:
            cli("delete", original)
        settled(original)
        prior_cri = absent(old_runtime)
        existing_objects = {sentinel: sentinel_content, artifact_key: witness}
        meta_sql = "SELECT installation_id::text FROM goldenhoop_control.metadata WHERE singleton;"
        journal_sql = ("SELECT receipt::text || '|' || collection::text FROM goldenhoop_kube_allocations_v1 "
                       f"WHERE installation_id = '{installation}' AND sandbox_id = '{original}' "
                       "AND receipt IS NOT NULL AND collection IS NOT NULL;")
        original_journal = backends["journal"].query(journal_sql)
        assert original_journal, "missing original owned allocation and collection"
        assert not json.loads(k("get", "pods", "-n", namespace, "-l", "goldenhoop.io/sandbox", "-o", "json"))["items"]

        print("External storage recovery: workload settled; stopping the original installation's writers.", flush=True)
        units = fence_units(state, installed, namespace)
        api_outage = observe_outage(private_port(installed["endpoint"], "http"))

        def quiesced():
            return all(output("systemctl", "show", "--property=ActiveState", "--value", unit) == "inactive"
                       for unit in units)

        if upgrade:
            upgrade.assert_stopped(units)
        replacements = backends.restore(assert_quiesced=quiesced,
                                        metadata_witness=(meta_sql, installation),
                                        journal_witness=(journal_sql, original_journal),
                                        expected_objects=existing_objects)

        def resume_and_readback(label):
            for unit in reversed(units):
                run("systemctl", "start", unit, timeout=95)
            deadline = time.monotonic() + 90
            while time.monotonic() < deadline:
                try:
                    check_identity()
                    break
                except (AssertionError, subprocess.SubprocessError):
                    time.sleep(1)
            else:
                raise AssertionError(f"{label} did not become ready on restored storage")
            settled(original)
            if execution:
                assert json.loads(cli("execution", str(UUID(execution["id"])))) == execution
            assert backends["journal"].query(journal_sql) == original_journal
            download = path / label
            cli("artifact-download", artifact, str(download))
            assert download.read_bytes() == witness
            assert object_keys(backends["s3"]) == existing_objects.keys()

        if upgrade:
            upgrade.stage()
            upgrade.switch(candidate=True)
            upgrade.switch(candidate=False)
        print("External storage recovery: three independent readbacks verified; starting the original installation.", flush=True)
        resume_and_readback("restored-baseline")
        if upgrade:
            upgrade.observe("restored-baseline")
            assert fence_units(state, installed, namespace) == units
            upgrade.assert_stopped(units)
            upgrade.switch(candidate=True)
            resume_and_readback("candidate")
            upgrade.observe("candidate")
            repeated = json.loads(cli(*create_args))
            assert (repeated["sandbox"]["id"], repeated["operation"]["id"]) == (original, result["operation"]["id"])
            settled(original)
            absent(old_runtime)
            assert backends["journal"].query(journal_sql) == original_journal
            upgrade.report["original_create_replayed_without_allocation"] = True

        sandbox, runtime = workload(cli, live, check_identity, profile, image, pids=pids, external_s3=backends["s3"])
        assert sandbox != original and runtime["uid"] != old_runtime["uid"]
        cri_states = absent(runtime)
        removed = json.loads(cli("artifact-delete", artifact))
        assert removed["state"] == "deleted" and removed["cleanup"] == "complete"
        assert object_keys(backends["s3"]) == {sentinel} and backends["s3"].admin("GET", sentinel) == sentinel_content
        assert backends["metadata"].query(meta_sql) == installation and backends["journal"].query(journal_sql) == original_journal
        assert backends["metadata"].query("SELECT value FROM gh_installer_fixture;") == "keep"
        if upgrade:
            assert runtime["cri_id"] != old_runtime["cri_id"]
            upgrade.report.update(original_execution=execution["id"], original_native_runtime=old_runtime,
                                  candidate_native_runtime=runtime)
        return {"installation": installation, "namespace_uid": installed["namespace_uid"],
                "api_stopped": api_outage, "writers_stopped_for_restore": True, "replacements": replacements,
                "original_sandbox": original, "original_create_operation": result["operation"]["id"],
                "original_pod_uid": old_runtime["uid"],
                "original_cri_states": prior_cri, "original_journal_sha256": hashlib.sha256(original_journal.encode()).hexdigest(),
                "retained_artifact": artifact, "restored_artifact_sha256": hashlib.sha256(witness).hexdigest(),
                "retained_artifact_collected": True, "preexisting_metadata_and_s3_preserved": True,
                "new_sandbox": sandbox, "new_pod_uid": runtime["uid"], "new_cri_states": cri_states, "cleanup": "complete"}
