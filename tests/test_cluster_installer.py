"""Exercise the installer's safety decisions with a recording Kubernetes command boundary."""
import os
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from uuid import uuid4


ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("cluster_install", ROOT / "packaging/installer/cluster.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
IMG = "registry.invalid/guard@sha256:" + "1"*64


class Cluster:
    def __init__(self):
        self.uid, self.instance, self.class_uid = (str(uuid4()) for _ in range(3))
        self.insecure, self.busy, self.username = False, False, "cluster-admin"
        self.objects, self.mutations = {}, []
        self.widen = False

    def scope(self, backend):
        s = dict(namespace="work", namespaceUid=self.uid)
        if backend == "firecracker":
            return dict(s, installation=self.instance, eligibleNodes={"node1":self.class_uid},
                        pool="pool", reservationImage=IMG)
        s.update(installationId=self.instance, runtimeClasses={"handler":self.class_uid})
        if backend == "gvisor":
            s.update(gvisorLoopback=dict(runtimeClass="handler",guardImage=IMG), agentImage=IMG)
        else:
            s["kataDetached"] = dict(runtimeClass="handler", guardImage=IMG, agent=dict(image=IMG,guestTaskLimit=128))
        return s

    def run(self, cmd, data=None):
        if Path(cmd[0]).name in ("operator", "goldenhoop-kube-operator"):
            assert cmd[1] == "installation-manifests"
            policy = {"kind":"NetworkPolicy","metadata":{"name":"goldenhoop-default-deny","namespace":"work"}}
            roles = [{"kind":"ClusterRole","metadata":{"name":"goldenhoop-"+base+"-"+self.instance.replace("-","")}}
                     for base in ("reservations","control", "vm-reader" if cmd[3]=="firecracker" else "node-reader")]
            if self.widen:
                policy["metadata"]["namespace"] = "other"
            return json.dumps({"apiVersion":"v1","kind":"List","items":[policy,*roles]}).encode()
        assert cmd[:6] == ["kubectl","--kubeconfig","config","--context","ctx","--request-timeout=45s"]
        args = cmd[6:]
        if args[:2] == ["config","view"]:
            obj = {"contexts":[{"name":"ctx"}],"clusters":[{"cluster":{"server":"https://cluster.invalid",
                                                                     "insecure-skip-tls-verify":self.insecure}}]}
        elif args[:2] == ["auth","whoami"]:
            obj = {"status":{"userInfo":{"username":self.username}}}
        elif args[:2] == ["get","namespace"]:
            obj = {"metadata":{"uid":self.uid,"name":"work","labels":{"pod-security.kubernetes.io/enforce":self.psa}}}
        elif args[:2] == ["get","node"]:
            obj = {"metadata":{"name":"node1", "uid":self.class_uid, "labels":{"kubernetes.io/os":"linux",
                              "kubernetes.io/arch":"amd64",module.POOL_LABEL:"pool"}}}
        elif args[:2] == ["get",module.WORKLOADS]:
            return b"pod/unrelated" if self.busy else b""
        elif args[0] == "get" and "-f" in args:
            obj = {"kind":"List","items":[self.objects[k] for item in json.loads(data)["items"]
                                          if (k:=module.key(item)) in self.objects]}
        elif args[0] == "create":
            obj = json.loads(data)
            k = module.key(obj)
            if k in self.objects:
                raise module.Refused("AlreadyExists")
            self.mutations.append(k)
            obj["metadata"]["uid"] = str(uuid4())
            self.objects[k] = obj
        else:
            raise AssertionError(args[0:3])
        return json.dumps(obj).encode()


class ClusterWizardTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.cluster = Cluster()

    def setup_backend(self, backend):
        self.cluster.psa = module.BACKENDS[backend][1]
        path = self.root / "scope.json"
        path.write_text(json.dumps(self.cluster.scope(backend)))
        wiz = module.Wizard(backend,"config","ctx","work","operator",self.cluster.run)
        return path, wiz

    def test_two_prepared_routes_keep_uids_and_selector_without_exposing_endpoints(self):
        path, wizard = self.setup_backend("gvisor")
        scope = json.loads(path.read_bytes())
        names = {"node-a":str(uuid4()), "node-b":str(uuid4())}
        selector = {"pool":"dev"}
        def get(kind, name):
            if kind == "node":
                return {"metadata":{"name":name,"uid":names[name]}}
            return {"metadata":{"uid":self.cluster.class_uid},"handler":"runsc-loopback",
                    "scheduling":{"nodeSelector":selector}}
        wizard.get = get
        routes = self.root / "routes.json"
        routes.write_bytes(module.canonical([{"node":name,"address":"private"} for name in names]))
        worker = {"routes":str(routes)}
        config = self.root / "worker.json"
        config.write_bytes(module.canonical(worker))
        spec = {"workerConfig":str(config)}
        reviewed = {"worker_configuration_sha256":module.digest(worker),"routes_sha256":module.file_digest(routes),
                    "authenticated_node_routes":2}
        selected = wizard.command_placement(scope,spec,reviewed)
        self.assertEqual(selected,{"nodes":names,"selector":selector})
        routes.write_bytes(b"[]")
        with self.assertRaises(module.Refused):
            wizard.command_placement(scope,spec,reviewed)

    def test_three_backends_plan_then_confirm_exact_objects_and_reapply(self):
        for backend in module.BACKENDS:
            with self.subTest(backend=backend), tempfile.TemporaryDirectory() as folder:
                self.cluster = Cluster()
                path,w = self.setup_backend(backend)
                plan,_ = w.plan(path)
                self.assertFalse(self.cluster.mutations)
                with self.assertRaises(module.Refused): w.apply("0"*64,path,Path(folder))
                self.assertFalse(self.cluster.mutations)
                r = w.apply(module.digest(plan),path,Path(folder))
                self.assertTrue(r["scope_verified"])
                self.assertFalse(r["runtime_verified"] or r["desktop_supported"])
                p,_ = w.plan(path)
                self.assertTrue(all(x["action"] == "keep" for x in p["actions"]))
                with tempfile.TemporaryDirectory() as again:
                    self.assertEqual(r["objects"],w.apply(module.digest(p),path,Path(again))["objects"])
                self.assertEqual(len(self.cluster.mutations), len(plan["actions"]))

    def test_drift_namespace_actor_and_racing_foreign_objects_do_not_write(self):
        path,w = self.setup_backend("kata")
        plan,man = w.plan(path)
        self.cluster.username = "different-admin"
        with self.assertRaisesRegex(module.Refused,"changed"): w.apply(module.digest(plan),path,self.root)
        self.cluster.username = "cluster-admin"
        self.cluster.objects[module.key(man["items"][0])] = {"kind":"NetworkPolicy","metadata":{
            "namespace":"work","name":"goldenhoop-default-deny","uid":str(uuid4())}}
        with self.assertRaisesRegex(module.Refused,"unowned"): w.apply(module.digest(plan),path,self.root)
        self.cluster.objects.clear()
        self.cluster.uid = str(uuid4())
        with self.assertRaisesRegex(module.Refused,"identity"): w.apply(module.digest(plan),path,self.root)
        self.assertFalse(self.cluster.mutations)

    def test_scope_secrets_extra_roles_insecure_tls_and_busy_namespace_refused(self):
        path,w = self.setup_backend("gvisor")
        scope = self.cluster.scope("gvisor")
        for invalid in (dict(scope,kataDetached={}), dict(scope,agentImage="latest"),
                        dict(scope,gvisorLoopback=dict(scope["gvisorLoopback"],credential="hidden"))):
            path.write_text(json.dumps(invalid))
            with self.assertRaises(module.Refused): w.plan(path)
        path.write_text(json.dumps(scope))
        for attr in ("insecure","busy","widen"):
            setattr(self.cluster,attr,True)
            with self.assertRaises(module.Refused): w.plan(path)
            setattr(self.cluster,attr,False)
        with self.assertRaises(module.Refused): module.Wizard("gvisor","config","ctx","default","operator",self.cluster.run)
        self.assertFalse(self.cluster.mutations)

    def test_role_contract_and_binding_survives_switches(self):
        bindir = self.root / "bin"
        bindir.mkdir()
        for binary in ("goldenhoop-kube-operator","goldenhoop-kube-node-route","goldenhoop-kube-firecracker-node"):
            (bindir / binary).write_bytes(b"fixture-program")
        op = bindir / "goldenhoop-kube-operator"
        for backend, role in (("gvisor","node"),("gvisor","operator"),("kata","node"),("kata","operator"),("firecracker","node")):
            with self.subTest(backend=backend, role=role), tempfile.TemporaryDirectory() as rd:
                self.cluster = Cluster()
                path,_ = self.setup_backend(backend)
                w = module.Wizard(backend,"config","ctx","work",op,self.cluster.run,role=role,
                                  node="node1" if role=="node" else None)
                plan,_ = w.plan(path)
                self.assertEqual(len(self.cluster.mutations),0)
                r = w.apply(module.digest(plan),path,Path(rd))
                self.assertTrue(r["component"]["staged_on_installer_host"])
                self.assertFalse(r["component"]["service_started"] or r["runtime_verified"])
                self.assertEqual(r["readiness"]["node_runtime_prepared"], "unverified")
                self.assertEqual(r["readiness"]["runtime_probe"], "not_run")
                objects = set(r["objects"])
                self.assertFalse(any("goldenhoop-control-" in o for o in objects))
                self.assertEqual(any("goldenhoop-default-deny" in o for o in objects), role=="operator")
                self.assertTrue(any("goldenhoop-instance-" in o for o in objects))
                self.assertEqual(plan["component"]["node_uid"],self.cluster.class_uid if role=="node" else None)
                self.assertEqual((Path(rd)/"component"/r["component"]["binary"]).read_bytes(),b"fixture-program")
                for cls, msg in ((("firecracker","operator",None),"no Pod operator"),(("kata","node",None),"explicit"),
                                 (("kata","scope","node1"),"explicit")):
                    with self.assertRaisesRegex(module.Refused,msg):
                        module.Wizard(cls[0],"config","ctx","work",op,self.cluster.run,role=cls[1],node=cls[2])
                if backend=="gvisor":
                    prev = list(self.cluster.mutations)
                    path,others = self.setup_backend("kata")
                    with self.assertRaisesRegex(module.Refused,"unowned|differs"):
                        others.plan(path)
                    self.assertEqual(self.cluster.mutations,prev)


if __name__ == "__main__":
    unittest.main()
