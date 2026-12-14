import { binding, check, desktopTransitionMs, provision, state, until, uuid } from "./provision.js";
const byId = id => document.getElementById(id);
const workspace = byId("workspace"), token = byId("token"), viewer = byId("viewer"), status = byId("status");
const root = new URL("../", location.href);
const keyName = "goldenhoop.desktop.pending-create";
const workspaceName = "goldenhoop.desktop.workspace";
const labels = {active:"可连接", hibernating:"正在休眠", hibernated:"已休眠", resuming:"正在恢复",
                failed:"失败", unavailable:"暂不可用", discarding:"正在回收", discarded:"已回收"};
function forgetLink() { viewer.hidden = true; viewer.removeAttribute("href"); }
function remember(id) { workspace.value = uuid(id); sessionStorage.setItem(workspaceName, id); }
function session(secret) {
  check(/^[\x21-\x7e]+$/.test(secret), "请输入本实例的 API 令牌。");
  return async function request(path, {method="GET", body, key}={}) {
    const url = new URL(path, root);
    check(url.origin === location.origin, "服务地址无效。");
    const headers = {Authorization:"Bearer " + secret};
    if (body !== undefined) headers["Content-Type"] = "application/json";
    if (key) headers["Idempotency-Key"] = key;
    const reply = await fetch(url, {method, headers, body:JSON.stringify(body), redirect:"error",
      credentials:"omit", cache:"no-store", referrerPolicy:"no-referrer", signal:AbortSignal.timeout(20000)});
    const data = await reply.json().catch(() => null);
    if (!reply.ok) {
      const code = data?.code;
      const error = new Error("HTTP " + reply.status + (typeof code === "string" && /^[a-z_]+$/.test(code) ? " · " + code : ""));
      error.code = code; error.status = reply.status; error.retryable = data?.retryable === true; throw error;
    }
    check(data !== null, "服务没有返回所需的数据。");
    return data;
  };
}
function describe(s) { return "工作区 " + s.workspace_id + " · 第 " + s.generation + " 代 · " + (labels[s.phase] || "未知状态"); }
async function perform(action) {
  const secret = token.value.trim(), request = session(secret);
  if (action === "create") {
    const progress = text => { status.textContent = text; };
    return describe(await provision(request, {keyName, remember, progress}));
  }
  const id = uuid(workspace.value.trim()), before = await state(request,id); remember(id);
  if (action === "state") return describe(before);
  const path = "v1/workspaces/" + id + "/desktop/" + before.generation;
  if (action === "connect") {
    check(before.phase === "active", "仅可连接已启动的桌面。");
    const b = binding(await request("v1/workspaces/"+id+"/desktop"), id);
    check(b.sandbox_id === before.sandbox_id && b.generation === before.generation && b.transport === "novnc", "工作区已变化，请重新连接。");
    const {ticket} = await request(path+"/tickets",{method:"POST"});
    check(typeof ticket === "string" && /^[0-9a-f]{64}$/.test(ticket) && ticket !== secret, "无效的连接票据。");
    const link = new URL(path+"/viewer",root); link.hash = "ticket=" + ticket;
    viewer.href = link.href; viewer.hidden = false;
    return "一次性连接已准备好，请点击下方链接。";
  }
  const sleep = action === "hibernate", next = sleep ? "hibernated" : "active", transit = sleep ? "hibernating" : "resuming";
  check([sleep ? "active":"hibernated",transit].includes(before.phase), "当前状态不允许此操作：" + describe(before));
  const accepted = binding(await request(path+"/"+action,{method:"POST"}),id);
  const valid = s => s.generation === before.generation || (!sleep && s.generation === before.generation+1);
  check(valid(accepted), "工作区代次发生变化，请重新读取状态。");
  return describe(await until(async () => {
    const s = await state(request,id);
    check(valid(s), "工作区代次发生变化。");
    if (s.phase === next && (sleep || s.generation === before.generation+1)) return s;
    check(s.phase === transit, "操作没有完成：" + describe(s));
    status.textContent = describe(s);
  }, desktopTransitionMs));
}
const buttons = [...document.querySelectorAll("button")];
for (const button of buttons) button.addEventListener("click", async () => {
  forgetLink(); buttons.forEach(b => { b.disabled = true; }); token.disabled = workspace.disabled = true;
  try { status.textContent = await perform(button.id); }
  catch (e) { status.textContent = "操作未完成：" + (e instanceof Error ? e.message : "无法连接到服务"); }
  finally { buttons.forEach(b => { b.disabled = false; }); token.disabled = workspace.disabled = false; }
});
viewer.addEventListener("click", () => setTimeout(forgetLink,0));
workspace.addEventListener("input",forgetLink); token.addEventListener("input",forgetLink);
window.addEventListener("pagehide",() => {token.value = ""; forgetLink();});
workspace.value = sessionStorage.getItem(workspaceName) || "";
