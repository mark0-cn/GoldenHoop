"""Service boundary tests, plus an opt-in PostgreSQL test using two isolated containers."""
import importlib.util
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time
import unittest
from unittest.mock import Mock, patch
from urllib.parse import quote
from uuid import uuid4

ROOT=Path(__file__).resolve().parents[1]
def module(name):
    spec=importlib.util.spec_from_file_location(name,ROOT/"packaging"/"installer"/(name+".py"))
    m=importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m

core,service=module("cluster"),module("cluster_service")


class ServiceChecks(unittest.TestCase):
    @unittest.skipUnless(os.name=="posix","Linux file ownership")
    def test_shared_control_pins_both_worker_roles_and_one_api(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory).resolve()
            ident=str(uuid4())
            digest="a"*64
            image="sha256:"+digest
            spec=dict(bind="127.0.0.1:17893",tokenFile="/private/login",metadataUrlFile="/private/pg",workerConfig="/private/worker")
            def put(name,content):
                p=root/name
                p.write_text(json.dumps(content))
                p.chmod(0o600)
                spec[name]=str(p)
            put("controlConfig",dict(installation=ident,images={"local-firecracker":image}))
            put("firecrackerConfig",dict(installation_id=ident,image=image,desktop_rootfs_sha256=digest))
            put("desktopPlacement",dict(scope=dict(installation=ident,eligibleNodes={"node":str(uuid4())}),node="node"))
            put("desktopAssets",{})
            plan={"backend":"gvisor","installation_id":ident}
            checked=service.shared_control(core,spec,plan)
            self.assertEqual(set(checked["control_files"]),service.SHARED_FILES)
            key = root/"service.key"
            key.write_bytes(secrets.token_bytes(32))
            key.chmod(0o600)
            spec["credentialKeyFile"]=str(key)
            checked=service.shared_control(core,spec,plan)
            self.assertIn("credentialKeyFile",checked["control_files"])
            api,worker=service.commands("goldenhoopd",spec)
            node=service.node_command("goldenhoopd",spec)
            self.assertEqual(api[api.index("--credential-key-file")+1],str(key))
            self.assertNotIn(str(key),worker+node)
            key.write_bytes(b"bad")
            with self.assertRaises(core.Refused):
                service.shared_control(core,spec,plan)
            key.write_bytes(secrets.token_bytes(32))
            self.assertIn("--control-config",api)
            qemu=dict(installation=ident,namespace="goldenhoop-qemu",namespace_uid=str(uuid4()),
                      api_server="https://127.0.0.1:6443",root=str(root))
            put("qemuConfig",qemu)
            plan["namespace"]="goldenhoop"
            present=service.shared_control(core,spec,plan)
            self.assertIn("qemuConfig",present["control_files"])
            put("qemuConfig",dict(qemu,namespace="goldenhoop"))
            with self.assertRaises(ValueError):
                service.shared_control(core,spec,plan)
            del spec["qemuConfig"]
            for child in (worker,node):
                self.assertEqual(child[:3],api[:3])
                self.assertIn("--shared-worker",child)
                self.assertNotIn("--token-file",child)
            self.assertIn("firecracker",node)
            self.assertIn("kubernetes",worker)
            put("firecrackerConfig",dict(installation_id=str(uuid4()),image=image,desktop_rootfs_sha256=digest))
            with self.assertRaises(ValueError):
                service.shared_control(core,spec,plan)
            del spec["desktopPlacement"]
            with self.assertRaises(ValueError):
                service.shared_control(core,spec,plan)

    def test_node_observer_is_scoped_to_the_reviewed_server(self):
        self.assertEqual(service.observer_environment(core,{},{}),{})
        spec={"clusterUid":str(uuid4()),"nodeObserverDir":"/private/node-observer"}
        plan={"server":"https://10.3.2.1:6443","namespace":"test"}
        with patch.object(core,"protected_file") as check:
            env=service.observer_environment(core,spec,plan)
            self.assertEqual(check.call_count,2)
            self.assertEqual(env["GOLDENHOOP_NODE_OBSERVER_URL"],plan["server"])
            self.assertEqual(env["GOLDENHOOP_NODE_OBSERVER_NAMESPACE"],"test")
            self.assertNotIn("token",str(env))
            for url in ("http://10.3.2.1","https://user@node","https://node/another","https://node/?x=1"):
                with self.assertRaises(ValueError):
                    service.observer_environment(core,spec,dict(plan,server=url))

    @unittest.skipUnless(os.name=="posix","the managed K3s host installer requires POSIX")
    def test_managed_observer_requires_original_boot_and_only_lists_nodes(self):
        bootstrap=module("cluster_bootstrap")
        machine=str(uuid4())
        target={"name":"this-node","uid":str(uuid4())}
        instance,cluster=str(uuid4()),str(uuid4())
        kube=Mock(base=["kubectl"])
        kube.identity.return_value={"cluster_uid":cluster}
        labels={"kubernetes.io/hostname":target["name"]}
        view={"metadata":{"uid":target["uid"],"labels":labels},"status":{"nodeInfo":{"bootID":machine}}}
        class_uid=str(uuid4())
        scope={"gvisorLoopback":{"runtimeClass":"managed"},"runtimeClasses":{"managed":class_uid}}
        runtime={"metadata":{"uid":class_uid},"scheduling":{"nodeSelector":dict(labels)}}
        kube.get.side_effect=lambda resource,name: runtime if resource=="runtimeclass" else view
        identity={"clusters":[{"cluster":{"certificate-authority-data":"Y2E="}}],
                  "users":[{"user":{"token":"scoped-observer"}}]}
        files={}
        folder=Path("/private/observer-test")
        def record(path,data):
            files[path.name]=data
        def install():
            return bootstrap.install_node_observer(kube,folder,"owner","work",instance,target)
        with patch.object(bootstrap,"private_root"), patch.object(bootstrap,"service_credentials"), \
             patch.object(bootstrap,"create",side_effect=lambda k,obj:obj) as create, \
             patch.object(bootstrap,"Kube") as scoped, patch.object(bootstrap,"read",side_effect=lambda path:scope if path==folder/"scope.json" else identity), \
             patch.object(bootstrap,"keep",side_effect=record), patch.object(Path,"read_text",return_value=machine):
            self.assertEqual(install(),{"nodeObserverDir":str(folder/"node-observer"),"clusterUid":cluster})
            self.assertEqual(files["local-node-uid"].decode().strip(),target["uid"])
            self.assertEqual(json.loads(files["command-routes.json"]),{target["name"]:{"uid":target["uid"],"selector":labels}})
            self.assertEqual(files["ca.crt"],b"ca")
            self.assertEqual(files["token"],b"scoped-observer\n")
            role=next(x.args[1] for x in create.call_args_list if x.args[1]["kind"]=="ClusterRole")
            self.assertEqual(role["rules"],[{"apiGroups":[""],"resources":["nodes"],"verbs":["list"]}])
            scoped.return_value.cmd.assert_called_once_with("get","--raw","/api/v1/nodes?limit=1")
            files.clear()
            view["status"]["nodeInfo"]["bootID"]=str(uuid4())
            with self.assertRaises(bootstrap.Refused):
                install()
            self.assertFalse(files)

    def test_only_loopback_and_verified_stores(self):
        self.assertEqual(service.address(core,"127.0.0.1:8088",local=True),("127.0.0.1",8088))
        for value in ("0.0.0.0:8080","10.1.2.3:8080","239.0.0.1:8080","[::]:8080"):
            with self.subTest(value=value),self.assertRaises(ValueError):service.address(core,value,local=True)
        for url in ("postgres://user@host/db?sslmode=require","postgres://user@host/db?sslmode=disable",
                    "postgres://user@host/db?options=unsafe&sslmode=verify-full"):
            with self.assertRaises(ValueError):service.database(core,url)
        self.assertEqual(service.database(core,"postgres://u@remote/db?sslmode=verify-full"),("remote",5432,"/db"))
        with self.assertRaises(ValueError):
            service.check_bucket(core,{"s3Endpoint":"http://10.0.0.1","s3Bucket":"bucket","s3Region":"test"},"unused","unused")

    def test_same_name_or_shared_metadata_resolves_real_schemas_not_names(self):
        plan={"installation_id":str(uuid4()),"backend":"gvisor","namespace_uid":str(uuid4())}
        a="postgres://service@127.0.0.1:5432/production?sslmode=disable"
        b=a.replace("5432","5433")
        queries=[]
        def query(c,url,stmt):
            queries.append((url,stmt))
            self.assertNotIn("current_database",stmt)
            if "has_table_privilege" in stmt:return "t"
            if service.BIND_KEY in stmt:return ""
            return plan["installation_id"]
        with patch.object(service,"sql",query):
            same=service.postgres(core,a,a,plan,"127.0.0.1:8989")
            remote=service.postgres(core,a,b,plan,"127.0.0.1:8989")
        self.assertEqual(same,remote)
        self.assertTrue(any(url==b and "allocation_gates" in stmt and "'UPDATE'" in stmt for url,stmt in queries))

    def test_approval_conflict_and_denied_or_uncertain_scoped_identity(self):
        binding="a"*64
        with patch.object(service,"sql",side_effect=["","b"*64]):
            with self.assertRaisesRegex(ValueError,"Another service"):service.bind(core,"unused",binding)
        def inspect(allow,error):
            who={"status":{"userInfo":{"username":"system:serviceaccount:app:goldenhoop-control-"+self.id.replace("-","")}}}
            seq=[{"clusters":[{"cluster":{"server":"https://127.0.0.1:444"}}]},who,
                 {"metadata":{"uid":self.uid,"labels":{"pod-security.kubernetes.io/enforce":"baseline"}}},
                 {"status":{"allowed":allow,"evaluationError":error}}]
            with patch.object(core,"invoke",side_effect=[json.dumps(v).encode() for v in seq]):
                service.kube(core,"private",{"namespace":"app","installation_id":self.id,"namespace_uid":self.uid,
                                            "pod_security_enforce":"baseline"},"control")
        self.id,self.uid=str(uuid4()),str(uuid4())
        for allowed,error in ((True,""),(False,"server unreachable")):
            with self.assertRaisesRegex(ValueError,"excessive permissions"):inspect(allowed,error)


