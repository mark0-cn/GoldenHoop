"""Drive the production portal in a desktop browser against a local HTTP fixture (no VM)."""
import argparse
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import platform
import secrets
import threading
from pathlib import Path
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright


def panel_navigation(page, server_url, token):
    """Walk the unified quota and creation flows using a disposable quota."""
    from urllib.parse import urlsplit

    deployment = str(uuid4())
    member = str(uuid4())
    image = "registry.test/python@sha256:"+"d"*64
    status = {"limits":dict(max_sandboxes=8,cpu_cores=8,memory_gib=16,max_pids=2048),
              "used":dict(sandboxes=0,cpu_millis=0,memory_bytes=0,pids=0),
              "available":dict(sandboxes=8,cpu_millis=8000,memory_bytes=16*2**30,pids=2048),
              "revision":1, "installation_id":member}
    saved = []
    created_jobs = []
    job_sandbox = str(uuid4())
    developer_id = str(uuid4())
    dev_enabled = False
    sizes = [1024]
    requests = []

    def serve(route):
        req = route.request
        path = urlsplit(req.url).path
        if path.startswith("/console/") or path == "/favicon.ico":
            return route.fallback()
        assert req.url.startswith(server_url) and req.headers.get("authorization")=="Bearer "+token
        if path=="/v1/dev-workspaces":
            w=dict(id=developer_id,ready=True,sandbox=job_sandbox,workspace_mib=sizes[-1],version=0,
                   settings=dict(name="live test",network="offline",environment="python",cpu_millis=1000,memory_mib=2048))
            return route.fulfill(json=dict(items=[w],environments=["python"],can_network=True,can_edit=True))
        if path==f"/v1/dev-workspaces/{developer_id}/resize" and req.method=="POST":
            value=req.post_data_json
            assert value["sandbox_id"]==job_sandbox and "confirm_restart" not in value
            requests.append(value.get("workspace_mib"))
            if requests[-1] is None and len(requests)>1:
                sizes.append(1536)
            return route.fulfill(json=dict(sandbox_id=job_sandbox,maximum_mib=2048,workspace_mib=sizes[-1],
                requested_mib=1536 if len(requests)>1 else 1024))
        if path==f"/v1/sandboxes/{job_sandbox}/jobs" and req.method=="POST":
            spec=req.post_data_json
            assert spec["command"]["argv"]==["/bin/sh","-lc","printf ready"]
            assert spec["runs"]==2 and spec["interval_seconds"]==60 and spec["approval"]
            assert req.headers.get("idempotency-key")
            job=dict(spec, id=str(uuid4()), sandbox_id=job_sandbox,phase="awaiting_approval",revision=1,
                completed=0,elapsed_ms=0,attempts=[],created_at="2026-12-01T00:00:00Z",updated_at="2026-12-01T00:00:00Z")
            created_jobs.append(job)
            return route.fulfill(status=202,json=job)
        if path=="/v1/jobs":
            return route.fulfill(json={"items":created_jobs, "next_cursor":None})
        if path=="/v1/sandbox-overview":
            return route.fulfill(json={"items":[dict(id=job_sandbox,profile="kubernetes-gvisor",state="running",expires_at="2099-12-01T00:00:00Z")]})
        if path in ("/v1/projects","/v1/volumes","/v1/artifacts"):
            return route.fulfill(json={"items":[],"next_cursor":None})
        if path=="/v1/quota" and req.method=="PUT":
            spec=req.post_data_json
            assert spec["installation_id"]==member and spec["expected_revision"]==status["revision"]
            saved.append(spec)
            if len(saved)==1:
                return route.fulfill(status=409,json={"message":"quota revision changed"})
            status["limits"]=spec["limits"]
            status["revision"]+=1
            return route.fulfill(json=status)
        assert req.method=="GET"
        if path=="/healthz":
            return route.fulfill(json={"version":"test","installation_id":deployment,
                "worker_ready":True,"kubernetes_only":True,"dev_workspaces":dev_enabled,
                "instances":[dict(kind="cluster",installation_id=member,port=17893,
                                  profiles=["kubernetes-gvisor"],catalog={"python":image},
                                  images={"kubernetes-gvisor":"registry.test/base@sha256:"+"a"*64})]})
        if path=="/v1/capabilities":
            return route.fulfill(json=dict(installation_id=deployment,schema_version=1,
              runtimes=[dict(ready=True,profile="kubernetes-gvisor")],
              environments=[dict(name="python",profile="kubernetes-gvisor")],
              actions=[dict(id=a,ready=True,authorized=True) for a in ("environment_create","sandbox_exec")]+
                      [dict(id="file_write",ready=False,authorized=False,reason="permission_denied")]))
        if path=="/v1/profiles":
            return route.fulfill(json=[dict(id="kubernetes-gvisor",availability="available",
                capabilities=["commands"],max_ttl_seconds=3600,
                max_resources=dict(cpu_millis=2000,memory_bytes=2**30,pids=256)),
                dict(id="local-firecracker",availability="available",capabilities=["memory_snapshot"])])
        if path=="/v1/nodes":
            return route.fulfill(json={"enabled":False,"items":[]})
        if path=="/v1/overview":
            return route.fulfill(json={"quota":dict(status,aggregate=True),"pools":[status],"observations":[{}],"recent":{"items":[],"active":0,"running":0,"pending":0,"attention":0}})
        if path in ("/v1/sandboxes","/v1/templates","/desktop/defaults.json"):
            return route.fulfill(json={"items":[]})
        raise AssertionError(path)
    page.route("**/*",serve)
    page.goto(server_url+"console/#overview")
    page.locator("#secret").fill(token)
    page.locator("#authenticate button").click()
    page.locator(".capacity button").click()
    heading=page.locator("#dialogTitle")
    back=page.locator("#panelBack")
    cancel=page.locator("#dialogBody .form-cancel")
    edit=page.locator("#dialogBody .capacity button")
    value=page.locator("#dialogBody input").first
    for exit_edit in (back.click, cancel.click, lambda:page.keyboard.press("Escape"), page.go_back):
        edit.click()
        expect(value).to_have_value("8")
        value.fill("7")
        assert token not in page.evaluate("JSON.stringify(history.state)")
        assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
        exit_edit()
        expect(heading).to_have_text("管理配额")
        expect(edit).to_be_focused()
        expect(back).to_be_hidden()
    assert not saved
    edit.click()
    value.fill("7")
    page.locator("#dialogBody .primary").click()
    expect(page.locator("#dialogError")).to_contain_text("配额已变更")
    expect(value).to_have_value("7")
    back.click()
    edit.click()
    value.fill("6")
    page.locator("#dialogBody .primary").click()
    expect(heading).to_have_text("管理配额")
    expect(edit).to_be_focused()
    edit.click()
    expect(value).to_have_value("6")
    assert len(saved)==2
    page.locator("#close").click()
    expect(page.locator("#panel")).to_be_hidden()
    page.locator(".all-sandboxes").click()
    page.locator(".return-to-list").click()
    expect(page.locator("#heading")).to_have_text("运行概览")
    page.evaluate("location.hash='templates'")
    details=page.locator('[data-recipe="python"] button').first
    details.click()
    page.get_by_text("自定义资源",exact=True).click()
    env=page.locator("#dialogBody select").first
    expect(env).to_have_value("python")
    env.select_option("desktop")
    page.locator("#dialogBody .primary").click()
    expect(heading).to_have_text("创建云电脑")
    page.go_back()
    expect(heading).to_have_text("创建沙箱")
    expect(env).to_have_value("desktop")
    cancel.click()
    expect(heading).to_contain_text("Python")
    page.keyboard.press("Escape")
    expect(details).to_be_focused()
    page.go_back()
    expect(page.locator("#heading")).to_have_text("运行概览")
    assert len(saved)==2
    def navigate(tab):
        link=page.locator(f'nav a[href="#{tab}"]')
        if not link.is_visible():
            page.locator("#navToggle").click()
        link.click()
    navigate("jobs")
    page.get_by_text("＋ 新建任务",exact=True).click()
    page.get_by_label("任务名称").fill("检查依赖")
    page.get_by_label("执行命令",exact=True).fill("printf ready")
    page.get_by_label("重复间隔").select_option("60")
    page.get_by_label("开始条件").select_option("review")
    page.get_by_text("提交任务",exact=True).click()
    expect(page.locator(".job-results")).to_contain_text("检查依赖")
    expect(page.locator(".job-results")).to_contain_text("等待审批")
    page.get_by_text("查看任务",exact=True).click()
    expect(heading).to_contain_text("检查依赖")
    page.keyboard.press("Escape")
    expect(page.locator("#panel")).to_be_hidden()
    page.evaluate("location.hash='projects'")
    expect(page.locator("#content")).to_contain_text("持久卷环境")
    navigate("files")
    expect(page.locator("#content")).to_contain_text("浏览文件")
    dev_enabled=True
    page.evaluate("location.hash='projects'")
    page.get_by_role("button",name="扩容",exact=True).click()
    page.get_by_label("扩容后的工作目录").select_option("1536")
    page.get_by_role("button",name="立即扩容",exact=True).click()
    expect(page.locator("#panel")).to_be_hidden()
    expect(page.locator(".dev-card")).to_contain_text("1.5 GiB")
    assert requests == [None,1536,None]
    assert len(created_jobs)==1


