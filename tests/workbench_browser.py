"""Interaction contract against the production console modules, with a scoped API fixture."""
from pathlib import Path
import base64
import json
import os
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect


def workbench_flows(browser, assets, origin, token, *, team_only=False):
    from team_browser import Team
    desktop_tool_flows(browser, assets, origin)
    reconnect_window(browser, assets, origin)
    instance, logical, physical = (str(uuid4()) for _ in range(3))
    page=browser.new_page(viewport={"width":1366,"height":925})
    page.set_default_timeout(6700)
    issues=[]
    page.on("pageerror", lambda error: issues.append(str(error)))
    flags={"admin":True,"state":"running"}
    pairid, principal=str(uuid4()),str(uuid4())
    saved_id,anchor,resumed,previous,current=(str(uuid4()) for _ in range(5))
    varmap={"NODE_ENV":"development"}
    settings={"name":"订单服务","environment":"python","variables":varmap,"network":"offline",
              "working_directory":"/workspace/project","memory_mib":2048,"cpu_millis":1000}
    res={"cpu_millis":1000,"memory_bytes":2**31,"pids":256}
    name="kubernetes-gvisor"
    expires="2099-01-01T00:00:00Z"
    box=dict(id=physical,profile=name,state="running",image="fixture",resources=res,expires_at=expires,metadata={},cleanup="pending")
    uploads=[]
    share_id=str(uuid4())
    encoded=base64.b64encode(b"print(123)").decode()
    templates=[{"name":key,"ready":True,"desktop":key=="python","hibernate":key=="base","online_resize":key!="base"}
               for key in ("base","python","nodejs","rust","ai-coding")]
    vm_id=str(uuid4())
    vm_ref="qemu-"+vm_id.replace("-","")
    other_vm=str(uuid4())
    team=Team(instance,principal,[vm_id,other_vm])
    demo=dict(name=vm_ref,title="Generic QEMU",profile="kubernetes-qemu-console",
              image=vm_ref+"@sha256:"+"3"*64,ready=True,qemu=True,desktop=True,managed=False,
              os="linux",machine=True,hibernate=False,online_resize=False)
    def answer(route):
        nonlocal encoded
        req=route.request
        path=urlsplit(req.url).path
        if path.startswith("/console/"):
            name=path[len("/console/"):]
            if name=="clients/manifest.json":
                assert "authorization" not in req.headers
                return route.fulfill(json={k:{"sha256":"b"*64,"bytes":1024} for k in ("windows-x86_64","linux-x86_64")})
            if name=="skills/goldenhoop/manifest.json":
                assert "authorization" not in req.headers
                return route.fulfill(json=dict(name="goldenhoop",schema_version=1,version="test",sha256="a"*64,files=[]))
            if name=="instances.json":
                return route.fulfill(json={"unified":True})
            if name=="app.css":
                return route.fulfill(content_type="text/css",body=b"\n".join((assets/f).read_bytes() for f in ("console.css","console_workbench.css","desktop_tools.css","console_flow.css")))
            file={"":"console.html","app.js":"console.js","provision.js":"desktop_provision.js",
                  "xterm.css":"vendor/xterm/xterm.css","xterm.mjs":"vendor/xterm/xterm.mjs","addon-fit.mjs":"vendor/xterm/addon-fit.mjs"}.get(name,"console_"+name)
            if file not in [str(p.relative_to(assets)).replace(os.sep,"/") for p in assets.rglob("*") if p.is_file()]:
                issues.append("missing "+name)
                return route.fulfill(status=404)
            mime={".css":"text/css",".html":"text/html"}.get(Path(file).suffix,"text/javascript")
            return route.fulfill(path=assets/file,content_type=mime+"; charset=utf-8")
        if path=="/desktop-assets/novnc/core/rfb.js":
            assert "authorization" not in req.headers
            return route.fulfill(content_type="text/javascript",body="""
            export default class FakeRFB extends EventTarget {
              constructor(el,url){
                super(); window.stream=this; window.starts=(window.starts||0)+1;
                const canvas=document.createElement("canvas"); el.append(canvas);
                setTimeout(()=>this.dispatchEvent(new Event("connect")),20);
              }
              focus(){}
              disconnect(){this.dispatchEvent(new Event("disconnect"))}
            }""")
        if path=="/v1/workspaces/"+physical+"/desktop/1/exchange":
            assert "authorization" not in req.headers
            assert req.post_data_json["ticket"]==str(flags["tickets"])*64
            return route.fulfill(status=204)
        if path=="/favicon.ico":
            return route.fulfill(status=404)
        if not req.url.startswith(origin) or req.headers.get("authorization")!="Bearer "+token:
            issues.append("unexpected destination or authorization")
            return route.abort()
        admin=flags["admin"]
        live=flags["state"]=="running"
        binding=dict(id=logical,sandbox_id=physical if live else None,name=settings["name"],
                     environment="python",desktop=False,generation=1,state=flags["state"],persistence="files")
        item=dict(binding=binding,settings=settings,settings_revision=flags.get("version",0),version=1,ready=live,expires_at=expires,workspace_mib=1024)
        responses={
            "/healthz":dict(version="test",shared_control=True,agent_pairing=1,qemu=1,kubernetes_only=True,dev_workspaces=True,
                             worker_ready=True,installation_id=instance,profiles_ready=["kubernetes-gvisor"],
                             instances=[dict(kind="control",installation_id=instance,port=17893,profiles=["kubernetes-gvisor"],
                                             images={"kubernetes-gvisor":"fixture"},catalog={"python":"fixture"})]),
            "/v1/capabilities":dict(schema_version=1,installation_id=instance,global_access=True,administrator=admin,permissions=["read","write","execute","network"] if admin else ["read"],
                                    runtimes=[dict(profile="kubernetes-gvisor",ready=True,available_slots=9)],
                                    environments=[dict(profile="kubernetes-gvisor",name="python")],
                                    actions=[dict(id="sandbox_create",authorized=admin,ready=admin)]),
            "/v1/profiles":[dict(id="kubernetes-gvisor",availability="available",capabilities=["commands","files","artifacts"],max_resources=res)],
            "/v1/quota":dict(used=dict(res,sandboxes=1),limits=dict(max_sandboxes=10,cpu_cores=10,memory_gib=19),
                             available=dict(sandboxes=9,cpu_millis=9000,memory_bytes=17*2**30)),
            "/v1/sandbox-presets":{"items":[],"can_publish":admin,"can_publish_team":admin},
            "/v1/sandbox-inventory":{"items":[item]},
            "/v1/sandboxes":{"items":[box] if live else []},
            "/v1/workspaces":{"items":[]},
            "/v1/disk-tasks":dict(enabled=True,items=[]),
            "/v1/qemu/images":dict(items=[],part_bytes=8*1024**2,max_bytes=24*1024**3,
                                    max_disk_bytes=40*1024**3,remaining_staging_bytes=22*1024**3,
                                    local_budget_bytes=70*1024**3,clones=True,upload_enabled=True,problem=None,
                                    windows_profile=flags.get("windows_profile","optimized")),
            "/v1/sandboxes/catalog":dict(allowlist=["example.org"],environments=templates+[demo],can_create=admin,can_network=admin),
            "/v1/dev-workspaces":dict(items=[],allowlist=[],source_groups={},can_edit=admin,can_network=admin,environments=[x["name"] for x in templates]),
            "/v1/sandboxes/"+physical+"/directories":[dict(kind="file",path="project/app.py",size=10)],
            "/v1/sandboxes/"+physical+"/preview":dict(kind="ports",ports=[8000,31809]),
            "/v1/sandboxes/"+physical+"/files":dict(data_base64=encoded),
            "/v1/jobs":{"items":[]},
            "/v1/artifacts":{"items":[]}
        }
        if path=="/v1/workspaces/"+physical+"/desktop":
            return route.fulfill(json=dict(workspace_id=physical,sandbox_id=physical,generation=flags.get("generation",1),transport="novnc"))
        if path=="/v1/workspaces/"+physical+"/desktop/1/tickets":
            flags["tickets"]=flags.get("tickets",0)+1
            return route.fulfill(json=dict(ticket=str(flags["tickets"])*64))
        if path=="/v1/sandboxes/"+logical+"/renew":
            assert req.post_data_json==dict(sandbox_id=physical,generation=1,expires_at=expires,seconds=3600)
            flags["renewed"]=True
            return route.fulfill(json=dict(id=logical,sandbox_id=physical,generation=1,expires_at="2099-01-01T01:00:00Z"))
        if flags.get("policy_checks"):
            responses["/healthz"]["resource_policy"]=1
            responses["/healthz"]["task_feed"]=1
            responses["/v1/workbench/tasks"]=dict(items=[
                dict(id=principal,kind="disk",state="attention",created_at=expires,updated_at=expires,
                     observation={"worker":anchor,"observed":1797787101},
                     disk=dict(id=principal,project=logical,action="prepare",phase="attention",name="桌面恢复演练",
                               bytes=2**30,created_at=expires,updated_at=expires,node="test-kvm",retries=2)),
                dict(id=pairid,kind="command",state="succeeded",job=dict(id=pairid,title="校验输入",phase="succeeded",
                     project="test",sandbox_id=physical,elapsed_ms=8,completed=1,runs=1,agent="test",attempts=[],updated_at=expires))
            ],next_cursor=None)
            responses["/v1/nodes"]={"enabled":False,"items":[]}
            if path=="/v1/resource-policy":
                assert admin
                state=flags.setdefault("capacity",dict(installation_id=instance,revision=2,policy=dict(global_={},users={},templates={}),
                    fresh=True,automatic=dict(cpu_millis=10000,memory_mib=19176,sandboxes=40,pids=10240,archive_mib=63000),
                    observation=dict(sampled_at=1797787010,nodes=1,storage_known=True,free_mib=1123467),
                    users=[dict(id=principal,email="dev@example.test",enabled=False)],
                    templates=[dict(id="python",name="python"),dict(id=vm_ref,name="Windows 10")],
                    reserved=dict(cpu_millis=1000,sandboxes=1,memory_mib=2048,pids=256),projects=dict(workspaces=2)))
                if "global_" in state["policy"]:
                    state["policy"]["global"]=state["policy"].pop("global_")
                if req.method=="PUT":
                    body=req.post_data_json
                    assert body["installation_id"]==instance and body["expected_revision"]==state["revision"]
                    state["revision"]+=1
                    state["policy"]=body["policy"]
                return route.fulfill(json=state)
            if path=="/v1/resource-policy/disabled/"+principal:
                return route.fulfill(json=dict(owner=principal,workspaces=[dict(id=logical,machine=True,archive_bytes=0,released=True,generation=3,version=1)],snapshots=[]))
            if path=="/v1/sandboxes/catalog":
                for t in templates:
                    t["capacity"]=dict(limits=dict(cpu_millis=10000,memory_mib=18000,workspace_mib=12288,ttl_seconds=3600,versions=5),fresh=True,
                        remaining=dict(cpu_millis=9000,memory_mib=16000,sandboxes=8,workspaces=4,batch=12,pids=2048),defaults=dict(cpu_millis=2000,memory_mib=2048,pids=256))
                responses[path]["max_archive_bytes"]=256*1024**2
        if flags.get("show_vm"):
            signals=dict(machine="running",display="verified",guest="unverified",observed_at="2026-01-01T00:00:00Z")
            current_vm=dict(binding,environment=vm_ref,name="图形测试",desktop=True,persistence="temporary",
                            sandbox_id=physical,desktop_workspace_id=physical,state="running",vm_status=signals)
            vm_policy=flags.setdefault("vm_network",dict(workspace_id=logical,sandbox_id=physical,
                generation=1,network="allowlist",revision=0,can_switch=True,web_attached=True,added=[],blocked=[]))
            responses["/v1/sandbox-inventory"]["items"]=[dict(item,vm=dict(demo,desktop_web=True),binding=current_vm,
                settings=dict(settings,network=vm_policy["network"]),ready=True)]
            if path=="/v1/dev-workspaces/"+logical+"/allowlist":
                if req.method=="PUT":
                    body=req.post_data_json
                    assert body["expected_revision"]==vm_policy["revision"] and vm_policy["network"]=="allowlist"
                    vm_policy.update(added=body["add"],revision=vm_policy["revision"]+1)
                return route.fulfill(json=vm_policy)
            if path=="/v1/dev-workspaces/"+logical+"/desktop-network":
                body=req.post_data_json
                assert req.method=="PUT" and body["generation"]==1 and body["sandbox_id"]==physical
                assert body["expected_revision"]==vm_policy["revision"]
                vm_policy.update(network=body["network"],revision=vm_policy["revision"]+1)
                return route.fulfill(json=vm_policy)
            responses["/v1/sandboxes"]["items"]=[dict(box,profile=demo["profile"],image=demo["image"])]
            responses["/v1/workspaces"]["items"]=[dict(workspace_id=physical,sandbox_id=physical,phase="active",generation=1)]
            responses["/v1/sandboxes/"+logical+"/binding"]=current_vm
        if flags.get("automatic_disk"):
            responses["/v1/qemu/images"].update(
                configured_limits={"upload_gib":None,"disk_gib":None,"staging_gib":None,"reserve_gib":16},
                max_bytes=2**53-2**30,max_disk_bytes=2**53-2**30,
                remaining_staging_bytes=2**53-2**30,local_budget_bytes=1024*2**30)
        if flags.get("review"):
            disk = dict(id=vm_id,phase="review",spec=dict(os="windows",format="qcow2",bus="sata",
                firmware="bios",managed=False,name="Test desktop",bytes=1024),received=1024,
                sha256="3"*64,created_at=expires,admin_only=flags.get("private",False))
            disk["image_version"]=flags.get("image_version")
            acl=flags.setdefault("policy",dict(sha256=disk["sha256"],revision=0,grants=[]))
            responses["/v1/qemu/images"].update(items=[disk],disk_tasks=True,assigned_users={vm_id:len(acl["grants"])})
            boot=flags.get("boot_defaults")
            responses["/v1/qemu/images"]["boot_defaults"]={vm_id:boot} if boot else {}
            preference=flags.get("net_default","offline")
            responses["/v1/qemu/images"].update(desktop_web=True,network_defaults={vm_id:preference})
            responses["/v1/sandboxes/catalog"]["environments"][-1]=dict(demo,os="windows",machine=False,
                disk_tasks=True,admin_only=True,can_snapshot=True,project_disk=True,hibernate=True,version_id=vm_id,image_version=disk["image_version"],
                boot_defaults=boot,network=True,desktop_web=True,network_default=preference,virtual_bytes=60*2**30)
            if path=="/v1/qemu/images/"+vm_id+"/boot-defaults":
                change=req.post_data_json
                assert req.method=="PUT" and change["sha256"]==disk["sha256"] and change["previous"]==boot
                assert change["network_change"]["previous"]==preference
                flags["net_default"]=change["network_change"]["next"]
                flags["boot_defaults"]=change["boot_defaults"]
                return route.fulfill(json=dict(id=vm_id,sha256=disk["sha256"],boot_defaults=flags["boot_defaults"],
                                                network_default=flags["net_default"]))
            if path=="/v1/qemu/images/"+vm_id+"/version":
                assert req.method=="PUT" and req.post_data_json=={"sha256":"3"*64,"image_version":"v4.0.1"}
                assert not flags.get("image_version")
                flags["image_version"]="v4.0.1"
                return route.fulfill(json=dict(disk,image_version="v4.0.1"))
            if path=="/v1/qemu/images/"+vm_id+"/access":
                if req.method=="PUT":
                    incoming=req.post_data_json
                    assert incoming["sha256"]==acl["sha256"] and incoming["revision"]==acl["revision"]
                    assert all(g["user_id"]==principal and g["can_use"] for g in incoming["grants"])
                    acl.update(grants=incoming["grants"],revision=acl["revision"]+1)
                return route.fulfill(json=dict(acl,users=[
                    dict(id=principal,email="dev@example.test",enabled=True,activated=True,role="developer"),
                    dict(id=pairid,email="read@example.test",enabled=True,activated=True,role="viewer")]))
            if path.startswith("/v1/disk-tasks/") and path.endswith("/cancel"):
                job=flags["copy"]
                assert req.method=="POST" and path=="/v1/disk-tasks/"+job["id"]+"/cancel"
                assert req.post_data_json==dict(project=logical,retries=0)
                flags["cancelled"]=True
                return route.fulfill(json=dict(job,phase="cancelling"))
            if path.startswith("/v1/disk-tasks/"):
                body=req.post_data_json
                assert req.method=="PUT" and body["image"]==vm_id
                flags["copy"]=dict(body,id=path.split("/")[-1],phase="copying",bytes=1024,project=logical,
                                   created_at=expires,result_id=logical)
                return route.fulfill(json=flags["copy"])
            if job:=flags.get("copy"):
                responses["/v1/disk-tasks"]["items"]=[job]
                responses["/v1/sandbox-inventory"]["items"]=[dict(item,
                   binding=dict(binding,name="Windows 配置",state="stopped",persistence="machine",
                                environment=vm_ref,desktop=True,sandbox_id=None,generation=1),
                   vm=dict(demo,version_id=vm_id,image_version=disk["image_version"],can_snapshot=True,can_use=True,restricted=True))]
            if path=="/v1/qemu/images/"+vm_id+"/admin-review":
                assert req.method=="POST" and req.post_data_json=={"sha256":"3"*64}
                flags["private"]=True
                return route.fulfill(json=dict(disk,admin_only=True))
        if path.startswith("/v1/qemu/images/"):
            issues.append("unexpected image upload")
            return route.abort()
        if path=="/v1/agent-grants" and req.method=="POST":
            body=req.post_data_json
            assert body["logical_id"]==logical and body["sandbox_id"]==physical and body["generation"]==1
            assert body["policy"]==dict(role="developer",save=True,auto_save=True,wake=True,network=False,delete=False,max_runs=0)
            flags["invite"]=dict(body,agent_id=principal,key_id=pairid,approved_at=None,last_seen=None,pair_until=expires,expires_at=expires)
            return route.fulfill(json=flags["invite"],status=201)
        if path=="/v1/agent-grants" and req.method=="GET":
            return route.fulfill(json={"items":[dict(grant=flags["invite"],code="40ce6cad2412",revoked=False)] if flags.get("invite") else []})
        if path=="/v1/agent-grants/"+pairid+"/approve":
            assert req.method=="POST" and req.post_data_json==dict(code="40ce6cad2412")
            flags["invite"]["approved_at"]=expires
            return route.fulfill(json=flags["invite"])
        if flags.get("flow"):
            responses["/healthz"]["workflow"]=1
            responses["/v1/artifacts"]={"items":[]}
            responses["/v1/snapshots"]={"items":[]}
            responses["/v1/sandbox-inventory"]["items"][0]["vm"].update(
                desktop_tools=True,can_snapshot=True,native_count=1,native_reserved_mib=2048)
            responses["/v1/workflow"]=dict(actor=instance,personal=instance,file_sharing=True,spaces=[
                dict(id=instance,name="",personal=True,role="owner"),
                dict(id=principal,name="兼容性验证",personal=False,role="editor")],
                links=[dict(workspace=logical,space=instance,collect=[])],
                chunk_bytes=4194304,max_file_bytes=268435456,bound=False,execute=True,write=True)
            responses["/v1/desktop-tools/"+physical]=dict(sandbox_id=physical,upload_limit=268435456,windows=True,
                can_snapshot=True,view=dict(upload=True,native=True,job=None,points=[
                    dict(name="安装前",id=pairid,bytes=720000000,created_at=1797930000)]))
            responses["/v1/desktop-tools/"+physical+"/files"]=dict(sandbox_id=physical,names=["中文 报告(1).txt","app.exe"])
            if flags.get("teams") and team.answer(route,path,responses):
                return
            if path=="/v1/workflow/"+instance+"/uploads/"+pairid+"/0":
                assert req.method=="PUT" and req.post_data_buffer==b"sample"
                return route.fulfill(status=204)
            if path.endswith("/share-recipients"):
                return route.fulfill(json=dict(items=[dict(id=principal,label="tester@example.test")]))
            if path.endswith("/shares"):
                return route.fulfill(json=dict(sent=flags.get("sent",[]),received=flags.get("received",[])))
            if path.startswith("/v1/workflow/"):
                body=req.post_data_json
                sid=path.rsplit("/",1)[-1]
                action=body["action"]
                files=flags.setdefault("files",[])
                if action=="storage_list":
                    return route.fulfill(json=dict(space=sid,items=files if sid==instance else [],next=None,
                          logical_bytes=6,stored_bytes=6,runs=flags.get("flow_runs",[]),plans=[],members=[]))
                assert req.headers.get("idempotency-key")
                if action=="file_share":
                    assert body["files"]==[pairid] and body["recipient"]==principal
                    flags["sent"]=[dict(files[0],peer="tester@example.test",id=share_id,created=1797930000000)]
                    return route.fulfill(json=dict(shares=[share_id],recipient=principal))
                if action=="share_revoke":
                    assert body["share"]==share_id
                    flags["sent"]=[]
                    return route.fulfill(json=dict(revoked=share_id))
                if action=="share_save":
                    assert body["share"]==share_id and body["path"]=="shared.txt"
                    flags["new_copy"]=True
                    return route.fulfill(json=dict(flags["received"][0],space=instance))
                if action=="storage_import":
                    assert body["path"]==body["save_as"]=="中文 报告(1).txt" and body["sandbox_id"]==physical
                    flags["saved_original"]=True
                    return route.fulfill(json=dict(id=pairid,path=body["path"],space=sid,sha256="a"*64))
                if action=="upload_start":
                    assert body["spec"]["path"]=="sample.txt" and body["spec"]["size"]==6
                    flags["checksum"]=body["spec"]["chunks"][0]
                    return route.fulfill(json=dict(upload=pairid,missing=[0]))
                if action=="upload_finish":
                    files.append(dict(id=pairid,path="sample.txt",kind="file",size=6,space=sid,
                                created_at=1797930000000,actor=instance,sha256=flags["checksum"],version="1"))
                    return route.fulfill(json=files[-1])
                if action=="storage_distribute":
                    assert body["plan"]["targets"]==[dict(kind="sandbox",sandbox_id=physical)]
                    assert body["plan"]["inputs"]==[pairid] and not body["plan"]["release_success"]
                    flags["flow_runs"]=[dict(id=logical,name="分发文件",counts={"delivered":1},mode="deliver",
                                  created_at=1797930000000,mine=True,total=1,terminal=True)]
                    return route.fulfill(json=dict(run=logical,queued=1))
                if action=="test_plan_create":
                    assert body["plan"]["mode"]=="manual"
                    assert len(body["plan"]["targets"])>0 and all(t["kind"]=="template" for t in body["plan"]["targets"])
                    flags["tested_flow"]=True
                    return route.fulfill(json=dict(plan_id=logical))
                if action=="test_run":
                    assert body["plan_id"]==logical
                    return route.fulfill(json=dict(run=logical))
        if flags.get("snapshots"):
            runtime="local-firecracker"
            responses["/v1/profiles"].append(dict(id=runtime,availability="available",capabilities=["memory_snapshot"],max_resources=res))
            responses["/v1/sandbox-inventory"]["items"].append(dict(item,binding=dict(binding,id=saved_id,
                desktop_workspace_id=anchor,name="桌面测试",sandbox_id=resumed,persistence="memory",environment="base",
                generation=2,state="hibernated",desktop=True)))
            # The ordinary graphical development sandbox must not be offered for hibernation.
            responses["/v1/workspaces"]["items"]=[
                dict(workspace_id=physical,sandbox_id=physical,phase="active",generation=1),
                dict(workspace_id=anchor,sandbox_id=resumed,phase="hibernated",generation=2)]
            responses["/v1/snapshots"]=dict(items=[
                dict(id=key,kind="memory_and_disk",source_sandbox_id=source,state="ready",cleanup="pending",created_at=expires)
                for key,source in [(previous,anchor),(current,resumed)]])
            responses["/v1/sandboxes/"+resumed+"/restoration"]=dict(snapshot_id=previous,operation=dict(state="succeeded"),
                sandbox=dict(id=resumed,cleanup="complete" if flags.get("collected") else "pending"))
            if req.method=="POST" and path=="/v1/sandboxes/"+saved_id+"/lifecycle":
                flags["action"]=req.post_data_json
                return route.fulfill(status=409,json={"message":"Sandbox generation changed. Refresh before acting"})
            if req.method not in ("GET","HEAD"):
                issues.append("unexpected snapshot change "+path)
                return route.abort()
        if req.method=="PUT" and path=="/v1/sandboxes/"+logical+"/variables":
            change=req.post_data_json
            assert change["sandbox_id"]==physical and change["expected_revision"]==0
            flags["version"]=1
            settings["variables"]=change["variables"]
            assert change["generation"]==1
            return route.fulfill(json=dict(settings_revision=1,id=logical,generation=1,sandbox_id=physical,variables=change["variables"],connections={}))
        if req.method=="PUT" and path=="/v1/sandboxes/"+physical+"/files":
            assert req.post_data_json["path"]=="project/app.py"
            encoded=req.post_data_json["data_base64"]
            return route.fulfill(json={"written":True})
        if req.method=="POST" and path=="/v1/sandboxes/launch":
            uploads.append(req.post_data_json)
            return route.fulfill(status=409,json={"message":"Sandbox name or launch key already in use"})
        if req.method=="POST" and path=="/v1/sandboxes/"+logical+"/lifecycle":
            assert req.post_data_json==dict(action="close",generation=1,sandbox_id=physical,discard_unsaved=False)
            flags["state"]="stopped"
            return route.fulfill(json=dict(binding,state="stopped",sandbox_id=None))
        if flags.get("quick"):
            responses["/healthz"]["current_inventory"]=1
            if path=="/v1/workflow" and flags.get("revoked"):
                responses[path]["spaces"].pop()
            if path=="/v1/sandboxes/catalog":
                images=responses[path]["environments"]
                base=images[-1]
                base.update(title="Windows 7 x86 · Office 2013",image_version="v4.0.1")
                if not flags.get("retired"):
                    images.append(dict(base,name="qemu-"+other_vm.replace("-",""),title="Windows 10 x64 · Office 2016",
                                       version_id=other_vm,image_version="v5.4.3"))
                images.append(dict(name="browser",ready=True,desktop=True,hibernate=False))
            if path=="/v1/sandbox-inventory" and flags.get("stale"):
                return route.fulfill(status=409,json={"message":"desktop sandbox is not accepting connections"})
            if path=="/v1/sandbox-inventory" and urlsplit(req.url).query=="view=current":
                assert admin
                flags["current_reads"]=flags.get("current_reads",0)+1
                responses["/v1/sandboxes"]["items"][0].update(created_at="2098-12-31T23:00:00Z")
                responses[path]["current"]={"sandboxes":responses["/v1/sandboxes"]["items"],
                                            "desktops":responses["/v1/workspaces"]["items"]}
                if flags.get("fleet"):
                    responses[path]["current"]["members"]=[dict(owner=principal,label="dev@example.test",binding=dict(
                        id=other_vm,name="成员的电脑",state="stopped",environment="python",desktop=False,persistence="files"))]
            if path in ("/v1/sandboxes","/v1/workspaces"):
                flags.setdefault("history_reads",set()).add(path)
                if path=="/v1/sandboxes":
                    responses[path]["items"].append(dict(box,id=saved_id,state="terminated",cleanup="complete",
                                                         metadata={"display_name":"已结束的会话"}))
        if path not in responses:
            issues.append(path)
            return route.fulfill(status=404)
        return route.fulfill(json=responses[path])
    page.route("**/*",answer)
    def btn(label):
        return page.get_by_role("button",name=label,exact=True)
    def connect():
        page.goto(origin+"console/")
        page.locator("#secret").fill(token)
        page.locator("#authenticate button").click()
        expect(page.locator("#heading")).to_have_text("沙箱")
        expect(page.locator(".sandbox-name")).to_have_count(1)
    def fits():
        for width in (1920,1366,1050,900,768,390,320):
            page.set_viewport_size({"width":width,"height":925})
            assert page.evaluate("document.documentElement.scrollWidth<=innerWidth"), (width,page.url)
        page.set_viewport_size({"width":1366,"height":925})
    try:
        if team_only:
            flags.update(flow=True,show_vm=True,review=True,private=True,state="running",teams=True)
            connect()
            team.check(page,fits)
            assert not issues, issues
            return
        flags["policy_checks"]=True
        connect()
        page.evaluate("location.hash='settings'")
        btn("管理资源策略").click()
        panel=page.locator("#panel")
        expect(panel.get_by_text("自动计算已启用",exact=True)).to_be_visible()
        inp=panel.locator("#limit-sandboxes")
        inp.fill("-2")
        expect(inp).to_have_attribute("aria-invalid","true")
        inp.fill("20")
        expect(inp).to_have_attribute("aria-invalid","false")
        for width in (1440,900,390,320):
            page.set_viewport_size(dict(width=width,height=866))
            assert panel.evaluate("p=>p.scrollWidth<=p.clientWidth"),width
            if os.getenv("GH_DISK_VIEWS"):
                page.screenshot(path=f".test-work/resource-{width}.png")
        page.set_viewport_size(dict(width=1366,height=925))
        scope_picker=panel.get_by_role("combobox",name="设置范围")
        object_picker=panel.get_by_role("combobox",name="选择对象")
        scope_picker.select_option("users")
        object_picker.select_option(principal)
        panel.locator("#limit-cpu_millis").fill("1.25")
        btn("查看并回收资源").click()
        expect(btn("删除工作区")).to_be_visible()
        page.go_back()
        expect(panel.locator("#limit-cpu_millis")).to_have_value("1.25")
        scope_picker.select_option("templates")
        object_picker.select_option(vm_ref)
        panel.locator("summary").filter(has_text="Windows 系统盘").click()
        panel.locator("#limit-working_disks").fill("3")
        scope_picker.select_option("global")
        expect(panel.locator("#limit-sandboxes")).to_have_value("20")
        btn("保存策略").click()
        expect(panel).not_to_be_visible()
        assert flags["capacity"]["policy"]=={"global":{"sandboxes":20},"users":{principal:{"cpu_millis":1250}},"templates":{vm_ref:{"working_disks":3}}}
        page.evaluate("location.hash='sandboxes'")
        page.locator("#create").click()
        panel.locator("summary").filter(has_text="资源与有效期").click()
        panel.get_by_label("内存（GiB）",exact=True).fill("10")
        panel.get_by_label("工作目录容量",exact=True).select_option("8192")
        expect(panel.get_by_label("单次有效期",exact=True)).to_have_value("3600")
        expect(panel.locator(".preview-plan")).to_contain_text("估计还能启动 1 台")
        btn("取消").click()
        expect(panel).not_to_be_visible()
        page.evaluate("location.hash='jobs'")
        expect(page.locator("#content")).to_contain_text("桌面恢复演练")
        expect(page.locator("#content")).to_contain_text("校验输入")
        btn("系统盘 1").click()
        expect(page.locator("#content")).not_to_contain_text("校验输入")
        btn("查看任务").click()
        expect(panel).to_contain_text("test-kvm")
        expect(btn("继续任务")).to_be_visible()
        page.go_back()
        expect(panel).not_to_be_visible()
        page.evaluate("location.hash='sandboxes'")
        expect(page.locator(".sandbox-name")).to_have_count(1)
        del flags["policy_checks"]
        for t in templates:t.pop("capacity",None)
        scope=page.evaluate("""async ([id,sid])=>{
          const {workspaceUI}=await import("./workbench.js");
          const binding={id,sandbox_id:sid,desktop_workspace_id:sid,generation:2,desktop:true,
            name:"Windows",environment:"qemu-test",persistence:"machine",state:"running"};
          let desk={workspace_id:sid,sandbox_id:sid,generation:1,transport:"novnc"};
          const workbench=workspaceUI({health:{shared_control:true,qemu:1},access:{personal:true,
              permissions:["read","write","execute"]},profiles:[],uuid:x=>x,environmentNames:{},
            request:async path=>path==="v1/disk-tasks"?{items:[]}:path.endsWith("inventory")?
              {items:[{binding,settings:{network:"offline"},vm:{title:"Windows",managed:false}}]}:
              path.endsWith("/desktop")?desk:{id:sid,resources:{}}});
          const view=async()=>((await workbench.inventory()).rows[0].desktop?.phase||"absent");
          const ok=await view();
          desk={...desk,sandbox_id:id};
          const mismatch=await view();
          desk={...desk,sandbox_id:sid,generation:0};
          return [ok,mismatch,await view()];
        }""",[logical,physical])
        assert scope==["active","absent","absent"],scope
        capacity=page.evaluate("""async id=>{
          const {liveCapacity}=await import("./inventory.js");
          const {skillView}=await import("./skill.js");
          const m={desktop_installation_id:id,desktop_limit:2,desktop_reserved:0,desktop_available:2,kvm_available:true,
            cpu_millis:1000,cpu_total_millis:12000,memory_used_bytes:2**30,memory_total_bytes:24*2**30};
          const n={metrics:m,ready:true,pressure_known:true,pressure:[],command_route:true,handlers:["runsc-loopback"],
            estimate:{cpu_millis:1000,memory_mib:1024,slots:11},capacity_tier:"high"};
          const q={installation_id:id,limits:{max_sandboxes:10,cpu_cores:10,memory_gib:19,max_pids:2560},used:{sandboxes:4},
            available:{sandboxes:6,cpu_millis:6000,memory_bytes:10*2**30,pids:1536}};
          const number=()=>liveCapacity({items:[n]},[q],6,true,true).querySelectorAll(".fact strong")[1].textContent;
          const cases=[number()];
          m.desktop_reserved=1;m.desktop_available=1;cases.push(number());
          q.available.sandboxes=0;cases.push(number());q.available.sandboxes=6;
          n.pressure=["MemoryPressure"];cases.push(number());n.pressure=[];
          m.desktop_installation_id="other";cases.push(number());m.desktop_installation_id=id;
          delete m.desktop_reserved;cases.push(number());
          const profiles=["local-firecracker","kubernetes-gvisor"].map(id=>({id,availability:"available"}));
          const report={schema_version:1,installation_id:id,global_access:true,actions:[],environments:[],
             runtimes:profiles.map(p=>({profile:p.id,ready:true,available_slots:6}))};
          const [,,area]=await skillView({profiles,health:{installation_id:id,shared_control:true},
             request:async()=>report,copyButton:()=>document.createElement("button"),environmentNames:{}});
          return [cases,area.innerText||area.textContent];
        }""",instance)
        assert capacity[0]==["2","1","0","0","暂无估算","暂无估算"],capacity[0]
        assert "共享配额按默认规格估算还可申请 6 个沙箱" in capacity[1]
        assert "云电脑配额剩余" not in capacity[1] and "命令沙箱配额剩余" not in capacity[1]
        expect(page.locator("#navigation a:visible")).to_have_count(6)
        fits()
        if os.getenv("GOLDENHOOP_WORKBENCH_SHOTS"):
            page.screenshot(path=".test-work/wb-home.png")
        page.locator("#create").click()
        panel=page.locator("#panel")
        expect(panel).to_be_visible()
        fits()
        panel.locator('[data-preset="desktop"]').click()
        assert panel.get_by_label("开启图形桌面",exact=False).is_checked()
        panel.locator('[data-preset="develop"]').click()
        env=panel.get_by_label("环境模板",exact=True)
        env.select_option(vm_ref)
        expect(panel.get_by_label("开启图形桌面",exact=False)).to_be_checked()
        expect(panel.get_by_label("联网方式",exact=True)).to_be_disabled()
        expect(panel.get_by_label("停止时",exact=True)).to_have_value("temporary")
        expect(panel.get_by_text("环境变量与凭据",exact=True)).to_be_hidden()
        panel.get_by_label("停止时",exact=True).select_option("machine")
        expect(panel).to_contain_text("继续占用存储")
        fits()
        env.select_option("rust")
        expect(panel.get_by_label("停止时",exact=True)).to_have_value("files")
        expect(panel.get_by_label("开启图形桌面",exact=False)).to_be_disabled()
        env.select_option("python")
        panel.get_by_label("开启图形桌面",exact=False).check()
        panel.get_by_label("联网方式",exact=True).select_option("allowlist")
        panel.get_by_label("额外允许的域名").fill("packages.example.org")
        panel.get_by_text("环境变量与凭据",exact=True).click()
        area=panel.get_by_label("环境变量",exact=True)
        area.fill("PRIVATE_KEY=private")
        panel.get_by_text("创建并进入桌面",exact=True).click()
        expect(panel).to_contain_text("含敏感配置")
        assert not uploads
        area.fill("MODE=debug")
        if os.getenv("GOLDENHOOP_WORKBENCH_SHOTS"):
            page.screenshot(path=".test-work/wb-launch.png")
        panel.get_by_text("创建并进入桌面",exact=True).click()
        expect(panel).to_be_hidden()
        expect(page.locator(".activity")).to_contain_text("同名沙箱")
        assert len(uploads)==1 and uploads[0]["variables"]=={"MODE":"debug"} and uploads[0]["desktop"]
        assert uploads[0]["allow_hosts"]==["packages.example.org"]
        page.locator("#operations").click()
        expect(panel).to_contain_text("未完成")
        page.keyboard.press("Escape")
        btn("文件").first.click()
        expect(page.locator(".file-tree")).to_contain_text("app.py")
        page.locator(".tree-leaf").first.click()
        text=page.locator(".file-edit textarea")
        expect(text).to_have_value("print(123)")
        text.fill("print(456)")
        btn("保存文件").click()
        expect(page.locator(".file-edit")).to_contain_text("已写入沙箱")
        assert base64.b64decode(encoded)==b"print(456)"
        if os.getenv("GOLDENHOOP_WORKBENCH_SHOTS"):
            page.screenshot(path=".test-work/wb-edit.png")
        fits()
        btn("环境变量").click()
        panel.locator("textarea").fill("NODE_ENV=test")
        btn("保存变量").click()
        expect(panel).to_be_hidden()
        assert varmap!=settings["variables"]=={"NODE_ENV":"test"}
        btn("连接 Agent").click()
        expect(panel).to_contain_text(logical)
        assert token not in panel.inner_text()
        expect(panel).to_contain_text(origin+"console/skills/goldenhoop/SKILL.md")
        role=panel.get_by_label("授权角色")
        role.select_option("viewer")
        expect(panel.get_by_text("允许保存项目版本")).to_be_hidden()
        role.select_option("developer")
        panel.get_by_text("允许唤醒及跟随此项目的新实例").click()
        page.evaluate("Object.defineProperty(navigator,'clipboard',{configurable:true,value:{writeText:async text=>window.copied=text}})")
        btn("生成配对提示").click()
        expect(panel).to_contain_text("40ce6cad2412")
        panel.get_by_label("本机系统").select_option("windows-x86_64")
        btn("复制配对提示").click()
        prompt=page.evaluate("window.copied")
        assert token not in prompt and pairid in prompt and logical in prompt
        assert "Get-FileHash" in prompt and "b"*64 in prompt and "agent setup --client codex" in prompt
        assert origin+"console/clients/windows-x86_64" in prompt
        fits()
        btn("确认配对").click()
        page.locator(".confirmation").get_by_text("核对一致并授权",exact=True).click()
        expect(panel).to_contain_text("授权成功")
        page.locator("#close").click()
        expect(panel).to_be_hidden()
        btn("保存并停止").click()
        expect(page.locator("#content")).to_contain_text("已停止")
        expect(page.locator(".sandbox-name")).to_have_count(1)
        flags["snapshots"]=True
        page.evaluate("location.hash='snapshots'")
        main=page.locator("#content")
        expect(main).to_contain_text("已用快照")
        expect(main).not_to_contain_text("云电脑")
        expect(main).to_contain_text("桌面测试")
        expect(btn("唤醒沙箱")).to_have_count(1)
        expect(btn("休眠并保存")).to_have_count(0)
        expect(btn("清理已用快照")).to_have_count(0)
        expect(main.locator(".snapshot-help a")).to_have_attribute("href","#sandboxes")
        flags["collected"]=True
        page.locator("#refresh").click()
        expect(btn("清理已用快照")).to_be_visible()
        fits()
        btn("清理已用快照").click()
        expect(page.locator(".confirmation")).to_contain_text(previous[:8])
        page.keyboard.press("Escape")
        expect(page.locator(".confirmation")).to_have_count(0)
        btn("唤醒沙箱").click()
        expect(page.locator(".activity")).to_contain_text("当前运行实例或设置已变化，请刷新后再操作。")
        assert flags.get("action")==dict(action="resume",generation=2,sandbox_id=resumed,discard_unsaved=False)
        flags["snapshots"]=False
        page.evaluate("location.hash='skill'")
        expect(main).to_contain_text("Agent 连接与授权")
        expect(main).to_contain_text("已授权，等待连接")
        main.get_by_label("本机系统").select_option("windows-x86_64")
        main.locator('select[name="更新检查频率"]:visible').select_option("12")
        btn("复制完整接入提示").click()
        prompt=page.evaluate("window.copied")
        assert token not in prompt and "--interval-hours 12" in prompt and "每 12 小时" in prompt
        assert "agent setup --client codex" in prompt and "--pair" not in prompt
        fits()
        page.evaluate("location.hash='images'")
        expect(main).to_contain_text("QEMU 系统镜像")
        expect(main).to_contain_text("Windows 加速已就绪")
        btn("导入系统盘").click()
        expect(panel.get_by_label("系统盘文件")).to_be_visible()
        expect(panel).to_contain_text("单文件上限 24.0 GiB")
        expect(panel).to_contain_text("虚拟磁盘上限 40.0 GiB")
        submit=panel.get_by_role("button",name="上传并验证")
        expect(submit).to_be_disabled()
        def select_disk(capacity,backing=False,filename="generic.qcow2"):
            header=bytearray(256*1024)
            header[0:4]=b"QFI\xfb"
            for at,value in [(4,3),(20,16),(36,1),(44,65536),(52,131072),(56,1),(100,112)]:
                header[at:at+4]=value.to_bytes(4,"big")
            header[24:32]=(capacity*2**30).to_bytes(8,"big")
            if backing:header[15]=1
            panel.get_by_label("系统盘文件").set_input_files(
                dict(name=filename,mimeType="application/octet-stream",buffer=bytes(header)))
        select_disk(80)
        expect(panel).to_contain_text("虚拟磁盘容量 80.0 GiB")
        expect(submit).to_be_disabled()
        select_disk(40,True)
        expect(panel).to_contain_text("差分镜像")
        expect(submit).to_be_disabled()
        select_disk(40)
        expect(submit).to_be_enabled()
        expect(panel).to_contain_text("QCOW2 · 文件 0.3 MiB · 虚拟磁盘 40.0 GiB")
        label=panel.locator('input[name="image_version"]')
        select_disk(40,filename="windows10_x64_office2003_behavior_v4.0.1.qcow2")
        expect(label).to_have_value("v4.0.1")
        select_disk(40,filename="Windows 10 Office 2013.qcow2")
        expect(label).to_have_value("")
        label.fill("v4.0.1-custom")
        select_disk(40,filename="sample_v4.0.4.qcow2")
        expect(label).to_have_value("v4.0.1-custom")
        label.fill("../v4")
        submit.click()
        expect(label).to_be_focused()
        label.clear()
        signals=page.evaluate("""async()=>{
          const {vmSignals}=await import('/console/desk.js');
          const create=(guest,machine='running',display='verified')=>({vm_status:{guest,display,machine}});
          const r={vm:true,state:'running',binding:create('unverified')};
          const node=vmSignals(r);
          const rows=[node.textContent];
          node.update(create('waiting','running','waiting'));rows.push(node.textContent);
          node.update(create('agent_ready'));rows.push(node.textContent);
          node.update(create('guest_agent_connected'));rows.push(node.textContent);
          node.update(null);rows.push(node.textContent);
          return [rows,node.getAttribute('role'),vmSignals({...r,vm:false})===null];
        }""")
        states,role,normal=signals
        assert role=="status" and normal
        assert "显示已验证" in states[0] and "系统未确认" in states[0] and "系统就绪" not in states[0]
        assert "等待客体服务" in states[1] and "等待显示" in states[1]
        assert "系统就绪" in states[2] and "可执行命令" in states[2]
        assert "系统服务已响应" in states[3] and "可执行命令" not in states[3]
        assert "系统未确认" in states[4] and "已验证" not in states[4]
        panel.get_by_label("操作系统",exact=True).select_option("linux")
        expect(panel.get_by_label("可用功能",exact=True)).to_be_disabled()
        expect(panel.locator("progress")).to_be_hidden()
        fits()
        page.locator("#close").click()
        page.evaluate("location.hash='templates'")
        expect(main.locator(".wb-template").filter(has_text="Generic QEMU")).to_be_visible()
        flags["automatic_disk"]=True
        page.evaluate("location.hash='images'")
        expect(main).to_contain_text("按可用空间分配")
        expect(main).not_to_contain_text("虚拟磁盘上限")
        btn("导入系统盘").click()
        for cap in [40,60,80,513]:
            select_disk(cap,filename="desktop_v4.0.4.qcow2")
            expect(submit).to_be_enabled()
            expect(panel).to_contain_text("虚拟磁盘 "+str(cap)+".0 GiB")
        select_disk(1024)
        expect(panel).to_contain_text("节点空间不足")
        expect(submit).to_be_disabled()
        fits()
        page.locator("#close").click()
        flags["review"]=True
        page.evaluate("location.hash='images'")
        page.locator("#refresh").click()
        expect(main).to_contain_text("版本未标注")
        btn("补录版本号").click()
        panel.locator('input[name="image_version"]').fill("v4.0.1")
        btn("保存版本号").click()
        expect(main).to_contain_text("镜像版本 v4.0.1")
        expect(btn("补录版本号")).to_have_count(0)
        page.evaluate("location.hash='templates'")
        expect(main.locator(".wb-template").filter(has_text="Generic QEMU")).to_contain_text("镜像版本 v4.0.1")
        page.evaluate("location.hash='images'")
        btn("仅管理员试用").click()
        page.locator("dialog.confirmation .confirm-action").click()
        expect(btn("创建试用桌面")).to_be_visible()
        expect(btn("发布给指定用户")).to_be_visible()
        expect(btn("取消导入")).to_have_count(0)
        assert flags["private"]
        btn("设置启动规格").click()
        expect(panel.locator("input[name=memory_gib]")).to_have_value("4")
        panel.locator("input[name=cores]").fill("1.5")
        btn("保存启动规格").click()
        expect(panel.locator("input[name=cores]")).to_be_focused()
        assert not flags.get("boot_defaults")
        panel.locator("input[name=cores]").fill("2")
        panel.locator("input[name=memory_gib]").fill("2")
        panel.get_by_label("默认联网方式",exact=True).select_option("allowlist")
        btn("保存启动规格").click()
        expect(main).to_contain_text("默认启动 · 2 核 · 2 GiB · 默认白名单")
        expect(main).to_contain_text("默认启动 · 2 核 · 2 GiB")
        assert flags["boot_defaults"]==dict(cpu_millis=2000,memory_mib=2048)
        btn("创建试用桌面").click()
        net=panel.get_by_label("联网方式",exact=True)
        expect(net).to_be_enabled()
        expect(net).to_have_value("allowlist")
        net.select_option("offline")
        expect(panel).to_contain_text("不接入网卡")
        net.select_option("allowlist")
        panel.get_by_label("额外允许的域名").fill("docs.example.org")
        expect(panel).to_contain_text("运行时可在「联网管理」增删")
        net.select_option("public")
        expect(panel.get_by_label("额外允许的域名")).not_to_be_visible()
        expect(panel).to_contain_text("禁止直连 IP 和内网")
        panel.get_by_role("button",name="创建并进入桌面",exact=True).click()
        expect(panel).not_to_be_visible()
        expect(page.get_by_role("status").filter(has_text="同名沙箱")).to_be_visible()
        assert uploads[-1]["network"]=="public" and "allow_hosts" not in uploads[-1]
        btn("创建试用桌面").click()
        expect(net).to_have_value("allowlist")
        ram=panel.get_by_label("内存（GiB）",exact=True)
        expect(ram).to_have_value("2")
        panel.locator("summary").filter(has_text="资源与有效期").click()
        ram.fill("3")
        panel.get_by_label("CPU 核数",exact=True).fill("1")
        expect(ram).to_have_value("3")
        expect(panel).to_contain_text("本次规格与镜像默认值不同")
        panel.get_by_label("环境模板",exact=True).select_option("python")
        panel.get_by_label("环境模板",exact=True).select_option(vm_ref)
        expect(net).to_have_value("allowlist")
        retention=panel.get_by_label("停止时",exact=True)
        expect(retention).to_have_value("temporary")
        retention.select_option("files")
        disk_size=panel.get_by_role("combobox",name="独立项目盘容量")
        expect(disk_size).to_have_value("16384")
        disk_size.select_option("4096")
        expect(panel).to_contain_text("保留 4 GiB 项目盘")
        retention.select_option("memory")
        expect(disk_size).not_to_be_visible()
        expect(panel).to_contain_text("唤醒后继续使用")
        expect(net).to_be_enabled()
        expect(panel.get_by_label("空闲后休眠")).not_to_be_visible()
        expect(retention).to_have_value("memory")
        fits()
        expect(ram).to_have_value("2")
        expect(panel.get_by_label("CPU 核数",exact=True)).to_have_value("2")
        panel.get_by_role("button",name="取消",exact=True).click()
        btn("发布给指定用户").click()
        expect(panel).to_contain_text("v4.0.1")
        edit=panel.locator("fieldset").filter(has_text="dev@example.test")
        read=panel.locator("fieldset").filter(has_text="read@example.test")
        expect(read.get_by_label("可以使用")).to_be_disabled()
        use=edit.get_by_label("可以使用")
        snapshots=edit.get_by_label("可以打快照")
        expect(snapshots).to_be_disabled()
        use.check()
        snapshots.check()
        use.uncheck()
        expect(snapshots).not_to_be_checked()
        expect(snapshots).to_be_disabled()
        use.check()
        snapshots.check()
        panel.get_by_label("查找账号").fill("dev@")
        expect(read).to_be_hidden()
        panel.get_by_label("查找账号").clear()
        fits()
        if os.getenv("GH_DISK_VIEWS"):
            panel.screenshot(path=".test-work/windows-roles.png")
        btn("保存授权").click()
        page.locator("dialog.confirmation .confirm-action").click()
        expect(btn("管理用户权限")).to_be_visible()
        assert flags["policy"]["grants"]==[dict(user_id=principal,can_use=True,can_snapshot=True)]
        expect(btn("向全部成员发布")).to_have_count(0)
        main.get_by_role("button",name="创建配置草稿",exact=True).click()
        expect(panel).to_contain_text("v4.0.1")
        expect(panel.get_by_label("停止时",exact=True)).to_have_value("machine")
        net.select_option("allowlist")
        panel.get_by_label("额外允许的域名").fill("docs.example.org, DOCS.example.org")
        expect(panel).to_contain_text("准备完成后")
        expect(panel.locator(".copy-warning")).to_contain_text("60.0 GiB")
        expect(panel.get_by_label("停止时",exact=True).locator("option:checked")).to_contain_text("全盘复制")
        panel.get_by_role("button",name="创建配置草稿",exact=True).click()
        expect(main).to_contain_text("正在复制磁盘")
        assert flags["copy"]["action"]=="prepare"
        btn("取消复制").click()
        page.locator(".confirmation").get_by_role("button",name="继续复制").click()
        assert not flags.get("cancelled")
        btn("取消复制").click()
        page.locator(".confirmation .confirm-action").click()
        expect(page.locator(".activity")).to_contain_text("取消请求已接收")
        assert flags["cancelled"]
        assert flags["copy"]["network"]=="allowlist" and flags["copy"]["allow_hosts"]==["docs.example.org"]
        assert flags["copy"]["cpu_millis"]==2000 and flags["copy"]["memory_mib"]==2048
        page.evaluate("location.hash='images'")
        btn("设置启动规格").click()
        panel.get_by_label("恢复系统默认规格").check()
        expect(panel.locator("input[name=memory_gib]")).to_be_disabled()
        btn("保存启动规格").click()
        expect(main).to_contain_text("使用系统默认规格")
        assert flags["boot_defaults"] is None
        assert flags["net_default"]=="offline"
        page.evaluate("location.hash='sandboxes'")
        expect(main).to_contain_text("正在复制磁盘")
        expect(btn("启动")).to_have_count(0)
        flags["copy"]["phase"]="ready"
        page.locator("#refresh").click()
        expect(btn("保存为新版本")).to_be_visible()
        btn("保存为新版本").click()
        expect(panel).to_contain_text("新版本默认仅管理员可用")
        panel.get_by_label("新版本名称").fill("Windows v2")
        expect(panel.locator('input[name="image_version"]')).to_have_value("")
        panel.locator('input[name="image_version"]').fill("v4.0.2")
        panel.get_by_role("button",name="保存为新版本",exact=True).click()
        expect(main).to_contain_text("Windows v2")
        assert flags["copy"]["action"]=="save_version"
        assert flags["copy"]["image_version"]=="v4.0.2"
        flags["review"]=False
        page.evaluate("location.hash='templates'")
        expect(main.locator(".wb-template").filter(has_text="Generic QEMU")).to_be_visible()
        flags["windows_profile"]="unavailable"
        page.evaluate("location.hash='images'")
        expect(main).to_contain_text("暂时只能导入 Linux 系统盘")
        btn("导入系统盘").click()
        expect(panel.get_by_label("操作系统",exact=True)).to_have_value("linux")
        expect(panel.get_by_label("操作系统",exact=True).locator("option[value=windows]:disabled")).to_have_count(1)
        expect(panel.get_by_label("可用功能",exact=True)).to_be_disabled()
        page.locator("#close").click()
        flags["windows_profile"]="optimized"
        page.evaluate("location.hash='templates'")
        tile=main.locator(".wb-template").filter(has_text="Generic QEMU")
        expect(tile).to_contain_text("仅桌面")
        expect(tile).to_contain_text("仅离线")
        tile.get_by_text("使用模板").click()
        expect(panel.get_by_label("联网方式",exact=True)).to_be_disabled()
        expect(panel.get_by_label("环境模板",exact=True)).to_have_value(vm_ref)
        expect(panel.get_by_label("停止时",exact=True)).to_have_value("temporary")
        page.locator("#close").click()
        flags["show_vm"]=True
        page.evaluate("location.hash='sandboxes'")
        live_vm=main.locator(".vm-state")
        expect(live_vm).to_contain_text("虚拟机运行中")
        expect(live_vm).to_contain_text("显示已验证")
        expect(live_vm).to_contain_text("系统未确认")
        expect(main.get_by_role("button",name="终端",exact=True)).to_have_count(0)
        fits()
        btn("更多 · 图形测试").click()
        expect(panel.locator(".vm-state")).to_contain_text("系统未确认")
        panel.get_by_role("button",name="联网管理",exact=True).click()
        mode=panel.get_by_label("桌面联网方式",exact=True)
        expect(mode).to_have_value("allowlist")
        panel.get_by_text("网页打不开时如何检查",exact=True).click()
        expect(panel).to_contain_text("network.goldenhoop.test")
        panel.get_by_label("添加域名",exact=True).fill("docs.example.org")
        btn("添加并生效").click()
        expect(panel).to_contain_text("已允许 docs.example.org")
        mode.select_option("offline")
        btn("应用联网方式").click()
        expect(panel).to_contain_text("当前离线")
        expect(panel.get_by_label("添加域名",exact=True)).to_be_hidden()
        assert flags["vm_network"]["network"]=="offline"
        mode.select_option("allowlist")
        btn("应用联网方式").click()
        expect(panel).to_contain_text("白名单联网")
        expect(panel).to_contain_text("docs.example.org")
        assert flags["vm_network"]["revision"]==3
        fits()
        page.locator("#close").click()
        flags["show_vm"]=False
        page.locator("#logout").click()
        flags["admin"]=False
        connect()
        expect(page.locator("#adminNav")).to_be_hidden()
        expect(page.locator("#create")).to_be_hidden()
        page.locator("#navigation a[href='#jobs']").click()
        expect(page.locator(".job-results")).to_contain_text("当前授权范围内还没有任务")
        expect(btn("＋ 新建任务")).to_have_count(0)
        expect(btn("批量执行")).to_have_count(0)
        flags["snapshots"]=True
        page.evaluate("location.hash='snapshots'")
        expect(page.locator("#content")).to_contain_text("已用快照")
        for name in ("唤醒沙箱","删除","清理已用快照","创建内存副本","休眠并保存"):
            expect(btn(name)).to_have_count(0)
        page.locator("#logout").click()
        flags.update(admin=True,flow=True,snapshots=False,show_vm=True,review=True,private=True,state="running",copy=None)
        connect()
        expect(page.locator("#workflowScope")).to_be_visible()
        expect(btn("文件")).to_be_visible()
        btn("文件").click()
        expect(panel).to_contain_text("自动选中")
        expect(panel).not_to_contain_text("null")
        expect(panel.get_by_text("任务名称")).to_have_count(0)
        btn("停止前保存").click()
        expect(panel.get_by_text("app.exe",exact=True)).to_be_visible()
        btn("存到项目").click()
        panel.get_by_text("中文 报告(1).txt",exact=True).click()
        expect(panel.get_by_text("项目内名称",exact=True)).not_to_be_visible()
        fits()
        btn("保存到项目（1）").click()
        expect(panel).not_to_be_visible()
        assert flags.get("saved_original")
        assert not page.url.endswith("#files")
        expect(page.locator(".activity")).to_contain_text("已保存并校验")
        page.locator("#navigation a[href='#files']").click()
        expect(btn("上传文件")).to_be_visible()
        page.locator(".flow-storage input[type=file]").set_input_files(
            {"name":"sample.txt","buffer":b"sample","mimeType":"text/plain"})
        expect(page.locator(".flow-results")).to_contain_text("sample.txt")
        btn("共享").click()
        panel.get_by_label("共享给",exact=True).select_option(principal)
        btn("确认共享").click()
        main.locator("[data-filter=sent]").click()
        expect(main.locator(".flow-results")).to_contain_text("tester@example.test")
        btn("撤销共享").click()
        page.locator(".confirmation .confirm-action").click()
        expect(main.locator(".flow-results")).not_to_contain_text("tester@example.test")
        flags["received"]=[dict(flags["files"][0],id=share_id,path="shared.txt",peer="dev@example.test",created=1797930000000)]
        page.locator("#refresh").click()
        main.locator("[data-filter=received]").click()
        expect(main.locator(".flow-results")).to_contain_text("shared.txt")
        btn("另存到我的文件").click()
        btn("另存").click()
        expect(main.locator(".flow-results")).to_contain_text("sample.txt")
        assert flags["new_copy"] and not flags["sent"]
        fits()
        page.locator("#workflowScope").select_option(principal)
        expect(page.locator(".flow-results")).not_to_contain_text("sample.txt")
        page.get_by_label("搜索项目文件",exact=True).fill("only-this-project")
        page.locator("#workflowScope").select_option(instance)
        expect(page.get_by_label("搜索项目文件",exact=True)).to_have_value("")
        btn("发送到沙箱").click()
        panel.get_by_text("图形测试",exact=True).click()
        btn("开始分发").click()
        expect(page.locator("#content")).to_contain_text("已送达")
        btn("创建测试任务").click()
        panel.get_by_text("sample.txt",exact=True).click()
        search=panel.get_by_label("筛选环境",exact=True)
        search.fill("Python")
        panel.get_by_role("button",name="全选筛选结果").click()
        search.fill("Rust")
        expect(panel.locator(".flow-picked")).to_contain_text("Python")
        panel.get_by_role("button",name="移除 Python").click()
        expect(panel.locator(".flow-picked")).to_be_hidden()
        search.fill("")
        panel.get_by_role("button",name="全选筛选结果").click()
        fits()
        btn("提交计划").click()
        expect(panel).to_be_hidden()
        assert flags["tested_flow"]
        page.locator("#navigation a[href='#files']").click()
        page.locator("#sections a[href='#snapshots']").click()
        expect(main).to_contain_text("个人磁盘快照")
        expect(main.locator(".gh-point")).to_contain_text("安装前")
        expect(main.get_by_role("button",name="创建快照")).to_be_visible()
        expect(main).to_contain_text("休眠与系统恢复点")
        fits()
        flags.update(quick=True,flow_runs=flags["flow_runs"]+[dict(id=pairid,name="等待桌面验收",counts={"manual":1,"passed":2},
                     mode="manual",created_at=1797920000000,mine=True,total=3,terminal=False)])
        flags["flow_runs"].append(dict(id=vm_id,name="同名上传",counts={"failed":1},mode="deliver",
            created_at=1797940000000,mine=True,total=1,terminal=True,failure_reason="Desktop file already exists"))
        page.evaluate("location.hash='test-runs'")
        main.locator(".failure-badge button").hover()
        expect(main.get_by_role("tooltip")).to_contain_text("公共桌面有同名文件")
        expect(main.get_by_role("tooltip")).to_be_visible()
        expect(main.locator(".task-results tbody tr").first).to_contain_text("等待桌面验收")
        main.locator('[data-filter="review"]').click()
        expect(main.locator(".run-progress")).to_contain_text("2 / 3")
        expect(main.locator("progress[data-tone=waiting]")).to_have_count(1)
        page.evaluate("location.hash='sandboxes'")
        expect(main.locator(".wb-list")).to_be_visible()
        assert flags.get("current_reads") and not flags.get("history_reads")
        page.set_viewport_size({"width":1024,"height":780})
        actions=main.locator(".wb-list .wb-quick").first
        assert actions.evaluate("e=>new Set([...e.children].map(b=>b.offsetTop)).size===1")
        page.set_viewport_size({"width":390,"height":820})
        compact=main.get_by_role("combobox",name="沙箱筛选")
        compact.select_option("history")
        expect(main.locator(".wb-list")).to_contain_text("已结束的会话")
        assert flags["history_reads"]=={"/v1/sandboxes","/v1/workspaces"}
        compact.select_option("current")
        expect(main.locator(".wb-list")).not_to_contain_text("已结束的会话")
        page.locator("#workflowScope").select_option(principal)
        expect(main.get_by_text("快速开始")).to_be_visible()
        expect(main.locator(".template-shortcut").first).to_be_visible()
        expect(main.locator(".wb-list")).to_have_count(0)
        expect(main.locator(".template-entry")).to_have_count(0)
        before=len(uploads)
        main.get_by_role("combobox",name="模板类型").select_option("windows")
        main.get_by_role("combobox",name="Windows 系统").select_option("Windows 7 x86")
        main.get_by_label("搜索模板",exact=True).fill("Win7 32位 2013")
        tile=main.locator(".template-shortcut")
        expect(tile).to_have_count(1)
        expect(tile).to_contain_text("v4.0.1")
        tile.click()
        env=panel.get_by_label("环境模板",exact=True)
        expect(env).to_have_value(vm_ref)
        panel.get_by_role("combobox",name="Windows 系统").select_option("Windows 10 x64")
        expect(env).to_have_value("qemu-"+other_vm.replace("-",""))
        expect(panel.locator(".preview-plan")).to_contain_text("v5.4.3")
        panel.get_by_text("搜索其他模板",exact=True).click()
        search=panel.get_by_label("筛选环境模板",exact=True)
        search.fill("Win10 64位 2016")
        search.press("Enter")
        expect(panel).to_be_visible()
        expect(env).to_have_value("qemu-"+other_vm.replace("-",""))
        fits()
        page.locator("#close").click()
        page.evaluate("location.hash='templates'")
        expect(main.locator(".template-entry").first).to_be_visible()
        main.locator('[data-filter="windows"]').click()
        main.get_by_label("搜索模板",exact=True).fill("v5.4.3")
        expect(main.locator(".template-entry")).to_have_count(1)
        expect(main.locator(".template-entry")).to_contain_text("v5.4.3")
        flags["retired"]=True
        main.locator(".template-entry").get_by_text("使用模板").click()
        expect(page.locator(".activity")).to_contain_text("所选模板已下线")
        assert len(uploads)==before
        # A remembered project is a hint, never authority to keep using it.
        scope_key="goldenhoop.console.project."+instance+"."+instance
        assert page.evaluate("k=>sessionStorage.getItem(k)",scope_key)==principal
        flags["revoked"]=True
        page.evaluate("location.hash='sandboxes'")
        expect(main.locator(".wb-list")).to_be_visible()
        expect(page.locator("#workflowScope")).to_have_value("")
        assert not page.evaluate("k=>sessionStorage.getItem(k)",scope_key)
        flags["fleet"]=True
        page.locator("#refresh").click()
        expect(main.locator(".wb-list")).to_contain_text("dev@example.test")
        main.get_by_label("使用人",exact=True).select_option(principal)
        expect(main.locator(".sandbox-name")).to_have_count(1)
        expect(main.locator(".sandbox-name")).to_have_text("成员的电脑")
        expect(main.locator(".wb-quick")).to_have_text("查看详情")
        fits()
        main.get_by_label("使用人",exact=True).select_option("")
        expect(main.locator(".sandbox-name")).to_have_count(2)
        main.locator(".sandbox-name").filter(has_text="图形测试").click()
        expect(main.locator(".term-state")).to_have_text("显示已连接")
        expect(main.locator(".remaining")).to_contain_text("剩余")
        btn("续期").click()
        panel.get_by_label("延长时间").select_option("3600")
        btn("确认续期").click()
        expect(panel).to_be_hidden()
        expect(main.locator(".remaining")).to_have_attribute("datetime","2099-01-01T01:00:00Z")
        assert flags["renewed"] and page.evaluate("starts")==1
        btn("切换为只读").click()
        page.evaluate("stream.disconnect()")
        expect(main.locator(".term-state")).to_contain_text("自动重连")
        expect(main.locator(".term-state")).to_have_text("显示已连接")
        assert flags["tickets"]==2 and page.evaluate("stream.viewOnly")
        flags["generation"]=2
        page.evaluate("stream.disconnect()")
        expect(main.locator(".term-state")).to_contain_text("已停止、更换")
        assert flags["tickets"]==2
        flags["stale"]=True
        page.evaluate("location.hash='files'")
        expect(main.locator(".flow-results")).to_contain_text("sample.txt")
        expect(main).to_contain_text("部分沙箱状态暂不可用")
        flags.update(teams=True, revoked=False, stale=False, fleet=False, retired=False)
        team.check(page,fits)
        assert token not in page.evaluate("JSON.stringify(history.state)+JSON.stringify(localStorage)+JSON.stringify(sessionStorage)")
        assert not issues, issues
    finally:
        page.close()


