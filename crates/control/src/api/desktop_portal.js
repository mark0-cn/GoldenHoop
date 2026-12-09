const byId = id => document.getElementById(id);
const workspace = byId("workspace"), token = byId("token"), viewer = byId("viewer"), status = byId("status");
const root = new URL("../", location.href);
const idPattern = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/;
const keyName = "goldenhoop.desktop.pending-create";
const workspaceName = "goldenhoop.desktop.workspace";
const labels = {active:"可连接", hibernating:"正在休眠", hibernated:"已休眠", resuming:"正在恢复",
                failed:"失败", unavailable:"暂不可用", discarding:"正在回收", discarded:"已回收"};
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
function check(ok, message) { if (!ok) throw new Error(message); }
function uuid(v) {
  check(typeof v === "string" && idPattern.test(v) && v !== "00000000-0000-0000-0000-000000000000", "工作区或操作 ID 无效。");
  return v;
}
function forgetLink() { viewer.hidden = true; viewer.removeAttribute("href"); }
function remember(id) { workspace.value = uuid(id); sessionStorage.setItem(workspaceName, id); }
function binding(b, id) {
  check(b?.workspace_id === id && uuid(b.sandbox_id) && Number.isSafeInteger(b.generation) && b.generation >= 1
        && ((b.generation === 1) === (id === b.sandbox_id)), "服务返回的工作区身份不匹配。");
  return b;
}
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
async function until(observe) {
  const end = performance.now() + 120000;
  do {
    const result = await observe();
    if (result) return result;
    await delay(750);
  } while (performance.now() < end);
  throw new Error("等待超时。已提交的操作可能仍在执行，请用同一工作区 ID 查看状态。");
}
const statePath = id => "v1/workspaces/" + id + "/desktop-state";
function state(request, id) { return request(statePath(id)).then(value => binding(value, id)); }
function describe(s) { return "工作区 " + s.workspace_id + " · 第 " + s.generation + " 代 · " + (labels[s.phase] || "未知状态"); }
async function create(request) {
  // A lost create response must not allocate a second VM on the next click.
  const key = sessionStorage.getItem(keyName) || crypto.randomUUID();
  sessionStorage.setItem(keyName, key);
  const {image} = await request("desktop/defaults.json");
  check(/^sha256:[0-9a-f]{64}$/.test(image), "实例没有配置已验证的桌面镜像。");
  const created = await request("v1/sandboxes", {method:"POST",key,body:{profile:"local-firecracker",image,
    ttl_seconds:1200,resources:{cpu_millis:1000,memory_bytes:536870912,pids:256},
    required_capabilities:["commands","files","memory_snapshot","network_isolation"]}});
  const id = uuid(created.sandbox.id), op = uuid(created.operation.id);
  check(created.operation.resource_id === id && created.sandbox.profile === "local-firecracker" && created.sandbox.image === image,
        "新建沙箱的身份或镜像不匹配。"); remember(id);
  status.textContent = "正在启动工作区 " + id;
  await until(async () => {
    const o = await request("v1/operations/" + op);
    check(o.id === op && o.resource_id === id, "创建操作身份不匹配。");
    if (o.state === "succeeded") return true;
    check(["running","pending"].includes(o.state), "创建操作未成功；请保留工作区 ID 检查实例。");
  });
  // If enrollment succeeded just before the previous response was lost, use its
  // current generation (including a hibernated one) without starting the guest again.
  try {
    const s = await state(request, id);
    sessionStorage.removeItem(keyName);
    return describe(s);
  } catch (error) { if (error.status !== 404 || error.code !== "not_found") throw error; }
  const execution = await request("v1/sandboxes/" + id + "/commands", {method:"POST", key:"desktop-start-" + id,
    body:{argv:["/usr/local/bin/goldenhoop-desktop","serve"],timeout_seconds:1140,max_output_bytes:16384}});
  const eid = uuid(execution.id); check(execution.sandbox_id === id,"桌面服务与沙箱不匹配。");
  await until(async () => {
    const e = await request("v1/executions/" + eid);
    check(e.id === eid && e.sandbox_id === id, "桌面进程身份不匹配。");
    check(["pending","running"].includes(e.state), "桌面服务已停止；请检查沙箱执行记录。");
    if (e.state === "pending") return false;
    try {
      const b = binding(await request("v1/sandboxes/" + id + "/desktop", {method:"POST"}), id);
      check(b.generation === 1 && b.transport === "novnc", "初次桌面绑定无效。"); return b;
    } catch (error) { if (error.status !== 503 || error.code !== "backend_unavailable" || !error.retryable) throw error; }
  });
  sessionStorage.removeItem(keyName); return describe(await state(request,id));
}
async function perform(action) {
  const secret = token.value.trim(), request = session(secret);
  if (action === "create") return create(request);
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
  }));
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