@unittest.skipUnless(os.environ.get("GH_CLUSTER_INSTALLER_TEST_POSTGRES")=="1","opt-in two real isolated PostgreSQL servers")
class RealPostgres(unittest.TestCase):
    def test_prepared_layouts_and_binding(self):
        owner="gh-installer-pg-"+uuid4().hex[:12]
        servers=[]
        def docker(*args,data=None):
            return subprocess.check_output(["docker",*args],input=data,stderr=subprocess.DEVNULL,timeout=40).decode().strip()
        def execute(server,user,stmt):
            return docker("exec","-i",server,"psql","-XAtqw","-v","ON_ERROR_STOP=1","-U",user,"-d","postgres",data=stmt.encode())
        private={"POSTGRES_PASSWORD":secrets.token_urlsafe(32)}
        account_password=secrets.token_urlsafe(26)+"@:/"
        try:
            for i in range(2):
                name=owner+str(i)
                ident=subprocess.check_output(["docker","run","--pull","never","--rm","-d","--network","none",
                     "--name",name,"--label","goldenhoop.check="+owner,"--tmpfs","/var/lib/postgresql/data",
                     "-e","POSTGRES_PASSWORD","postgres:17-bookworm"],env={**os.environ,**private},timeout=45).decode().strip()
                servers.append(ident)
                until=time.monotonic()+30
                while subprocess.run(["docker","exec",ident,"pg_isready","-q","-h","127.0.0.1"],capture_output=True).returncode:
                    self.assertLess(time.monotonic(),until);time.sleep(.25)
            plan={"installation_id":str(uuid4()),"namespace_uid":str(uuid4()),"backend":"gvisor"}
            create_role="CREATE ROLE installer LOGIN PASSWORD '"+account_password+"'; "
            init=(create_role+"CREATE SCHEMA goldenhoop_control; "
                  "CREATE TABLE goldenhoop_control.meta (key text PRIMARY KEY,value text NOT NULL); "
                  "CREATE TABLE goldenhoop_control.metadata (singleton boolean, installation_id uuid); "
                  "INSERT INTO goldenhoop_control.metadata VALUES (true,'"+plan["installation_id"]+"'); "
                  "INSERT INTO goldenhoop_control.meta VALUES ('installation_id','"+plan["installation_id"]+"'); "
                  "GRANT USAGE ON SCHEMA goldenhoop_control TO installer; "
                  "GRANT SELECT ON goldenhoop_control.metadata TO installer; GRANT SELECT,INSERT ON goldenhoop_control.meta TO installer; ")
            journal=(ROOT/"crates/kubernetes/src/allocation-journal-v1.sql").read_text()
            for i,server in enumerate(servers):
                execute(server,"postgres",(init if i==0 else create_role)+journal+
                        " GRANT SELECT,INSERT,UPDATE ON goldenhoop_kube_allocations_v1,goldenhoop_kube_allocation_gates_v1 TO installer;")
            meta="postgres://installer:"+quote(account_password,safe="")+"@127.0.0.1:5432/postgres?sslmode=disable"
            second=meta.replace("5432","5433")
            real_sql,real_run=service.sql,subprocess.run
            def query(c,url,stmt):
                def exec_in_private_server(argv,*,env,**kwargs):
                    self.assertTrue(all(account_password not in arg for arg in argv))
                    selected=servers[int(env["PGPORT"])-5432]
                    pgvars=[v for k in env if k.startswith("PG") for v in ("-e",k)]
                    # psql reads the statement from stdin. Without -i Docker
                    # gives psql EOF, so a successful exit can hide an empty query.
                    return real_run(["docker","exec","-i",*pgvars,selected,*argv],env={**env,"PGPORT":"5432"},**kwargs)
                with patch.object(service.subprocess,"run",exec_in_private_server):
                    return real_sql(c,url,stmt)
            with patch.object(service,"sql",query):
                first=service.postgres(core,meta,meta,plan,"127.0.0.1:8181")
                self.assertEqual(first,service.postgres(core,meta,second,plan,"127.0.0.1:8181"))
                service.bind(core,meta,first[0])
                self.assertEqual(first,service.postgres(core,meta,meta,plan,"127.0.0.1:8181"))
                with self.assertRaisesRegex(ValueError,"already bound"):
                    service.postgres(core,meta,second,plan,"127.0.0.1:8282")
                execute(servers[1],"postgres","REVOKE UPDATE ON goldenhoop_kube_allocation_gates_v1 FROM installer;")
                with self.assertRaisesRegex(ValueError,"required table permissions"):
                    service.postgres(core,meta,second,plan,"127.0.0.1:8181")
        finally:
            for ident in servers:
                self.assertEqual(docker("inspect","--format",'{{index .Config.Labels "goldenhoop.check"}}',ident),owner)
                docker("rm","-f","-v",ident)
            self.assertFalse(docker("ps","-aq","--filter","label=goldenhoop.check="+owner))


if __name__=="__main__":
    unittest.main()
