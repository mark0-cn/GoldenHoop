"""Owned kind-node fixture: replace the original API on its exact endpoint, then run its public workload."""
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
import tempfile
import time
from uuid import UUID, uuid4

PUB=Path("/run/goldenhoop-gateway-contract")
EXIT=Path("/run/goldenhoop-fixture-exit")
BIN=Path("/usr/local/bin")
BIND="127.0.0.1:38182"


def call(argv, *, env=None, limit=45):
    p=subprocess.run(argv,stdin=subprocess.DEVNULL,capture_output=True,timeout=limit,env=env)
    if p.returncode:
        # No child diagnostics (some clients include URLs/headers). Export only the operation.
        raise AssertionError(f"fixture command {Path(argv[0]).name} exited {p.returncode}")
    return p.stdout


def wait(check, seconds):
    end=time.monotonic()+seconds
    while time.monotonic()<end:
        value=check()
        if value:return value
        time.sleep(.3)
    raise AssertionError("timed out at "+check.__name__)


def main():
    os.umask(0o077)
    raw=Path("/etc/hostname").read_text().strip()
    assert re.fullmatch(r"gh-m5-res-pg-[a-f0-9]{12}-control-plane",raw)
    ctx=call(["kubectl","--kubeconfig","/etc/kubernetes/admin.conf","config","current-context"]).decode().strip()
    assert ctx and PUB.is_dir() and EXIT.is_dir()
    scope_path=EXIT/"scope.json"
    scope=json.loads(scope_path.read_bytes())
    assert not scope.get("managedVolumes") and scope["gvisorLoopback"]
    instance=str(UUID(scope["installationId"]))
    token=(PUB/"token").read_text().strip()
    def health():
        c=http.client.HTTPConnection("127.0.0.1",38182,timeout=3)
        try:
            c.request("GET","/healthz",headers={"Authorization":"Bearer "+token})
            r=c.getresponse()
            assert r.status==200
            return json.loads(r.read(16384))
        finally:c.close()
    def idle():
        info=health()
        assert info["installation_id"]==instance
        return info["worker_ready"] is False
    # The first contract has explicitly stopped its owned worker; the last
    # heartbeat can remain current for ten seconds after graceful shutdown.
    wait(idle,25)
    pid=int((PUB/"api.pid").read_text())
    assert Path(f"/proc/{pid}/exe").resolve()==BIN/"goldenhoopd"
    os.kill(pid,signal.SIGINT)
    wait(lambda:not Path(f"/proc/{pid}").exists(),15)
    # kind mounts /run noexec. Keep credentials there but stage the verified
    # daemon on a private, executable filesystem for the actual service test.
    with tempfile.TemporaryDirectory(dir="/var/lib",prefix="gh-installer-service-") as tmp:
        root=Path(tmp)
        def write(name,obj):
            p=root/name
            p.write_text(json.dumps(obj))
            return str(p)
        worker=json.loads((EXIT/"gateway.json").read_bytes())
        worker["isolation"]="gvisor"
        config=write("private.json",{"bind":BIND, "metadataUrlFile":str(PUB/"public-postgres-url"),"tokenFile":str(PUB/"token"),
                    "workerConfig":write("worker.json",worker),"s3Endpoint":"http://127.0.0.1:9000",
                    "s3Bucket":(PUB/"artifact-bucket").read_text().strip(),"s3Region":"us-east-1",
                    "s3AccessKeyFile":str(PUB/"artifact-access"),"s3SecretKeyFile":str(PUB/"artifact-secret")})
        out=root/"review"
        helper=[sys.executable,"-I",str(BIN/"goldenhoop-cluster.py")]
        args=[*helper,"--backend","gvisor","--role","service","--scope",str(scope_path),"--kubeconfig","/etc/kubernetes/admin.conf",
              "--context",ctx,"--namespace",scope["namespace"],"--output",str(out),"--service-files",config]
        plan=json.loads(call([*args,"--plan-only"]))
        assert all(a["action"]=="keep" for a in plan["plan"]["actions"])
        applied=json.loads(call([*args,"--confirm-plan",plan["plan_sha256"]]))
        assert applied["metadata_bound"] and applied["installation_id"]==instance and not applied["runtime_verified"]
        start=[*helper,"--serve-from",str(out),"--service-files",config]
        assert json.loads(call([*start,"--check-service"]))["service_configuration_verified"]
        proc=subprocess.Popen(start,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        try:
            def observation():
                assert proc.poll() is None,"supervisor exited before profiled readiness"
                paths=list(out.glob("service-observation-*.json"))
                return json.loads(paths[0].read_bytes()) if paths else None
            seen=wait(observation,435)
            assert seen["plan_sha256"]==plan["plan_sha256"] and seen["installation_id"]==instance
            assert seen["worker_ready"] and seen["available_profile"]=="kubernetes-gvisor"
            env={k:v for k,v in os.environ.items() if not k.startswith("GOLDENHOOP_")}
            env["GOLDENHOOP_API_TOKEN"]=token
            cli=[str(BIN/"goldenhoop"),"--endpoint","http://"+BIND]
            created=json.loads(call([*cli,"create","--profile","kubernetes-gvisor","--image",scope["agentImage"],
                                   "--ttl","150","--cpu-millis","250","--memory-bytes",str(384*1024*1024),
                                   "--pids","256","--idempotency-key",str(uuid4())],env=env,limit=85))
            sid=str(UUID(created["sandbox"]["id"]))
            try:
                value=("installer workload "+sid+"\n").encode()
                original=root/"bytes"
                original.write_bytes(value)
                call([*cli,"file-put",sid,str(original),"verify.txt"],env=env)
                assert call([*cli,"exec",sid,"--","/bin/cat","/workspace/verify.txt"],env=env)==value
            finally:
                call([*cli,"delete",sid],env=env,limit=85)
            end=json.loads(call([*cli,"get",sid],env=env))
            assert end["id"]==sid and end["state"]=="terminated" and end["cleanup"]=="complete"
            assert health()["installation_id"]==instance
            with (out/"component"/"goldenhoopd").open("rb") as daemon:
                sha=hashlib.file_digest(daemon,"sha256").hexdigest()
            assert sha==plan["plan"]["component"]["sha256"]
            overlap = {}
            if sys.argv[1:] == ["--overlap"]:
                def ready():
                    status = health()
                    assert proc.poll() is None and status["installation_id"] == instance and status["worker_ready"]
                    profiles = json.loads(call([*cli, "profiles"], env=env))
                    assert any(p["id"] == "kubernetes-gvisor" and p["availability"] == "available" for p in profiles)
                ready()
                checkpoint = {"nonce": str(uuid4()), "cluster_installation": instance, "cluster_sandbox": sid,
                              "namespace_uid": scope["namespaceUid"], "supervisor_pid": proc.pid}
                print(json.dumps(checkpoint), flush=True)
                assert select.select([sys.stdin], [], [], 280)[0], "local workload did not acknowledge the checkpoint"
                ack = json.loads(sys.stdin.buffer.readline(1025))
                assert set(ack) == {"nonce", "sha256"} and ack["nonce"] == checkpoint["nonce"]
                assert re.fullmatch(r"[a-f0-9]{64}", ack["sha256"])
                ready()  # Still the same live child, authenticated API, worker, and profile after local cleanup.
                overlap = {"overlap": {"checkpoint": checkpoint, "local_receipt_sha256": ack["sha256"],
                                       "ready_after_local_cleanup": True}}
        finally:
            if proc.poll() is None:proc.terminate()
            assert proc.wait(timeout=48)==0
        print(json.dumps({**seen,"daemon_sha256":sha,"public_workload_probe":"passed","sandbox_id":sid,
                          "sandbox_cleanup":"complete","command_output_exact":True,"supervisor_stopped":True,**overlap}),flush=True)


if __name__=="__main__":
    main()
