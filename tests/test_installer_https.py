"""Installer-side checks for the private HTTPS gateway and the rendered bilingual menu."""
import importlib.util
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/"tests"))
import release_installer

spec = importlib.util.spec_from_file_location("https_access", ROOT/"packaging/installer/https_access.py")
access = importlib.util.module_from_spec(spec)
spec.loader.exec_module(access)


class Access(unittest.TestCase):
    def test_shared_ingress_keeps_no_federation_state(self):
        self.assertEqual(access.instances(["control:17893"]),[{"kind":"control","port":17893}])
        with self.assertRaises(ValueError):
            access.instances(["control:17893","desktop:17892"])
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory)
            (root/"access.json").write_text(json.dumps({"instances":access.instances(["control:17893"])}))
            unit=access.unit(root).decode()
            self.assertNotIn("GOLDENHOOP_DATABASE",unit)
            self.assertNotIn("StateDirectory",unit)

    def test_private_networks_only(self):
        for bad in ("0.0.0.0", "127.0.0.1", "::1", "169.254.1.1", "8.8.8.8", "10.1.1.1/8", "10.0.0.0/7"):
            with self.assertRaises(ValueError):
                access.private_network(bad)
        self.assertEqual(str(access.private_network("172.16.0.1")), "172.16.0.1/32")
        self.assertEqual(str(access.private_network("192.168.1.0/24")), "192.168.1.0/24")
        self.assertEqual(access.url("10.2.3.4:443"),"https://10.2.3.4")
        self.assertEqual(access.url("10.2.3.4:8443"),"https://10.2.3.4:8443")

    def test_fixed_roles_and_separate_login(self):
        for values in ([],["arbitrary:8080"],["desktop:22"],["cluster:17893","sandbox:17893"]):
            with self.assertRaises(ValueError):
                access.instances(values)
        services = ["desktop:17892","cluster:17893"]
        endpoints = access.instances(services)
        ids={17892:str(uuid4()),17893:str(uuid4())}
        def member(port,token):
            return dict(port=port,installation=ids[port],authorization=token,profiles=["local-firecracker"])
        with patch.object(access,"local_token",side_effect=lambda p:p.name*32), patch.object(access,"bind_member",side_effect=member):
            cfg=access.unified(endpoints,services,["a","b"],None)
            self.assertNotIn(cfg["auth"],["a"*32,"b"*32])
            self.assertEqual([(m["port"],m["authorization"][0]) for m in cfg["members"]],[(17893,"b"),(17892,"a")])
            with patch.object(access,"read_config",return_value={"unified":cfg}):
                self.assertEqual(access.unified(endpoints,services,["a","b"],True)["auth"],cfg["auth"])
                ids[17891]=str(uuid4())
                expanded=services+["sandbox:17891"]
                args=(access.instances(expanded),expanded,["a","b","c"],True)
                self.assertNotEqual(access.unified(*args)["auth"],cfg["auth"])
                self.assertEqual(access.unified(*args,retain_admin=True)["auth"],cfg["auth"])
                ids[17893]=str(uuid4())
                with self.assertRaises(ValueError):
                    access.unified(*args,retain_admin=True)
                self.assertNotEqual(access.unified(endpoints,services,["a","b"],True)["auth"],cfg["auth"])
            with self.assertRaises(ValueError):
                access.unified(endpoints,services,["a","a"],None)

    def test_catalog_is_pinned_to_owned_amd64_images(self):
        image="sha256:"+"1"*64
        def inspect(cmd, **kwargs):
            self.assertIn("unix:///var/run/docker.sock",cmd)
            value={"goldenhoop-env/python:1":f"linux/amd64 {image} environment-catalog",
                   "goldenhoop-env/nodejs:1":f"linux/arm64 {image} environment-catalog",
                   "goldenhoop-env/rust:1":f"linux/amd64 {image} other"}.get(cmd[-1],"")
            return subprocess.CompletedProcess(cmd,0 if value else 1,stdout=value)
        with patch.object(access.subprocess,"run",side_effect=inspect):
            self.assertEqual(access.catalog_images(),{"python":image})

    def test_kubernetes_node_and_identity_must_match(self):
        cluster=dict(installation_id=str(uuid4()),worker_ready=True,node="kvm1",
                     public_workload_probe={"cleanup":"complete"},runtime_handler="runsc-loopback",
                     agent="registry.test/base@sha256:"+"b"*64,
                     environments={"python":"registry.test/python@sha256:"+"a"*64})
        desktop=dict(node="kvm1",scope=dict(installation=str(uuid4()),eligibleNodes={"kvm1":str(uuid4())}))
        group=dict(members=[dict(installation=cluster["installation_id"],profiles=["kubernetes-gvisor"]),
                            dict(installation=desktop["scope"]["installation"],profiles=["local-firecracker"])])
        inventory=dict(cluster=cluster,desktop=desktop)
        access.cluster_mode(group,inventory)
        self.assertTrue(group["kubernetes_only"] and group["members"][1]["scheduled"])
        self.assertEqual(group["members"][0]["catalog"],cluster["environments"])
        desktop["node"]="foreign"
        with self.assertRaises(ValueError):
            access.cluster_mode(group,inventory)

    def test_extract_only_the_gateway(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for prefix in ("./bin","goldenhoop-desktop/bin"):
                source = root/"bundle.tar.gz"
                import io
                with tarfile.open(source,"w:gz") as tar:
                    for name in ["../unsafe",prefix+"/goldenhoopd"]:
                        member = tarfile.TarInfo(name)
                        member.size=4
                        tar.addfile(member,io.BytesIO(b"test"))
                with tempfile.TemporaryDirectory(dir=root) as target:
                    self.assertEqual(access.binary(source,Path(target)).read_bytes(),b"test")
                    self.assertFalse((root/"unsafe").exists())

    def test_no_key_or_token_in_service_unit(self):
        text=access.unit(Path("/opt/test")).decode()
        self.assertIn("DynamicUser=yes",text)
        self.assertIn("LoadCredential=tls.key:",text)
        self.assertIn("$"+"{CREDENTIALS_DIRECTORY}/access.json",text)
        self.assertNotIn("%d/",text)
        self.assertNotIn("Bearer",text)
        self.assertNotIn("API_TOKEN",text)

    @unittest.skipUnless(shutil.which("openssl") and sys.platform=="linux", "Linux openssl")
    def test_self_signed_leaf_is_ip_specific(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder)
            der=access.certificate(root,"192.168.3.12","new",None,None)
            self.assertGreater(len(der),200)
            self.assertEqual((root/"key.pem").stat().st_mode & 0o077,0)
            text=access.call("openssl","x509","-in",root/"cert.pem","-noout","-text")
            self.assertIn("CA:FALSE",text)
            self.assertIn("IP Address:192.168.3.12",text)
            with tempfile.TemporaryDirectory() as other, patch.object(access,"protected",side_effect=lambda p:p.stat()):
                with self.assertRaisesRegex(ValueError,"does not match"):
                    access.certificate(Path(other),"192.168.3.13","keep",None,root)

    def test_standalone_wizard_is_bilingual_and_embeds_the_frontend_helper(self):
        body=release_installer.render((ROOT/release_installer.TEMPLATE).read_bytes().replace(b"\r\n",b"\n"),
                                      "0.1.0-alpha.2", {"sample":"0"*64})
        self.assertEqual(body.count(b"def registered_images("),2)
        self.assertNotIn(b"@GOLDENHOOP_INSTALLER_HTTPS",body)
        self.assertIn(b"H LAN HTTPS and unified login",body)
        self.assertIn("H 局域网 HTTPS 与统一登录".encode(),body)
        self.assertIn(b"offer_online == yes && -t 0", body)
        if sys.platform=="linux":
            subprocess.run(["bash","-n"],input=body,check=True)

    def test_image_is_bound_to_installation(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(access,"protected"):
            root=Path(folder)
            token=root/"api-token"
            image="docker.io/library/demo@sha256:"+"a"*64
            config=dict(installation_id=str(uuid4()),token_file=str(token),agent=image)
            (root/"installed.json").write_text(json.dumps(config))
            service={"profiles":["kubernetes-gvisor"],"installation":config["installation_id"]}
            self.assertEqual(access.registered_images(service,token),{"kubernetes-gvisor":image})
            service["installation"]=str(uuid4())
            with self.assertRaises(ValueError):
                access.registered_images(service,token)