def inventory_flows(page, server_url, token):
    """Use a previous restore receipt and a live sleeping workspace on the same page."""
    from urllib.parse import urlsplit

    source,target,current,used,sleeping=(str(uuid4()) for _ in range(5))
    phase='hibernating'
    retired=dict(id=str(uuid4()),spec=dict(template=dict(profile="local-firecracker"),idle_replicas=2),
                 claimed=1,ready=0,collecting=1,starting=0,created_at="2026-01-01T00:00:00Z",retired_at="2026-01-01T00:02:00Z")
    def snapshot(snapshot_id,sandbox):
        return dict(id=snapshot_id,source_sandbox_id=sandbox,kind="memory_and_disk",state="ready",
                    cleanup="pending",created_at="2026-01-01T00:00:00Z")
    observed={"enabled":True,"server_version":"v1.36.7+k3s1","namespace":"workloads",
              "items":[dict(name="worker-a",ready=True,cordoned=False,cpu="1500m",memory="1048576Ki",
                            pod_limit="110",pressure=[],pressure_known=True,desktop_pool=True,handlers=["runsc-loopback"],
                            capacity_tier="medium",monitor_state="active",
                            metrics=dict(cpu_millis=500,cpu_total_millis=2000,memory_used_bytes=2**30,
                                         memory_total_bytes=2**31,disk_used_bytes=2**30,disk_total_bytes=4*2**30,
                                         kvm_available=True,source="host",sampled_at="2026-01-01T00:00:00Z"))]}
    def serve(route):
        req=route.request
        path=urlsplit(req.url).path
        if not path.startswith(("/v1/", "/i/")):
            return route.fallback()
        assert req.url.startswith(server_url) and req.headers.get("authorization")=="Bearer "+token
        assert req.method=="GET"
        if path=="/v1/api-keys":
            return route.fulfill(json={"items":[]})
        if path=="/v1/activity":
            return route.fulfill(json={"items":[dict(sequence=2,actor="api_key",action="read",phase="completed",timestamp="2026-01-01T00:00:00Z",http_status=200)],"next_before":None})
        if path=="/v1/snapshots":
            return route.fulfill(json={"items":[snapshot(used,source),snapshot(sleeping,current)]})
        if path=="/v1/workspaces":
            return route.fulfill(json={"items":[
                dict(workspace_id=source,sandbox_id=target,generation=2,phase="unavailable"),
                dict(workspace_id=current,sandbox_id=current,generation=1,phase=phase)]})
        if path==f"/v1/sandboxes/{target}/restoration":
            return route.fulfill(json={"snapshot_id":used,"operation":{"state":"succeeded"},
                                       "sandbox":{"id":target,"cleanup":"complete"}})
        if path=="/v1/nodes":
            return route.fulfill(json=observed)
        if path=="/v1/sandbox-pools":
            return route.fulfill(json={"items":[retired]})
        if path.endswith("/v1/sandbox-overview"):
            return route.fulfill(json=dict(items=[],active=0,running=0,pending=0,attention=0))
        if path=="/i/17893/v1/quota":
            return route.fulfill(json={"available":dict(cpu_millis=2000,memory_bytes=2**31,pids=512,sandboxes=2)})
        return route.fallback()

    page.route("**/*",serve)
    page.evaluate("location.hash='snapshots'")
    main=page.locator("#content")
    indicator=main.locator(".badge.in-progress")
    expect(indicator).to_have_text("保存中")
    for mode in ("no-preference","reduce"):
        page.emulate_media(reduced_motion=mode)
        # Check the rendered pseudo-element, including overrides from the OS motion preference.
        assert indicator.evaluate("""async el => {
            const before = () => getComputedStyle(el, '::before').transform;
            const initial = before();
            for (let i=0; i<5; ++i) {
                await new Promise(resolve => setTimeout(resolve, 80));
                if (before() !== initial) return true;
            }
            return false;
        }"""), mode
    page.emulate_media(reduced_motion="no-preference")
    phase="hibernated"
    # A pending operation refreshes without a manual click.
    expect(main.get_by_text("可恢复",exact=True)).to_be_visible(timeout=9000)
    expect(indicator).to_have_count(0)
    expect(main.get_by_role("button",name="恢复云电脑")).to_have_count(1)
    main.locator("details.workspace-history summary").click()
    restored=main.locator("details.workspace-history")
    expect(restored).to_contain_text("已恢复")
    expect(restored.get_by_role("button",name="恢复云电脑")).to_have_count(0)
    expect(main).not_to_contain_text("memory_and_disk")
    current_row=main.locator("tr").filter(has_text=current[:8])
    current_row.get_by_text("删除",exact=True).click()
    page.keyboard.press("Escape")
    expect(page.locator(".confirmation")).to_have_count(0)
    expect(current_row.get_by_text("恢复云电脑",exact=True)).to_be_visible()
    page.evaluate("location.hash='cluster'")
    expect(main).to_contain_text("v1.36.7+k3s1")
    expect(main).to_contain_text("1.5 核")
    expect(main).to_contain_text("1.0 GiB")
    expect(main).to_contain_text("worker-a")
    expect(main).to_contain_text("资源压力 正常")
    expect(main).to_contain_text("KVM 可用")
    expect(main.locator(".node-meter progress")).to_have_count(3)
    expect(main.locator(".node-meter").first).to_contain_text("25%")
    expect(main).not_to_contain_text(retired['id'][:8])
    main.get_by_text("查看节点",exact=True).click()
    expect(page.locator("#dialogTitle")).to_contain_text("worker-a")
    page.keyboard.press("Escape")
    expect(page.locator("#panel")).to_be_hidden()
    observed['items'][0].update(pressure_known=False,metrics=None,monitor_state="unavailable")
    page.locator("#refresh").click()
    expect(main).to_contain_text("资源压力 状态未知")
    expect(main).to_contain_text("监控数据暂不可用")
    expect(main).not_to_contain_text("KVM 可用")
    observed.update(enabled=False,items=[])
    page.locator("#refresh").click()
    expect(main).to_contain_text("尚未接入节点信息")
    expect(main).not_to_contain_text("worker-a")
    expect(main).to_contain_text("工作负载")
    page.evaluate("location.hash='pools'")
    expect(main.locator(".warm-pool")).to_contain_text("停用中")
    expect(main.get_by_role("button",name="停用",exact=True)).to_have_count(0)
    retired["collecting"]=0
    expect(main.locator(".warm-pool")).to_have_count(0,timeout=8500)
    expect(main.locator(".workspace-history summary")).to_contain_text("已停用")
    main.locator(".workspace-history summary").click()
    expect(main).to_contain_text("已释放")
    expect(main).to_contain_text("1 次")
    page.evaluate("location.hash='keys'")
    expect(main).to_contain_text("已签发的密钥")
    expect(main).not_to_contain_text("管理哪套服务的密钥")
    expect(main.locator(".key-issue")).to_contain_text("全部资源")
    page.evaluate("location.hash='audit'")
    expect(main).to_contain_text("已完成")
    expect(main).not_to_contain_text("查看哪套服务的记录")
    page.evaluate("location.hash='skill'")
    expect(main).to_contain_text("复制安装提示")
    expect(main.locator(".skill-items").first).to_contain_text("Python")
    expect(main.locator(".skill-item .good")).to_have_count(1)
    expect(main.locator(".skill-items").last).to_contain_text("权限不足")
    expect(main.get_by_text("下载完整技能包")).to_have_attribute("href",server_url+"console/skills/goldenhoop/bundle.tar")
    assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
    page.evaluate("Object.defineProperty(navigator,'clipboard',{configurable:true,value:{writeText:async(text)=>window.copied=text}})")
    main.get_by_text("复制安装提示",exact=True).click()
    text=page.evaluate("window.copied")
    assert server_url+"console/skills/goldenhoop/SKILL.md" in text and token not in text
    assert "24 小时" in text
    main.get_by_label("更新检查频率", exact=True).select_option("12")
    main.get_by_text("复制检查提示",exact=True).click()
    text=page.evaluate("window.copied")
    assert "12 小时" in text and token not in text
    main.get_by_text("复制常驻检查命令",exact=True).click()
    assert page.evaluate("window.copied") == "python -B scripts/updates.py --watch --interval-hours 12"
    page.evaluate("history.replaceState(null,'','/i/17893/console/?private=omit#skill')")
    page.locator("#refresh").click()
    expect(main.locator(".skill-prompt")).to_contain_text("/i/17893/console/skills/goldenhoop/SKILL.md")
    main.get_by_text("复制安装提示",exact=True).click()
    text=page.evaluate("window.copied")
    assert "private" not in text and "#skill" not in text and token not in text


