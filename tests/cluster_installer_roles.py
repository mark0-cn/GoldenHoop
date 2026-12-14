"""Start the actual staged Pod operator with a short-lived dedicated identity; no runtime boot is claimed."""
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
from uuid import UUID


def verify_operator_service(script, folder, admin, context):
    plan = json.loads((folder / "plan.json").read_bytes())
    assert plan["role"] == "operator" and plan["backend"] in ("gvisor","kata")
    def call(argv):
        return subprocess.check_output(argv, stderr=subprocess.DEVNULL, timeout=30)
    k = ["kubectl","--kubeconfig",str(admin),"--context",context]
    # All private files exist only in the test-owned directory and are not put in the report.
    with tempfile.TemporaryDirectory(dir=folder, prefix="service-check-") as tmp:
        root = Path(tmp)
        identity = "goldenhoop-reservations-" + UUID(plan["installation_id"]).hex
        token = call(k + ["-n",plan["namespace"],"create","token",identity,"--duration=10m"]).decode().strip()
        clusters = json.loads(call(k + ["config","view","--minify","--raw","--flatten","-o","json"]))["clusters"]
        assert len(clusters)==1
        def private(name, obj):
            path=root/name
            with os.fdopen(os.open(path, os.O_WRONLY|os.O_CREAT|os.O_EXCL, 0o600), "w") as f:
                json.dump(obj,f)
            return str(path)
        reader = private("operator.json", {"apiVersion":"v1","kind":"Config","clusters":clusters,
                     "contexts":[{"name":"role","context":{"cluster":clusters[0]["name"],"user":"role"}}],
                     "current-context":"role","users":[{"name":"role","user":{"token":token}}]})
        cert,key=root/"cert.pem",root/"key.pem"
        call(["openssl","req","-x509","-newkey","rsa:2048","-sha256","-nodes","-days","1",
              "-subj","/CN=localhost","-keyout",str(key),"-out",str(cert)])
        der=call(["openssl","x509","-in",str(cert),"-outform","DER"])
        routes=private("routes.json", {"routes":[{"node":"fixture-node","tlsName":"fixture-node.local",
                   "address":"127.0.0.1:28443","certificateSha256":hashlib.sha256(der).hexdigest()}],
                   "nodeCa":str(cert),"certificate":str(cert),"key":str(key)})
        cfg=private("service.json", {"operator-kubeconfig":reader, "private-routes.json":routes})
        command=[sys.executable,"-I",str(script),"--serve-from",str(folder),"--service-files",cfg]
        checked=json.loads(call(command+["--check-service"]))
        assert checked["service_configuration_verified"] and not checked["runtime_verified"]
        wrong=private("wrong.json", {"operator-kubeconfig":str(admin),"private-routes.json":routes})
        denied=subprocess.run([sys.executable,"-I",str(script),"--serve-from",str(folder),"--service-files",wrong,
                               "--check-service"],capture_output=True,timeout=15)
        assert denied.returncode and token.encode() not in denied.stdout+denied.stderr
        proc=subprocess.Popen(command,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        try:
            expected = (folder / "component" / "goldenhoop-kube-operator").resolve(strict=True)
            deadline = time.monotonic()+8
            while time.monotonic()<deadline:
                if proc.poll() is not None:
                    raise AssertionError("staged operator exited before starting")
                if Path(f"/proc/{proc.pid}/exe").resolve()==expected:
                    break
                time.sleep(.1)
            else:
                raise AssertionError("supervisor did not exec the verified operator")
            time.sleep(.4)
            assert proc.poll() is None
            proc.send_signal(signal.SIGTERM)
            assert proc.wait(timeout=10)==0
            return {"service_started":True,"clean_shutdown":True,"executable_and_scoped_identity_verified":True,
                    "admin_identity_refused":True,"runtime_probe":"not_run"}
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)
