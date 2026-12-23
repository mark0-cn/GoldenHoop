"""Project-wide navigation and batch edits in the real console, with fake identities."""
from pathlib import Path
from base64 import b64decode
from uuid import uuid4
import os

from playwright.sync_api import expect


class Team:
    def __init__(self, owner, space, ids):
        self.owner = owner
        self.space = space
        self.who = str(uuid4())
        self.scope = dict(id=space, name="兼容性验证", personal=False, role="owner", team_role="owner",
                          lifecycle="active", revision=5)
        self.rights = dict(publish_templates=True, process_tests=True, share_files=True)
        self.images = [dict(id=i, title=n, version=v, sha256=s*64, grantable=3, ceiling=3,
                            available=True, rights=3, bytes=30*1024**3,
                            grants=[dict(subject="role:tester", allowed=g, denied=0)])
                       for i,n,v,s,g in zip(ids,["Windows 7 x86 · Office 2013","Windows 10 x64 · 综合"],
                                            ["v4.0.1","v4.0.4"],["a","b"],[3,1])]
        self.edits = []
        self.files = [dict(name="中文 报告(1).txt",directory=False,bytes=6,stamp="1-2-6")]
        self.sent = []
        self.checks = 0
        self.external = dict(id=str(uuid4()),name="其他团队项目",owner=self.who,
                             owner_label="team-owner@example.test",personal=False,role="platform",
                             team_role="platform",lifecycle="active",revision=4)
        self.archived = dict(self.external,id=str(uuid4()),name="归档的团队项目",lifecycle="archived")
        self.trash = dict(self.external,id=str(uuid4()),name="待清理项目",state="trashed",removed_at=1797500000000)
        self.inspections = 0

    def answer(self, route, path, responses):
        responses["/healthz"]["teams"] = 1
        home = responses["/v1/workflow"]
        home.update(teams=1)
        home["spaces"][0].update(revision=1,lifecycle="active")
        vm = responses["/v1/sandbox-inventory"]["items"][0]
        vm["vm"]["project_mib"] = 16384
        sid = vm["binding"]["sandbox_id"]
        req = route.request
        if path == "/v1/desktop-tools/"+sid+"/drive":
            if req.method=="PUT":
                name=b64decode(req.headers["x-gh-file-name"]).decode()
                assert req.headers["x-gh-folder"]=="" and req.post_data_buffer==b"abc"
                self.files.append(dict(name=name,directory=False,bytes=3,stamp="2-4-3"))
                route.fulfill(json=dict(name=name,bytes=3,sha256="d"*64))
            else:
                assert req.post_data_json==dict(action="list",folder="")
                self.checks+=1
                if self.checks<=2:
                    route.fulfill(status=503,json={"message":"Windows guest file service unavailable"})
                    return True
                route.fulfill(json=dict(sandbox_id=sid,upload_limit=2**26,volume=dict(
                    drive="K:",capacity=2**34,free=2**33,omitted=0,entries=self.files)))
            return True
        if path=="/v1/workflow/"+self.owner+"/team":
            assert req.post_data_json["revision"]==1
            self.sent.append(req.post_data_json["change"])
            route.fulfill(json=dict(revision=2,space=self.owner,share=str(uuid4()),kind="desktop"))
            return True
        home["spaces"][-1] = self.scope
        home["spaces"].extend([self.external,self.archived])
        for other in (self.external,self.archived):
            root="/v1/workflow/"+other["id"]
            if path.startswith(root):
                assert req.method=="GET" and path==root+"/team", "platform view reached a member endpoint"
                self.inspections+=1
                route.fulfill(json=dict(other,state=other["lifecycle"],platform=True,manage=False,
                  members=[dict(id=self.who,label=other["owner_label"],role="owner")],templates=[],groups=[],
                  roles={},requests=[],images=[],abilities={},usage=dict(active=1,files=3,bytes=1024,runs=2,templates=1)))
                return True
        if path=="/v1/sandboxes/catalog":
            assert self.external["id"] not in req.url and self.archived["id"] not in req.url
        rev = self.scope["revision"]
        team = dict(id=self.space, name=self.scope["name"], state="active", role="owner", revision=rev,
                    manage=True, owner=self.owner, platform=True, abilities=self.rights, external_sharing=False,
                    members=[dict(id=self.owner, label="项目负责人",role="owner")], templates=[], groups=[],
                    roles={k:self.rights for k in ["editor","maintainer","tester","reader","owner"]},
                    requests=[], images=self.images, usage=dict(runs=0, files=0,bytes=0,active=0))
        base = "/v1/workflow/"+self.space+"/team"
        if path == "/v1/workflow/teams":
            route.fulfill(json=dict(platform=True,days=30,items=[team,
              dict(self.external,state="active"),dict(self.archived,state="archived"),self.trash]))
        elif path == base+"/directory":
            route.fulfill(json=dict(items=[dict(id=self.who,label="test@example.test",developer=True)]))
        elif path == base+"/impact":
            route.fulfill(json=dict(members=1,templates=0,images=2,files=0,runs=0,shares=0,links=0,
                                    integrations=0,active=1,blocked=True,workspaces=[],days=30,impact="preview"))
        elif path == base and route.request.method == "GET":
            route.fulfill(json=team)
        elif path == base:
            req = route.request
            data = req.post_data_json
            assert req.headers.get("idempotency-key") and data["revision"] == rev
            self.edits.append(data["change"])
            self.scope["revision"] = rev+1
            route.fulfill(json=dict(revision=rev+1,space=self.space))
        else:
            return False
        return True

    def check(self, page, fits):
        panel = page.locator("#panel")
        side = page.locator("#projectNav")
        body = page.locator("#content")
        bar = page.locator("#spaceActions")

        def button(area, text):
            return area.get_by_role("button", name=text, exact=True)

        def shot(name):
            if os.getenv("GH_TEAM_VIEWS"):
                page.screenshot(path=str(Path(os.environ["GH_TEAM_VIEWS"])/(name+".png")))

        page.set_viewport_size(dict(width=1366,height=925))
        page.locator("#refresh").click()
        expect(button(side,"新建项目")).to_be_visible()
        person=side.get_by_label("查找团队项目")
        person.fill("team-owner@")
        expect(button(side,self.scope["name"])).to_be_hidden()
        expect(button(side,self.external["name"])).to_be_visible()
        button(side,self.external["name"]).click()
        expect(bar).to_contain_text("平台查看")
        expect(body).to_contain_text("负责人 · team-owner@example.test")
        expect(body).to_contain_text("在用实例")
        expect(button(bar,"邀请成员")).to_have_count(0)
        expect(button(bar,"项目设置")).to_have_count(0)
        expect(page.locator("#create")).to_be_hidden()
        shot("admin-project")
        fits()
        page.set_viewport_size(dict(width=390,height=820))
        shot("admin-mobile")
        page.locator("#navToggle").click()
        expect(button(side,self.external["name"])).to_have_attribute("aria-current","true")
        page.locator("#navToggle").click()
        page.set_viewport_size(dict(width=1366,height=925))
        button(body,"查看成员与权限").click()
        expect(body).to_contain_text("team-owner@example.test")
        expect(button(body,"调整成员")).to_have_count(0)
        page.locator('#navigation a[href="#templates"]').click()
        expect(body).to_contain_text("项目镜像")
        expect(page.locator("#create")).to_be_hidden()
        page.locator('#navigation a[href="#files"]').click()
        expect(body).to_contain_text("存储概览")
        expect(button(body,"上传文件")).to_have_count(0)
        page.locator("#refresh").click()
        expect(bar).to_contain_text(self.external["name"])
        button(bar,"全部项目").click()
        expect(panel).to_contain_text(self.archived["name"])
        expect(panel).not_to_contain_text("待清理项目")
        shot("admin-all")
        button(panel,"回收站").click()
        expect(panel).to_contain_text("待清理项目")
        expect(button(panel,"恢复项目")).to_have_count(0)
        page.locator("#close").click()
        button(bar,"全部项目").click()
        archived=panel.locator(".team-row").filter(has_text=self.archived["name"])
        button(archived,"打开项目").click()
        expect(bar).to_contain_text("已归档")
        expect(button(bar,"分配镜像")).to_have_count(0)
        page.evaluate("space=>location.hash='team-home/'+space",self.external["id"])
        expect(bar).to_contain_text(self.external["name"])
        expect(button(bar,"分配镜像")).to_be_visible()
        button(bar,"分配镜像").click()
        expect(panel.get_by_label(self.external["name"]+" · "+self.external["owner_label"],exact=True)).to_be_checked()
        expect(panel.get_by_label(self.archived["name"],exact=False)).to_have_count(0)
        page.locator("#close").click()
        button(body,"查看沙箱").click()
        expect(body).to_contain_text("这个项目暂无运行中的沙箱")
        expect(page.locator("#create")).to_be_hidden()
        button(bar,"项目概览").click()
        expect(body).to_contain_text("在用实例")
        assert self.inspections>=5 and not self.edits
        button(side,self.scope["name"]).click()
        expect(bar).to_contain_text("负责人")
        expect(body).to_contain_text("我的待办")
        shot("home")
        fits()
        page.locator('#navigation a[href="#templates"]').click()
        expect(page.locator("#heading")).to_have_text("环境库")
        expect(body.locator(".team-images")).to_contain_text("v4.0.1")
        shot("environments")
        fits()
        search = body.get_by_label("搜索配置和镜像", exact=True)
        search.fill("v4.0.4")
        expect(body.locator(".team-images")).not_to_contain_text("v4.0.1")
        search.fill("")
        body.get_by_label("全选镜像版本").check()
        button(body,"批量授权（2）").click()
        test = panel.get_by_label("测试组 快照",exact=True)
        assert test.evaluate("e=>e.indeterminate")
        test.check()
        expect(panel.locator(".team-summary")).to_contain_text("新增 1 项")
        for width in (1320,390,320):
            page.set_viewport_size(dict(width=width,height=895))
            assert panel.evaluate("p=>p.scrollWidth<=p.clientWidth"), width
            shot("batch-"+str(width))
        fits()
        button(panel,"保存授权").click()
        expect(panel).to_be_hidden()
        assert self.edits == [dict(action="authorize",images=[dict(id=i["id"],sha256=i["sha256"]) for i in self.images],
                                   patches=[dict(subject="role:tester",snapshot=True,use_image=True)])]
        page.locator('#sections a[href="#images"]').click()
        expect(body.get_by_label("搜索平台镜像")).to_be_visible()
        shot("platform")
        button(body,"分配给项目").click()
        expect(panel).to_contain_text("已逐一核对")
        expect(panel.get_by_label("已逐一核对",exact=False)).not_to_be_checked()
        page.locator("#close").click()
        page.locator('#navigation a[href="#templates"]').click()
        button(bar,"邀请成员").click()
        panel.get_by_label("成员",exact=True).select_option(self.who)
        panel.get_by_label("分组角色").select_option("tester")
        expect(panel).to_contain_text("加入后可用")
        expect(panel).to_contain_text("含快照")
        page.locator("#close").click()
        page.locator('#navigation a[href="#team"]').click()
        expect(body).to_contain_text("团队协作权限")
        fits()
        shot("team")
        button(bar,"项目设置").click()
        button(panel,"删除项目").click()
        expect(panel).to_contain_text("仍有 1 个运行实例")
        expect(button(panel,"移入回收站")).to_have_count(0)
        assert len(self.edits) == 1
        page.locator("#close").click()
        page.set_viewport_size(dict(width=390,height=820))
        page.locator("#navToggle").click()
        expect(button(side,self.scope["name"])).to_be_visible()
        shot("mobile")
        button(side,"个人空间").click()
        expect(bar).to_contain_text("仅自己")
        expect(button(bar,"项目设置")).to_have_count(0)
        page.set_viewport_size(dict(width=1366,height=925))
        page.locator('#navigation a[href="#sandboxes"]').click()
        button(body.locator(".wb-quick"),"共享").click()
        expect(panel).to_contain_text("仅允许查看")
        panel.get_by_label("共享给",exact=True).select_option(self.space)
        button(panel,"确认共享").click()
        expect(panel).to_be_hidden()
        assert self.sent[0]["kind"]=="desktop" and self.sent[0]["hours"]==1
        page.locator('#navigation a[href="#files"]').click()
        button(body,"打开文件").click()
        expect(panel).to_contain_text("正在等待 Windows 文件服务")
        button(panel,"取消检查").click()
        expect(panel).to_contain_text("已停止检查")
        assert self.checks==1
        button(panel,"重新检查").click()
        expect(panel).to_contain_text("正在等待 Windows 文件服务")
        expect(panel).to_contain_text("GH-Projects (K:)",timeout=12000)
        assert self.checks==3
        expect(panel).to_contain_text("中文 报告(1).txt")
        panel.locator(".drive-files input[type=file]").set_input_files(
            dict(name="构建 12%.exe",mimeType="application/octet-stream",buffer=b"abc"))
        expect(panel).to_contain_text("构建 12%.exe")
        for width in (1260,390,320):
            page.set_viewport_size(dict(width=width,height=864))
            assert panel.evaluate("p=>p.scrollWidth<=p.clientWidth"),width
            shot("drive-"+str(width))
        panel.get_by_label("选择 构建 12%.exe").check()
        button(panel,"共享所选").click()
        expect(panel).to_contain_text("不会共享整块数据盘")
        assert len(self.sent)==1
        page.locator("#close").click()
