"""Exercise the real browser forms using only synthetic, intercepted requests."""
from pathlib import Path
from urllib.parse import urlsplit
from uuid import uuid4
import os

from playwright.sync_api import expect


def access_flows(browser, assets):
    page = browser.new_page(viewport={"width": 1440, "height": 900}, locale="zh-CN")
    page.set_default_timeout(8000)
    problems = []
    page.on("pageerror", lambda e: problems.append(e.name))
    instance = str(uuid4())
    address = "fixture@example.test"
    bearer = "ghs_" + uuid4().hex + "." + uuid4().hex + uuid4().hex
    temporary = "a disposable initial phrase"
    new = "a new password for testing"
    identity = dict(email=address, id=str(uuid4()), role="viewer", enabled=True, activated=True,
                    temporary_until=None, last_login=None)
    settings = dict(domain="example.test", registration=True, minutes=15, host="smtp.example.test",
                    port=465, sender="service@example.test", username="service@example.test", configured=True, revision=1)
    send = []
    mail_events = [dict(action="mail_skipped", email="new@example.test", template="reset",
                        reason="account_missing", at="2026-01-01T00:00:00Z")]
    def example(kind, sample):
        return dict(template=kind, subject=("【测试】" if sample else "") + "GoldenHoop | " + kind,
                    body="仅供预览，不含有效链接")
    templates = [dict(preview=example(kind,False), sample=example(kind,True))
                 for kind in ("test","activate","reset")]
    base = "https://console.example.test/console/"
    proof = uuid4().hex + "." + uuid4().hex + uuid4().hex
    tab = dict(id=str(uuid4()),tab=uuid4().hex+uuid4().hex)
    alive = [True]

    def answer(route):
        req = route.request
        u = urlsplit(req.url)
        assert u.hostname == 'console.example.test' and proof not in req.url
        path = u.path
        if path == "/console/instances.json":
            return route.fulfill(json={"unified": True, "accounts": True})
        if path.startswith("/console/auth/"):
            op = path.split("/")[-1]
            if op != "restore":
                assert "cookie" not in req.all_headers()
            if req.method == "POST":
                assert req.headers.get("x-goldenhoop-console") == "1"
                send.append(op)
            if op == "options":
                return route.fulfill(json=dict(registration=settings["registration"], domain=settings["domain"],
                                               minutes=15, reset=settings["configured"], email_login=True))
            if op == "login":
                data = req.post_data_json
                assert data["email"] == address
                if data["password"] == temporary and "new_password" not in data:
                    return route.fulfill(json={"requires_password_change": True})
                if data.get("new_password",data["password"]) != new:
                    return route.fulfill(status=401,json={"code":"login_failed"})
                assert req.headers.get("x-goldenhoop-resume")=="1"
                return route.fulfill(json=dict(session=bearer,user=identity,resume=tab,expires_at="2099-01-01T00:00:00Z"),
                    headers={"Set-Cookie":"__Secure-gh-tab-test=fixture; Secure; SameSite=Strict; HttpOnly; Path=/console/auth/restore"})
            if op == "restore":
                assert req.post_data_json==tab and "authorization" not in req.headers
                assert req.all_headers().get("cookie")=="__Secure-gh-tab-test=fixture"
                if not alive[0]:
                    return route.fulfill(status=401,json={"code":"login_failed"})
                return route.fulfill(json=dict(session=bearer,user=identity,expires_at="2099-01-01T00:00:00Z"))
            if op in ("activate","reset"):
                assert req.post_data_json["code"] == proof
                return route.fulfill(json={"completed":True})
            if op == "admin":
                return route.fulfill(json=dict(users=[identity],settings=settings,can_configure_mail=True,
                                               events=mail_events,templates=templates))
            if op == "send-test":
                assert req.headers.get("authorization") == "Bearer fixture-admin"
                assert req.post_data_json == dict(email="new@example.test",template="reset",revision=1)
                if send.count("send-test")==1:
                    return route.fulfill(status=502,json={"code":"mail_auth"})
                mail_events.insert(0,dict(action="test_sent",template="reset",email="new@example.test",
                                         at="2026-01-02T00:00:00Z"))
                return route.fulfill(json=dict(submitted=True,logged=True))
            if op == "create":
                return route.fulfill(json=dict(user={**identity, "temporary_until":"2031-06-01T00:00:00Z"},
                                               temporary_password=temporary))
            if op in ("logout","password","register","forgot","resend"):
                return route.fulfill(json={"accepted":True})
            return route.fulfill(status=403,json={"code":"access_denied"})
        if path.startswith("/console/"):
            item = path.removeprefix("/console/")
            if item == "app.css":
                return route.fulfill(content_type="text/css",body=(assets/"console.css").read_bytes()+(assets/"console_workbench.css").read_bytes())
            file = {"":"console.html","app.js":"console.js","provision.js":"desktop_provision.js",
                    "xterm.css":"vendor/xterm/xterm.css"}.get(item,"console_"+item)
            target = assets/file
            assert target.is_file() and target.resolve().is_relative_to(assets.resolve())
            mime = {".css":"text/css",".html":"text/html"}.get(target.suffix,"text/javascript")
            return route.fulfill(path=target,content_type=mime+"; charset=utf-8")
        if path == "/favicon.ico":
            return route.fulfill(status=204)
        admin = req.headers.get("authorization") == "Bearer fixture-admin"
        assert admin or req.headers.get("authorization") == "Bearer "+bearer
        if path == "/healthz":
            return route.fulfill(json=dict(installation_id=instance,version="test",worker_ready=True,
                                           instances=[],shared_control=True,kubernetes_only=True,dev_workspaces=True))
        if path == "/v1/capabilities":
            return route.fulfill(json=dict(installation_id=instance,administrator=admin,global_access=admin,
                                           permissions=["read","write","execute"] if admin else ["read"],
                                           actions=[{"id":"sandbox_create","authorized":admin}]))
        if path == "/v1/profiles":
            return route.fulfill(json=[])
        if path == "/v1/sandbox-inventory":
            return route.fulfill(json={"items":[]})
        if path in ["/v1/sandboxes","/v1/workspaces","/v1/quota"]:
            assert admin, "account requested the global inventory"
            return route.fulfill(json={"items":[]} if path!="/v1/quota" else None,status=200 if path!="/v1/quota" else 403)
        return route.fulfill(status=404, json={"code":"missing"})

    page.route("**/*",answer)
    def btn(title):
        return page.get_by_role("button",name=title,exact=True)
    def fits(key):
        for w in (1440,1024,880,768,390,320):
            page.set_viewport_size({"width":w,"height":900})
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1"), (key,w)
            if os.getenv("GH_TEST_LOGIN_VIEWS") and w in (1440,390):
                page.screenshot(path=Path(os.environ["GH_TEST_LOGIN_VIEWS"])/f"{key}-{w}.png", full_page=True)
        page.set_viewport_size({"width":1440,"height":900})
    try:
        page.goto(base)
        expect(page.locator("#email")).to_be_visible()
        fits("signin")
        expect(page.locator("#email")).to_have_attribute("autocomplete","username")
        expect(page.locator("#password")).to_have_attribute("autocomplete","current-password")
        btn("显示密码").click()
        expect(page.locator("#password")).to_have_attribute("type","text")
        btn("隐藏密码").click()
        btn("注册账号").click()
        fits("register")
        expect(page.locator("#loginNew")).to_have_attribute("autocomplete","new-password")
        page.locator("#email").fill(address)
        page.locator("#loginNew").fill(new)
        page.locator("#loginRepeat").fill(new+"x")
        btn("注册并发送激活邮件").click()
        assert not send
        page.locator("#loginRepeat").fill(new)
        btn("注册并发送激活邮件").click()
        expect(page.locator("#loginStatus")).to_contain_text("查收激活邮件")
        btn("忘记密码？").click()
        btn("发送重置邮件").click()
        expect(page.locator("#loginStatus")).to_contain_text("重置邮件")
        page.goto(base+"#activate="+proof)
        page.reload()
        expect(btn("确认激活")).to_be_visible()
        assert proof not in page.url and "activate" not in send
        btn("确认激活").click()
        expect(page.locator("#loginStatus")).to_contain_text("已激活")
        page.locator("#email").fill(address)
        page.locator("#password").fill(temporary)
        page.locator("#password").press("Enter")
        page.locator("#loginNew").fill(new)
        page.locator("#loginRepeat").fill(new)
        btn("保存密码并登录").click()
        expect(page.locator("#content")).to_contain_text("当前账号为只读")
        expect(page.locator("#create")).not_to_be_visible()
        expect(page.locator("#adminNav")).not_to_be_visible()
        state=page.evaluate("JSON.stringify([localStorage,sessionStorage,history.state])")
        assert all(v not in state for v in [new,temporary,bearer,proof])
        for _ in range(2):
            page.reload()
            expect(page.locator("#content")).to_contain_text("当前账号为只读")
            expect(page.locator("#userIdentity")).to_contain_text(address)
            assert "fixture" not in page.evaluate("document.cookie")
        assert send.count("restore")==2 and "logout" not in send
        alive[0]=False
        page.reload()
        expect(page.locator("#loginStatus")).to_contain_text("失效")
        page.reload()
        expect(page.locator("#email")).to_be_visible()
        assert send.count("restore")==3
        alive[0]=True
        page.locator("#email").fill(address)
        page.locator("#password").fill(new)
        btn("登录").click()
        btn("退出登录").click()
        expect(page.locator("#email")).to_be_visible()
        page.reload()
        expect(page.locator("#email")).to_be_visible()
        assert send.count("restore")==3 and send.count("logout")==1
        btn("令牌登录").click()
        page.locator("#secret").fill("fixture-admin")
        page.evaluate("location.hash='users'")
        page.locator("#authenticate button").click()
        expect(page.locator("#content")).to_contain_text(address)
        fits("accounts")
        btn("模板预览").click()
        expect(page.locator(".mail-paper")).to_contain_text("GoldenHoop | activate")
        page.locator("#mailTemplate").select_option("reset")
        expect(page.locator(".mail-paper")).to_contain_text("GoldenHoop | reset")
        fits("mail-preview")
        page.locator(".mail-form").get_by_role("button",name="关闭").click()
        btn("发送测试邮件").click()
        page.locator("#mailTemplate").select_option("reset")
        expect(page.locator(".mail-paper")).to_contain_text("【测试】")
        page.locator("#testMailAddress").fill("new@example.test")
        fits("mail-send")
        assert "send-test" not in send
        send_sample=page.locator(".mail-form").get_by_role("button",name="发送测试邮件")
        send_sample.click()
        expect(page.locator(".mail-form [role=alert]")).to_contain_text("SMTP 认证失败")
        send_sample.click()
        expect(page.locator("#panel")).not_to_be_visible()
        expect(page.locator(".mail-history summary")).to_contain_text("2 条")
        page.locator(".mail-history summary").click()
        expect(page.locator(".mail-history")).to_contain_text("收件邮箱尚未注册")
        expect(page.locator(".mail-history")).to_contain_text("已提交")
        assert send.count("send-test")==2
        fits("mail-results")
        btn("注册与邮件").click()
        expect(page.locator("#mailSecret")).to_have_value("")
        btn("取消").click()
        btn("＋ 创建账号").click()
        page.locator("#createEmail").fill(address)
        page.locator("#panel").get_by_role("button",name="创建账号",exact=True).click()
        expect(page.locator("#initialPassword")).to_have_value(temporary)
        btn("完成").click()
        expect(page.locator("#panel")).not_to_be_visible()
        assert not problems and "logout" in send
    finally:
        page.close()