def provision_asset(assets):
    """Mirror the common desktop asset served by both portal routes."""
    first_view = (assets / "desktop_first_view.sh").read_bytes()
    assert b"`" not in first_view and b"${" not in first_view
    return b"const firstView = String.raw`" + first_view + b"`;\n" + (assets / "desktop_provision.js").read_bytes()


def console_states(browser, assets, server_url, token):
    """Exercise the same Cloud desktops route on cluster, starting and ready instances."""
    from playwright.sync_api import expect
    from urllib.parse import urlsplit

    page = browser.new_page()
    files = {"": "console.html", "app.js": "console.js", "app.css": "console.css", "xterm.css":"vendor/xterm/xterm.css",
             "ui.js": "console_ui.js", "panels.js": "console_panels.js", "inventory.js": "console_inventory.js", "skill.js": "console_skill.js", "evaluation.js": "console_evaluation.js","jobs.js":"console_jobs.js","projects.js":"console_projects.js",
             "quota.js": "console_quota.js", "capacity.js": "console_capacity.js", "choices.js": "console_choices.js",
             "provision.js": "desktop_provision.js"}
    for module in ("workbench","navigation","launch","explorer","agent","operations","desk","reconnect","configs","source","disks","versions"):
        files[module+".js"]="console_"+module+".js"
    unexpected = []
    requests = []
    native = {"id": "local-firecracker", "availability": "available", "capabilities": ["memory_snapshot"]}
    instance = str(uuid4())
    selecting = False
    box_id, op = str(uuid4()), str(uuid4())
    digest = "sha256:"+"b"*64
    submissions = []

    def reply(route):
        req = route.request
        url = urlsplit(req.url)
        if selecting and url.path=="/i/17891/v1/sandboxes" and req.method=="POST":
            assert req.headers.get("authorization") == "Bearer " + token
            submissions.append(req.post_data_json)
            return route.fulfill(json={"sandbox":dict(req.post_data_json,id=box_id),
                                       "operation":{"id":op,"resource_id":box_id}})
        if not req.url.startswith(server_url) or req.method != "GET":
            unexpected.append((url.path, req.method))
            return route.abort()
        if url.path.startswith("/console/"):
            path = assets / files[url.path[len("/console/"):]]
            mime = {".js": "text/javascript", ".css": "text/css", ".html": "text/html"}[path.suffix]
            if path.name == "desktop_provision.js":
                return route.fulfill(body=provision_asset(assets), content_type=mime)
            if path.name == "console.css":
                return route.fulfill(body=path.read_bytes()+b"\n"+(assets/"console_workbench.css").read_bytes(),content_type=mime)
            return route.fulfill(path=path, content_type=mime + "; charset=utf-8")
        if url.path == "/favicon.ico":
            return route.fulfill(status=404)
        assert req.headers.get("authorization") == "Bearer " + token
        requests.append(url.path)
        if url.path == "/healthz":
            info={"version":"test", "installation_id":instance, "worker_ready":ready}
            if selecting:
                info["instances"]=[{"kind":"sandbox","port":17891,"installation_id":instance,
                                    "profiles":["local-gvisor"],"catalog":{"python":digest}}]
            return route.fulfill(json=info)
        if url.path == "/v1/capabilities":
            return route.fulfill(json={"schema_version":1,"installation_id":instance,"administrator":True,
                                       "global_access":True,"actions":[],"permissions":["read","write","execute"]})
        if url.path == "/v1/profiles":
            return route.fulfill(json=profiles)
        if selecting:
            if url.path == "/v1/templates":
                return route.fulfill(json={"items":[]})
            if url.path == "/v1/operations/"+op:
                return route.fulfill(json={"id":op,"resource_id":box_id,"state":"failed"})
            if url.path == "/i/17891/v1/sandboxes/"+box_id:
                return route.fulfill(json={"id":box_id,"state":"failed","cleanup":"complete"})
            if url.path in ("/v1/sandboxes","/v1/sandbox-overview"):
                return route.fulfill(json={"items":[dict(id=box_id, image="sha256:"+"c"*64,
                    profile="local-gvisor",state="running",cleanup="pending")]})
        if url.path in ("/v1/workspaces", "/v1/sandboxes","/v1/sandbox-overview"):
            return route.fulfill(json={"items":[]})
        if url.path == "/desktop/defaults.json":
            return route.fulfill(json={"image":"sha256:" + "a" * 64})
        unexpected.append((url.path, req.method))
        return route.abort()

    page.route("**/*", reply)
    try:
        for ready, profiles, expected in [
            (True, [{"id":"kubernetes-gvisor", "availability":"available", "capabilities":[]}], "17892/desktop/"),
            (False, [], "运行环境尚未就绪"),
            (True, [dict(native, capabilities=["commands"])], "休眠检查未通过"),
            (True, [native], "还没有云电脑"),
        ]:
            requests.clear()
            page.goto(server_url + "console/#workspaces")
            page.locator("#secret").fill(token)
            page.locator("#authenticate button").click()
            expect(page.locator("#content")).to_contain_text(expected)
            can_create = profiles == [native] and ready
            assert page.locator("#create").is_visible() == can_create
            assert ("/desktop/defaults.json" in requests) == can_create
            assert token not in page.locator("body").inner_text()
            assert not unexpected
            page.locator("#logout").click()

        selecting = True
        profiles = [dict(id="local-gvisor", availability="available", capabilities=["commands"],
                         max_resources=dict(cpu_millis=2000,memory_bytes=2**31,pids=512),max_ttl_seconds=3600)]
        page.goto(server_url+"console/#templates")
        page.locator("#secret").fill(token)
        page.locator("#authenticate button").click()
        expect(page.locator(".recipe-card")).to_have_count(8)
        expect(page.locator(".recipe-card .terminal-action")).to_have_count(1)
        for width in (2125,1110,390,320):
            page.set_viewport_size({"width":width,"height":960})
            assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
            row=page.locator(".image-row")
            height=row.bounding_box()["height"]
            row.locator("button").first.click()
            expect(page.locator("#dialogBody code")).to_contain_text("sha256:")
            assert row.bounding_box()["height"]==height
            page.keyboard.press("Escape")
        page.locator(".recipe-card .terminal-action").dblclick()
        expect(page.locator(".activity")).to_contain_text("已回收资源")
        assert len(submissions)==1
        assert submissions[0]["image"]==digest and submissions[0]["profile"]=="local-gvisor"
        page.evaluate("location.hash='sandboxes'")
        page.locator(".sandbox-actions [aria-haspopup]").click()
        page.locator("#dialogBody .danger").click()
        page.keyboard.press("Escape")
        expect(page.locator(".activity")).to_contain_text("已取消")
        expect(page.locator("#panel")).to_be_visible()
        page.locator("#dialogBody .danger").click()
        page.go_back()
        expect(page.locator(".confirmation")).to_have_count(0)
        expect(page.locator("#dialogTitle")).to_contain_text("沙箱操作")
        page.locator("#dialogBody").get_by_text("详情",exact=True).click()
        page.locator("#panelBack").click()
        expect(page.locator("#dialogTitle")).to_contain_text("沙箱操作")
        page.locator("#close").click()
        expect(page.locator("#panel")).to_be_hidden()
        # At 320 px the account controls live inside the collapsed menu.
        expect(page.locator("#logout")).to_be_hidden()
        page.locator("#navToggle").click()
        expect(page.locator("#logout")).to_be_visible()
        page.locator("#logout").click()
        panel_navigation(page,server_url,token)
        inventory_flows(page,server_url,token)
        assert not unexpected
    finally:
        page.close()