def reconnect_window(browser, assets, origin):
    """A console ticket can be renewed. A copied SDK link never reconnects by itself."""
    context=browser.new_context()
    base=origin+"v1/workspaces/"+str(uuid4())+"/desktop/1/"
    markup=(assets/"desktop_viewer.rs").read_text(encoding="utf-8").split('const HTML: &str = r#"',1)[1].split('"#;',1)[0]
    js="\n".join((assets/f).read_text(encoding="utf-8") for f in ("console_reconnect.js","desktop_viewer.js"))
    issues=[]
    received=[]
    def answer(route):
        req=route.request
        assert req.url.startswith(origin) and "authorization" not in req.headers
        if req.url==base+"viewer":return route.fulfill(content_type="text/html; charset=utf-8",body=markup)
        if req.url==base+"viewer.css":return route.fulfill(content_type="text/css",body="")
        if req.url==base+"viewer.js":return route.fulfill(content_type="text/javascript",body=js)
        if req.url==base+"recorder.js":return route.fulfill(content_type="text/javascript",path=assets/"recorder.js")
        if req.url==origin+"desktop-assets/novnc/core/rfb.js":
            return route.fulfill(content_type="text/javascript",body="""
              export default class FakeRFB extends EventTarget {
                constructor(host){super();window.current=this;host.append(document.createElement("canvas"));
                  setTimeout(()=>this.dispatchEvent(new Event("connect")),5)}
                disconnect(){this.dispatchEvent(new Event("disconnect"))}
                focus(){}
              }""")
        if req.url==base+"exchange":
            assert req.method=="POST"
            received.append(req.post_data_json["ticket"])
            return route.fulfill(status=204)
        if req.url==origin+"console/":return route.fulfill(content_type="text/html",body="<p>Parent</p>")
        if not req.url.endswith("/favicon.ico"):issues.append("unknown asset")
        return route.fulfill(status=404)
    context.route("**/*",answer)
    try:
        parent,viewer=context.new_page(),context.new_page()
        viewer.on("pageerror",lambda e:issues.append(type(e).__name__))
        reply=str(uuid4())
        parent.goto(origin+"console/")
        parent.evaluate("""id=>{
            const channel=window.channel=new BroadcastChannel('goldenhoop-login-'+id);
            window.requested=0;
            channel.onmessage=({data})=>{
                if(data.action!=='reconnect')return;
                requested++;
                channel.postMessage({key:'ignored',value:'c'.repeat(64)});
                channel.postMessage({key:data.key,value:requested===1?'b'.repeat(64):'inactive'});
            };
        }""",reply)
        viewer.goto(base+"viewer#ticket="+"a"*64+"&reply="+reply)
        status=viewer.locator("#status")
        expect(status).to_have_text("Connected")
        assert viewer.url==base+"viewer"
        viewer.locator("#inputMode").click()
        viewer.evaluate("current.disconnect()")
        expect(status).to_contain_text("自动重连")
        expect(status).to_have_text("Connected")
        assert received==["a"*64,"b"*64] and viewer.evaluate("current.viewOnly")
        assert viewer.url==base+"viewer"
        viewer.evaluate("current.disconnect()")
        expect(status).to_contain_text("已停止、更换")
        assert parent.evaluate("requested")==2
        viewer.goto("about:blank")
        viewer.goto(base+"viewer#ticket="+"d"*64)
        expect(status).to_have_text("Connected")
        viewer.evaluate("current.disconnect()")
        expect(status).to_contain_text("Disconnected")
        expect(viewer.locator("#reconnect")).to_be_hidden()
        assert len(received)==3 and not issues,issues
    finally:
        context.close()


def desktop_tool_flows(browser, assets, origin):
    """Exercise the real in-page tools and the credentials-free viewer bridge."""
    context = browser.new_context(viewport={"width": 390, "height": 780})
    errors = []
    base = origin.rstrip("/") + "/console/"

    def serve(route):
        name = route.request.url.removeprefix(base)
        if name == "desktop_tools.js":
            return route.fulfill(path=assets / "console_desktop_tools.js", content_type="text/javascript")
        if name == "tools.css":
            return route.fulfill(path=assets / "desktop_tools.css", content_type="text/css")
        if name in ("inline", "viewer"):
            return route.fulfill(
                content_type="text/html",
                body='<meta charset=utf-8><link rel="stylesheet" href="tools.css">'
                     '<div><button id="mode">接管操作</button></div>'
                     '<main style="height:260px" id="monitor"><canvas></canvas></main>',
            )
        if urlsplit(route.request.url).path != "/favicon.ico":
            errors.append("unexpected desktop destination")
        return route.abort()

    context.route("**/*", serve)
    try:
        parent, viewer = context.new_page(), context.new_page()
        for page, name in [(parent, "inline"), (viewer, "viewer")]:
            page.set_default_timeout(6000)
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(base + name)
        run, reply = str(uuid4()), str(uuid4())
        parent.evaluate("""async ([id, reply]) => {
          const tools = await import('./desktop_tools.js');
          let points=[],job=null,pending=0;
          window.actions=[]; window.writable=true;
          async function request(path, opt={}) {
            const base='v1/desktop-tools/'+id;
            if(path===base){
              const current=pending-->0?{...job,phase:'pending'}:job;
              return {sandbox_id:id,windows:true,can_snapshot:true,upload_limit:32,
                view:{points,job:current,native:true,upload:true}};
            }
            if(path===base+'/files' && opt.method==='PUT' && opt.desktopFile){
              const f=opt.body;
              actions.push([f.name,await f.text()]);
              return {name:f.name,bytes:f.size,result:'uploaded',sha256:'a'.repeat(64)};
            }
            if(path!==base+'/snapshots'||opt.method!=='POST')throw new Error();
            const a=opt.body;
            if(a.previous!==(job?.id||null))throw new Error();
            actions.push(a.operation);
            if(a.operation==='save')points=[{name:a.name,id:a.id,bytes:12345,created_at:1700000012}];
            if(a.operation==='delete')points=[];
            job={id:a.id,target:a.target||a.id,phase:'ready',operation:a.operation};
            pending=1;return job;
          }
          const signal=new AbortController().signal;
          tools.serveTools(reply,request,id,signal);
          tools.mountTools(document.querySelector('main'),document.querySelector('#mode'),
              tools.desktopClient(request,id),()=>window.writable);
        }""", [run, reply])
        viewer.evaluate("""async reply => {
          const tools=await import('./desktop_tools.js');
          tools.viewerTools(reply,document.querySelector('main'),document.querySelector('#mode'),()=>true);
        }""", reply)

        def drop(page, name):
            page.locator("canvas").evaluate("""(canvas,name)=>{
                const files=new DataTransfer();
                files.items.add(new File(['roundtrip'],name));
                for(const type of ['dragenter','dragover','drop']){
                    const ev=new DragEvent(type,{bubbles:true,cancelable:true,dataTransfer:files});
                    if(canvas.dispatchEvent(ev))throw new Error('drop default not prevented');
                }
            }""", name)

        parent.evaluate("window.writable=false")
        drop(parent, "deny.txt")
        expect(parent.locator(".gh-notice")).to_contain_text("接管操作")
        assert not parent.evaluate("actions")
        parent.evaluate("window.writable=true")
        drop(parent, "文档.txt")
        expect(parent.locator(".gh-notice")).to_contain_text("校验通过")
        drop(viewer, "other.txt")
        expect(viewer.locator(".gh-notice")).to_contain_text("校验通过")
        viewer.locator("input[type=file]").set_input_files(
            {"name": "too-large.txt", "mimeType": "text/plain", "buffer": b"a"*33})
        expect(viewer.locator(".gh-notice")).to_contain_text("超过单文件上限")
        viewer.get_by_role("button",name="原生快照").click()
        panel = viewer.get_by_role("dialog")
        expect(panel).to_contain_text("到期")
        panel.get_by_label("快照名称").fill("还原点 <demo>")
        panel.get_by_role("button",name="创建快照").click()
        expect(panel.get_by_role("button",name="创建快照")).to_be_disabled()
        expect(panel.get_by_role("status")).to_contain_text("已创建")
        expect(panel.locator("strong")).to_have_text("还原点 <demo>")
        assert panel.evaluate("el=>el.scrollWidth<=el.clientWidth")
        panel.get_by_role("button",name="恢复",exact=True).click()
        expect(panel).to_contain_text("会丢失")
        panel.get_by_role("button",name="取消").click()
        viewer.keyboard.press("Escape")
        expect(panel).not_to_be_visible()
        parent.get_by_role("button",name="原生快照").click()
        panel = parent.get_by_role("dialog")
        for verb, result in [("恢复","已原地恢复"), ("删除","已删除")]:
            panel.get_by_role("button",name=verb,exact=True).click()
            panel.get_by_role("button",name="确认"+verb).click()
            expect(panel.get_by_role("status")).to_contain_text(result)
        assert parent.evaluate("actions")==[["文档.txt","roundtrip"],["other.txt","roundtrip"],"save","restore","delete"]
        assert not errors, errors
    finally:
        context.close()


if __name__=="__main__":
    from playwright.sync_api import sync_playwright
    with sync_playwright() as pw:
        browser=pw.chromium.launch(channel="msedge",headless=True,args=["--no-proxy-server"])
        try:
            workbench_flows(browser,Path("crates/control/src/api"),"https://goldenhoop.example.test/","test-"+str(uuid4()))
        finally:
            browser.close()
    print("GoldenHoop workbench interaction checks passed")