def exercise(channel):
    assets = Path(__file__).resolve().parents[1] / "crates/control/src/api"
    static = {"": ("html", "text/html; charset=utf-8"), "app.js": ("js", "application/javascript"),
              "app.css": ("css", "text/css")}
    image = "sha256:" + "1" * 64
    sid, op, eid = (str(uuid4()) for _ in range(3))
    token, ticket = secrets.token_hex(32), secrets.token_hex(32)
    binding = {"workspace_id": sid, "sandbox_id": sid, "generation": 1, "phase": "active"}
    keys, commands = [], []
    faults = []
    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass
        def reply(self, body, code=200, mime="application/json"):
            if not isinstance(body, bytes):
                body = json.dumps(body).encode()
            self.send_response(code)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        def do_GET(self):
            f = self.path.removeprefix("/desktop/")
            if self.path == "/desktop/provision.js":
                return self.reply(provision_asset(assets), mime="application/javascript")
            if self.path.startswith("/desktop/") and f in static:
                ext, mime = static[f]
                return self.reply((assets / ("desktop_portal." + ext)).read_bytes(), mime=mime)
            if self.path == "/favicon.ico":
                return self.reply(b"", 404)
            self.serve(False)
        def do_POST(self):
            self.serve(True)
        def serve(self, post):
            if self.headers.get("Authorization") != "Bearer " + token:
                return self.reply({"code":"unauthorized"}, 401)
            opts = json.loads(self.rfile.read(int(self.headers.get("Content-Length",0))) or b"{}")
            if self.path == "/desktop/defaults.json" and not post:
                return self.reply({"image":image})
            if self.path == "/v1/sandboxes" and post:
                keys.append(self.headers["Idempotency-Key"])
                if len(keys) == 1:  # outcome uncertain; reuse the exact key
                    return self.reply({"code":"backend_unavailable"}, 503)
                assert opts["profile"] == "local-firecracker" and opts["image"] == image
                return self.reply({"sandbox":{"id":sid,**opts},"operation":{"id":op,"resource_id":sid}})
            if self.path == "/v1/operations/" + op and not post:
                return self.reply({"id":op,"resource_id":sid,"state":"succeeded"})
            if self.path == f"/v1/sandboxes/{sid}/commands" and post:
                commands.append(self.headers["Idempotency-Key"])
                assert opts["argv"] == ["/usr/local/bin/goldenhoop-desktop","serve"]
                return self.reply({"id":eid,"sandbox_id":sid})
            if self.path == f"/v1/executions/{eid}" and not post:
                return self.reply({"id":eid,"sandbox_id":sid,"state":"running"})
            if self.path == f"/v1/sandboxes/{sid}/desktop" and post:
                return self.reply({**binding,"transport":"novnc"})
            path = f"/v1/workspaces/{sid}/desktop"
            if self.path == path+"-state" and not post:
                if not commands:
                    return self.reply({"code":"not_found"}, 404)
                return self.reply(binding)
            if self.path == path and not post:
                return self.reply({**binding,"transport":"novnc"})
            if post:
                root = path + "/" + str(binding["generation"])
                if self.path == root + "/tickets":
                    return self.reply({"ticket":ticket})
                if self.path == root + "/hibernate" and binding["phase"] == "active":
                    binding["phase"] = "hibernated"
                    return self.reply(binding)
                if self.path == root + "/resume" and binding["phase"] == "hibernated":
                    binding.update(sandbox_id=str(uuid4()), generation=binding["generation"]+1, phase="active")
                    return self.reply(binding)
            faults.append(self.path)
            return self.reply({"code":"not_found"}, 404)
    with ThreadingHTTPServer(("127.0.0.1",0),Fixture) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with sync_playwright() as p:
                browser = p.chromium.launch(channel=channel)
                try:
                    page = browser.new_page()
                    url = f"http://127.0.0.1:{server.server_port}/desktop/"
                    console_states(browser, assets, url.removesuffix("desktop/"), token)
                    from workbench_browser import workbench_flows
                    from console_access_browser import access_flows
                    access_flows(browser, assets)
                    workbench_flows(browser, assets, url.removesuffix("desktop/"), token)
                    page.goto(url)
                    status = page.locator("#status")
                    page.locator("#token").fill(token)
                    page.locator("#create").click()
                    expect(status).to_contain_text("HTTP 503")
                    page.locator("#create").click()
                    expect(status).to_contain_text("第 1 代")
                    assert keys[0] == keys[1] and len(keys) == 2 and commands == ["desktop-start-"+sid]
                    for generation in (1, 2):
                        page.locator("#connect").click()
                        expect(page.locator("#viewer")).to_have_attribute("href",
                            f"{url.removesuffix('desktop/')}v1/workspaces/{sid}/desktop/{generation}/viewer#ticket={ticket}")
                        page.locator("#hibernate").click()
                        expect(status).to_contain_text("已休眠")
                        expect(page.locator("#viewer")).to_be_hidden()
                        page.locator("#resume").click()
                        expect(status).to_contain_text(f"第 {generation+1} 代")
                    page.reload()
                    expect(page.locator("#token")).to_have_value("")
                    expect(page.locator("#workspace")).to_have_value(sid)
                    persisted = page.evaluate("JSON.stringify([localStorage, sessionStorage])")
                    assert token not in persisted and ticket not in persisted and not faults
                    return dict(result="passed", server="loopback HTTP fixture; no KVM", os=platform.system(),
                                browser=channel, version=browser.version, cycles=2, generation=3,
                                retry_reused_key=True, credential_persisted=False,
                                sha256={ext: hashlib.sha256((assets/("desktop_portal."+ext)).read_bytes()).hexdigest()
                                        for ext,_ in static.values()})
                finally:
                    browser.close()
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--channel", default="msedge")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    result = json.dumps(exercise(args.channel), indent=2)
    if args.output:
        with args.output.open("x", encoding="utf-8") as f:
            f.write(result+"\n")
    print(result)
