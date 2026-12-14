import { badge, bytes, date, element, field, group, identifier, labels, select, short, table } from "./ui.js";
import { evaluation } from "./evaluation.js";
import { quotaPanel, reservable } from "./quota.js";
import { check, desktopTransitionMs, provision, state, until as poll, uuid } from "./provision.js";

import { boxName, catalog, imageChoices, imageName, imagePicker, optionList, quantity, runtimeName, ttlChoices, usableImage } from "./choices.js";

const byId = id => document.getElementById(id);
const root = new URL("../", location.href);
const instanceLabels = {cluster:"集群沙箱",desktop:"云电脑",sandbox:"单机沙箱"};
const gateway = await gatewayInstances();
async function gatewayInstances() {
  if (location.protocol !== "https:" || !/^\/(i\/\d+\/)?$/.test(root.pathname)) return [];
  try {
    const response = await fetch(new URL("console/instances.json",root),
      {cache:"no-store",credentials:"omit",redirect:"error",signal:AbortSignal.timeout(5000)});
    if (!response.ok) return [];
    const items = await response.json();
    if (items?.unified === true) {
      byId("secret").placeholder = "输入统一管理员令牌";
      byId("secret").parentElement.firstChild.textContent = "统一管理员令牌";
      byId("authenticate").querySelector("h1").textContent = "连接统一控制台";
      return [];
    }
    if (!Array.isArray(items) || !items.every(i => Object.hasOwn(instanceLabels,i.kind) &&
      Number.isInteger(i.port) && i.port >= 1024 && i.port <= 65535)) return [];
    return items.map(item => ({
      ...item, active:root.pathname === "/i/"+item.port+"/",
      url:new URL("/i/"+item.port+"/console/"+(item.kind==="desktop"?"#workspaces":"#overview"),root).href,
      label:instanceLabels[item.kind] + (items.filter(i => i.kind===item.kind).length>1 ? " "+item.port : "")
    }));
  } catch {return [];}
}

function instanceTabs() {
  const options = group("instance-tabs");
  for (const instance of gateway) {
    const link = element("a",instance.label);
    link.href = instance.url;
    link.rel = "noreferrer noopener";
    if (instance.active) link.setAttribute("aria-current","page");
    options.append(link);
  }
  return options;
}

const dialog = byId("panel");
const content = byId("content");
const body = byId("dialogBody");
const links = [...document.querySelectorAll("nav a")];
const navToggle = byId("navToggle");
function setMenu(open) {
  navToggle.setAttribute("aria-expanded", String(open));
  navToggle.textContent = open ? "收起" : "菜单";
}
navToggle.onclick = () => setMenu(navToggle.getAttribute("aria-expanded") !== "true");
byId("navigation").addEventListener("click", event => {
  if (event.target.closest("a")) setMenu(false);
});
document.addEventListener("keydown", event => {
  if (event.key === "Escape" && !dialog.open && navToggle.getAttribute("aria-expanded") === "true") {
    setMenu(false);
    navToggle.focus();
  }
});
const key = () => crypto.randomUUID();
let token = "";
let health;
let profiles = [];
let managedPort = "";
function accountScope() {
  const instances = health?.instances || [];
  return instances.find(i => String(i.port) === managedPort) || instances[0];
}

function memberLabel(i) {
  const repeated = health.instances.filter(v => v.kind === i.kind).length > 1;
  return instanceLabels[i.kind] + (repeated ? " · " + i.port : "");
}

function scoped(path, member = accountScope()) {
  return member ? "i/" + member.port + "/" + path : path;
}

function scopePicker(title) {
  if (!health?.instances) return null;
  const selector = select(title,health.instances.map(i => [String(i.port),memberLabel(i)]));
  selector.input.value = String(accountScope().port);
  selector.input.onchange = () => {
    managedPort = selector.input.value;
    refresh();
  };
  return selector.label;
}

function ownerFor(profileId) {
  return health?.instances?.find(i => i.profiles.includes(profileId));
}


let activeView = 0;
let lifetime = new AbortController();
let closePanel;
function notice(message, error = false) {
  const target = dialog.open ? byId("dialogError") : byId("notice");
  target.classList.toggle("error", error);
  target.textContent = message;
}

// Pending polls must never resume with the next operator's credentials.
function until(observe, timeoutMs) {
  const session = lifetime.signal;
  return poll(() => {
    session.throwIfAborted();
    return observe();
  }, timeoutMs);
}

async function perform(button, callback) {
  if (button.disabled) return;
  button.disabled = true;
  notice("");
  try {
    await callback();
  } catch (error) {
    if (error.name !== "AbortError" && token) notice(error.message, true);
  } finally {
    button.disabled = false;
  }
}

function button(text, callback, style = "") {
  const control = element("button", text, style);
  control.type = "button";
  control.addEventListener("click", () => perform(control, callback));
  return control;
}

function openPanel(title, ...nodes) {
  byId("dialogTitle").textContent = title;
  body.replaceChildren(...nodes);
  byId("dialogError").textContent = "";
  if (!dialog.open) dialog.showModal();
}

function form(fields, title, callback) {
  const form = element("form");
  const submit = element("button", title, "primary");
  form.append(...fields.map(f => f.label || f), submit);
  form.onsubmit = e => {
    e.preventDefault();
    perform(submit, callback);
  };
  return form;
}

function copyButton(label, value) {
  return button(label,async () => {
    check(navigator.clipboard,"当前浏览器未启用剪贴板。请选中文字复制。");
    await navigator.clipboard.writeText(value);
    notice("已复制");
  });
}

function detail(title, value) {
  return button(title, () => openPanel(title, element("pre", JSON.stringify(value, null, 2))));
}

async function request(path, { method="GET", body, key, stream=false, signal } = {}) {
  const url = new URL(path, root);
  check(token && url.origin === root.origin && url.pathname.startsWith(root.pathname), "无效的服务地址。");
  const headers = { Authorization:"Bearer " + token };
  if (body !== undefined) headers["Content-Type"] = "application/json";
  if (key) headers["Idempotency-Key"] = key;
  const signals = [lifetime.signal, signal || AbortSignal.timeout(30000)];
  const response = await fetch(url, {method, headers, body:JSON.stringify(body), redirect:"error",
    credentials:"omit", cache:"no-store", referrerPolicy:"no-referrer", signal:AbortSignal.any(signals)});
  if (response.ok && stream) return response;
  if (response.status === 204) return null;
  const result = await response.json().catch(() => null);
  if (!response.ok) {
    const error = new Error("HTTP " + response.status + " · " + (result?.message || result?.code || "请求失败"));
    error.status = response.status;
    error.code = result?.code;
    error.retryable = result?.retryable;
    throw error;
  }
  check(result !== null, "服务返回了空数据。");
  return result;
}

const post = (path, body, replayKey = key()) => request(path, {method:"POST", body, key:replayKey});
const remove = path => request(path, {method:"DELETE", key:key()});
const boxPath = id => "v1/sandboxes/" + uuid(id);
const profile = id => profiles.find(p => p.id === id);
const capable = (box, feature) => profile(box.profile)?.capabilities.includes(feature);

async function collection(path) {
  const items = [];
  let cursor;
  do {
    const params = new URLSearchParams({limit:50});
    if (cursor) params.set("after", cursor);
    const result = await request(path + "?" + params);
    check(Array.isArray(result.items), "列表格式无效。");
    items.push(...result.items);
    if (result.next_cursor) {
      check(!cursor || result.next_cursor > cursor, "分页游标未向前移动。");
      cursor = uuid(result.next_cursor);
    } else break;
  } while (true);
  return items;
}

async function operation(op) {
  const id = uuid(op.id);
  return until(async () => {
    const current = await request("v1/operations/" + id);
    check(current.id === id && current.resource_id === op.resource_id, "操作记录已变化。");
    if (current.state === "succeeded") return current;
    if (current.error?.message?.includes("capacity is reserved")) throw new Error("运行环境容量已占用。请检查运行中的沙箱、云电脑和预热池。");
    check(["pending","running"].includes(current.state), current.error?.message || "操作失败 · " + id);
    return null;
  });
}

async function complete(message) {
  dialog.close();
  await refresh();
  notice(message);
}

async function imageSources(cached = {}) {
  const optional = async (task, fallback) => {
    try { return await task(); }
    catch (error) {
      if (![403,404].includes(error.status)) throw error;
      return fallback;
    }
  };
  const [boxes,pools,desktop] = await Promise.all([
    cached.boxes ?? optional(() => collection("v1/sandboxes"),[]),
    cached.pools ?? (poolProfiles().length ? optional(() => collection("v1/sandbox-pools"),[]) : []),
    profile("local-firecracker") ? optional(() => request("desktop/defaults.json"),null) : null
  ]);
  return {boxes,pools,desktop};
}

function runtimeSelect(enabled, current) {
  const runtime = select("运行环境",enabled.map(p => [p.id,runtimeName(p.id)]));
  if (enabled.some(p => p.id === current)) runtime.input.value = current;
  return runtime;
}

async function createSandbox(defaults) {
  const session = lifetime.signal;
  const enabled = profiles.filter(p => p.availability === "available");
  check(enabled.length, "暂时无法创建沙箱。请在运行概览检查执行服务。");
  check(!defaults || enabled.some(p => p.id === defaults.profile), "该镜像原先使用的运行环境当前不可用。");
  const runtime = runtimeSelect(enabled,defaults?.profile || "local-gvisor");
  const sources = await imageSources();
  session.throwIfAborted();
  const image = imagePicker(sources,{preferred:defaults});
  const info = element("small");
  const ttl = quantity("有效期","秒",ttlChoices,600);
  const cpu = quantity("CPU","毫核", [250,500,1000,2000,4000,8000].map(v => [v,v/1000+" 核"]),1000);
  const ram = quantity("内存","MiB", [128,256,384,512,1024,2048,4096,8192,16384].map(v => [v,bytes(v*1048576)]),512);
  const selected = () => enabled.find(p => p.id === runtime.input.value);
  function limits() {
    const p = selected(), max = p.max_resources;
    const cluster = p.placement === "kubernetes" && p.id !== "kubernetes-firecracker";
    cpu.limits(max.cpu_millis, cluster ? 50 : 1);
    ram.limits(Math.floor(max.memory_bytes / 1048576),p.id.endsWith("-firecracker") ? 128 : cluster ? 32 : 1);
    ttl.limits(p.max_ttl_seconds);
    image.reset(p);
    info.textContent = (p.id === "local-runc-dev" ? "仅用于受信任的代码。 " : "") +
      "单个沙箱上限为 " + max.cpu_millis/1000 + " 核、" + bytes(max.memory_bytes) + "、" +
      (p.max_ttl_seconds%60 ? p.max_ttl_seconds+" 秒" : p.max_ttl_seconds/60+" 分钟") + "。";
  }
  runtime.input.onchange = limits;
  limits();
  // Reuse a key only when retrying the same request after a lost response.
  let lastBody, replay;
  const resources = group("resource-fields",cpu.label,ram.label,ttl.label);
  const purpose = select("使用方式",[["desktop","图形桌面 · 在云电脑中打开"],["commands","仅运行命令 · 不启动桌面"]]);
  const hint = element("small","图形桌面会出现在「云电脑」。仅运行命令会占用同一台主机的容量。");
  const canUseDesktop = () => selected().id === "local-firecracker" && sources.desktop?.image &&
    image.value() === sources.desktop.image && selected().capabilities.includes("memory_snapshot");
  const wantsDesktop = () => canUseDesktop() && purpose.input.value === "desktop";
  const creation = form([runtime,image,purpose,hint,resources,info], "创建并等待就绪", async () => {
    if (wantsDesktop()) return newDesktop();
    session.throwIfAborted();
    const p = selected();
    const ref = image.value();
    check(usableImage(p,ref), p.placement === "kubernetes" ? "请选择该集群的镜像，或输入管理员批准的完整镜像摘要。" : "请选择有效镜像或输入完整的镜像引用。");
    const payload = {profile:p.id,image:ref,ttl_seconds:ttl.value(),
      resources:{cpu_millis:cpu.value(),memory_bytes:ram.value()*1048576,
        pids:p.placement === "kubernetes" && p.id !== "kubernetes-firecracker" ? p.max_resources.pids : Math.min(256,p.max_resources.pids)}};
    const encoded = JSON.stringify(payload);
    if (lastBody !== encoded) { replay = key(); lastBody = encoded; }
    const created = await post("v1/sandboxes",payload,replay);
    session.throwIfAborted();
    check(created.sandbox.profile === p.id && created.sandbox.image === ref, "服务返回的镜像或运行环境与请求不符。");
    notice("正在启动沙箱 " + short(created.sandbox.id) + "。完成后可从列表打开终端。");
    await operation(created.operation);
    session.throwIfAborted();
    const box = await request(boxPath(created.sandbox.id));
    session.throwIfAborted();
    check(box.state === "running" && box.profile === p.id, "沙箱尚未进入运行状态。");
    overviewFilter = "active";
    sandboxFilter = {query:"",state:"current",profile:""};
    await complete("沙箱已就绪 · " + short(box.id));
  });
  function changePurpose() {
    purpose.label.hidden = hint.hidden = !canUseDesktop();
    resources.hidden = info.hidden = !!wantsDesktop();
    for (const el of resources.querySelectorAll("input,select")) {
      el.disabled = resources.hidden || !!el.closest("[hidden]");
    }
    creation.querySelector("button.primary").textContent = wantsDesktop() ? "下一步 · 创建云电脑" : "创建并等待就绪";
  }
  runtime.input.onchange = () => { limits(); purpose.input.value="desktop"; changePurpose(); };
  image.label.addEventListener("input",changePurpose);
  image.label.addEventListener("change",changePurpose);
  purpose.input.onchange = changePurpose;
  changePurpose();
  openPanel("创建沙箱",creation);
}

async function changeBox(box, action) {
  const path = boxPath(box.id);
  if (action === "terminate" && !confirm("终止沙箱 " + box.id + " 并回收其临时数据？")) return;
  const op = action === "terminate" ? await remove(path) : await post(path + "/" + action);
  await operation(op);
  const current = await request(path);
  if (action === "terminate") {
    check(current.state === "terminated" && current.cleanup === "complete", "还无法确认资源是否已释放，请稍后刷新。沙箱 ID " + box.id);
  }
  await complete((labels[current.state] || current.state) + " · " + box.id);
}

function sandboxActions(box) {
  const quick = group("actions sandbox-actions");
  const more = group("sandbox-options", detail("详情", box));
  const logs = button("执行日志", () => executionLog(box));
  if (box.state === "running") {
    quick.append(button("终端", () => terminal(box), "terminal-action"), button("文件", () => files(box)));
    if (["local-gvisor","local-runc-dev"].includes(box.profile) && capable(box, "commands")) {
      more.append(button("服务预览", () => previewServices(box)));
    }
    if (capable(box, "rootfs_snapshot")) more.append(button("拍快照", () => capture(box)));
    if (capable(box, "pause")) more.append(button("暂停", () => changeBox(box, "pause")));
  }
  if (box.state === "paused") quick.append(button("继续", () => changeBox(box, "resume")));
  if (box.state === "failed") quick.append(logs);
  else more.append(logs);
  more.append(button("任务时间轴", () => timeline(box.id,box.profile)));
  if (box.cleanup !== "complete" && box.state !== "stopping") {
    more.append(button("终止", () => changeBox(box, "terminate"), "danger"));
  }
  const options = button("更多", () => openPanel("沙箱操作 · " + short(box.id), element("code", box.id), more));
  options.setAttribute("aria-haspopup", "dialog");
  options.setAttribute("aria-label", "更多操作 · " + short(box.id));
  quick.append(options);
  return quick;
}

async function previewServices(box) {
  const response = await post(boxPath(box.id)+"/preview",{action:"ports"});
  check(response.kind === "ports" && Array.isArray(response.ports),"当前 Agent 未提供服务预览。");
  const names = {3000:"Web",5173:"Vite",8000:"HTTP",8080:"HTTP",8888:"Jupyter"};
  const rows = response.ports.map(port => {
    check(Number.isInteger(port) && port >= 1024 && port <= 65535, "端口无效。");
    const command = "goldenhoop preview "+uuid(box.id)+" --port "+port+" --seconds 600";
    return [names[port] || "TCP",String(port),element("code",command),
      button("复制命令",async () => {await navigator.clipboard.writeText(command);notice("已复制");})];
  });
  openPanel("工作区服务",element("small","在连接该实例的客户端运行命令，打开返回的本机地址。链接有效期 10 分钟，按 Ctrl+C 撤销。"),
    table(["常用服务","监听端口","预览命令","操作"],rows,"未发现工作负载用户的监听端口。"));
}

async function timeline(sandbox, profileId = "local-firecracker") {
  const member = ownerFor(profileId);
  const items = [];
  let after = 0, through;
  do {
    const params = new URLSearchParams({after,limit:500});
    if (through != null) params.set("through",through);
    const page = await request(scoped("v1/audit?"+params,member));
    through ??= page.through_sequence;
    check(through === page.through_sequence && (page.next_after == null || page.next_after > after),
      "审计游标无效。");
    for (const e of page.items) {
      if (e.sandbox_id === sandbox || e.target_id === sandbox) items.push(e);
    }
    after = page.next_after;
  } while (after != null);
  const log = element("div");
  const exportTrace = button("保存时间轴",() => {
    const link = element("a");
    link.href = URL.createObjectURL(new Blob([JSON.stringify(items,null,2)],{type:"application/json"}));
    link.download = "events-"+sandbox+".json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href),30000);
  });
  log.append(table(["时间","操作","阶段","HTTP","详情"],items.map(e =>
    [date(e.timestamp),e.action,e.phase,String(e.http_status ?? "—"),
    e.action === "execution" && e.target_id && e.sandbox_id === sandbox ?
      button("查看日志 · "+short(e.target_id),() => executionLog({id:sandbox},e.target_id)) :
      element("code",e.target_id || "—")])));
  openPanel("任务时间轴 · "+short(sandbox),exportTrace,log);
}

const sessionExecutions = new Map();
const sessionKeys = new Map();

// Keep suggestions scoped to this login. Read the end of one frozen audit range
// so opening a picker does not replay an entire installation's history.
async function recentAudit(member) {
  const session = lifetime.signal;
  try {
    const first = await request(scoped("v1/audit?after=0&limit=500",member));
    const through = first.through_sequence;
    if (!first.next_after || through <= 500) return first.items;
    session.throwIfAborted();
    const tail = await request(scoped("v1/audit?" + new URLSearchParams({after:through-500,limit:500,through}),member));
    check(tail.through_sequence === through,"审计范围已变化，请刷新重试。");
    return tail.items;
  } catch (error) {
    if (error.name === "AbortError") throw error;
    // Audit is optional. Scoped readers may still look up a known execution.
    return [];
  }
}

async function executionLog(box, known) {
  const session = lifetime.signal;
  const rows = await recentAudit(ownerFor(box.profile));
  session.throwIfAborted();
  const ids = new Map();
  if (known) ids.set(known,"所选执行");
  for (const [id,sandbox] of sessionExecutions) if (sandbox === box.id && !ids.has(id)) ids.set(id,"本次会话");
  for (const e of rows.slice().reverse()) {
    if (e.sandbox_id === box.id && e.action === "execution" && e.target_id && !ids.has(e.target_id)) {
      ids.set(e.target_id,date(e.timestamp));
    }
  }
  const id = optionList("执行记录",[...ids].map(([value,when]) => ({value,label:when+" · "+short(value),note:value})),
    {manual:"输入其他执行 ID",search:"搜索执行记录",hint:"仅可读取属于这个沙箱的执行记录。"});
  const output = element("pre", "", "terminal");
  const stop = new AbortController();
  const read = form([id],"查看执行日志", async () => {
    session.throwIfAborted();
    const execution = await request("v1/executions/" + uuid(id.value()));
    check(execution.sandbox_id === box.id, "执行记录与沙箱不匹配。");
    output.replaceChildren();
    await streamEvents(execution.id, output, stop.signal);
  });
  openPanel("执行日志 · " + short(box.id), read, output);
  closePanel = () => stop.abort();
  if (known) read.requestSubmit();
}

function sandboxTable(boxes, empty = "暂无沙箱。选择「创建沙箱」开始运行任务。") {
  const rows = boxes.map(box => {
    const id = button(short(box.id), () => openPanel("沙箱详情",
      group("actions",copyButton("复制沙箱 ID",box.id),copyButton("复制镜像",box.image)),
      element("pre", JSON.stringify(box, null, 2))));
    id.title = box.id;
    id.className = "sandbox-id";
    id.setAttribute("aria-label", "沙箱详情 · " + box.id);
    const image = element("small", imageName(box.image), "image-name");
    image.title = box.image;
    const status = group("box-state", badge(box.state));
    if (box.reason && ["failed", "unknown"].includes(box.state)) {
      const reason = element("small", box.reason.includes("native installation capacity is reserved") ?
        "Firecracker 容量已占用，请先检查其他虚拟机。" : box.reason, "failure-reason");
      reason.title = box.reason;
      status.append(reason);
    }
    return [group("box-name", id, image), element("code", box.profile), status,
      date(box.expires_at), sandboxActions(box)];
  });
  const list = table(["沙箱 / 镜像", "运行时", "状态", "到期时间", "快捷操作"], rows, empty);
  list.classList.add("sandbox-table");
  return list;
}

let overviewFilter = "active";

function recentSandboxes(boxes) {
  const live = boxes.filter(box => box.cleanup !== "complete");
  const choices = [
    ["active", "当前沙箱", live, "暂无活动沙箱。选择「创建沙箱」开始运行任务。"],
    ["running", "运行中", live.filter(box => box.state === "running"), "暂无运行中的沙箱。"],
    ["attention", "需关注", boxes.filter(box => ["failed", "unknown"].includes(box.state)), "暂无失败或状态未知的沙箱。"]
  ];
  const list = group("sandbox-list");
  const filters = group("filters");
  filters.setAttribute("role", "group");
  filters.setAttribute("aria-label", "筛选沙箱");
  const all = element("a", "查看全部 →", "all-sandboxes");
  all.href = "#sandboxes";
  all.onclick = () => { sandboxFilter = {query:"",state:"all",profile:""}; };
  function show(key) {
    overviewFilter = key;
    const [, , matches, empty] = choices.find(choice => choice[0] === key);
    const rows = [...matches].sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
    list.replaceChildren(sandboxTable(rows.slice(0, 8), empty));
    for (const control of filters.children) {
      control.setAttribute("aria-pressed", String(control.dataset.filter === key));
    }
  }
  for (const [key, title, matches] of choices) {
    const control = button(title, () => show(key));
    control.dataset.filter = key;
    if (key === "attention" && matches.length) control.classList.add("needs-attention");
    control.append(element("span", matches.length));
    filters.append(control);
  }
  show(overviewFilter);
  return group("box sandbox-section", group("section-title", filters, all), list);
}

async function overview() {
  const member = accountScope();
  const [boxes, resources, quota] = await Promise.all([
    collection("v1/sandboxes"), request(scoped("v1/host-resources",member)), request(scoped("v1/quota",member))
  ]);
  const host = group("box host-resources",
    element("h2", "API 主机资源"),
    group("row", "逻辑 CPU", element("strong", resources.logical_cpus ?? "—")),
    group("row", "可用内存", element("strong", bytes(resources.available_memory_bytes))),
    group("row", "根分区可用空间", element("strong", bytes(resources.available_disk_bytes))));
  const capacity = quotaPanel(quota, {button, form, openPanel,
    request:(path,opts) => request(scoped(path,member),opts), complete});
  const timings = table(["运行时","操作","成功样本","P50","P95"], (resources.startup_samples || []).map(s =>
    [s.profile,s.operation === "create" ? "创建" : "快照恢复",String(s.count),s.p50_ms+" ms",s.p95_ms+" ms"]),
    "尚无已完成的启动样本。");
  return [
    recentSandboxes(boxes),
    ...(member ? [group("section-title",element("h2","资源与配额"),scopePicker("查看服务"))] : []),
    group("resources", capacity, host),
    group("report-section", element("h2", "运行时"), runtimeTable()),
    group("report-section", element("h2", "启动与恢复耗时"), timings)
  ];
}

function runtimeTable() {
  return table(["配置名称","位置","隔离方式","可用性","能力"], profiles.map(p => [
    element("code",p.id),p.placement,p.isolation,group("",badge(p.availability),element("small",p.reason)),
    detail("查看配置",p)
  ]));
}

function base64(bytes) {
  let raw = "";
  for (let i=0; i<bytes.length; i+=16384) raw += String.fromCharCode(...bytes.subarray(i,i+16384));
  return btoa(raw);
}

const decode = text => Uint8Array.from(atob(text), c => c.charCodeAt(0));

async function files(box, path = ".") {
  const endpoint = boxPath(box.id);
  const entries = await request(endpoint + "/directories?" + new URLSearchParams({path}));
  const upload = field("上传文件到当前目录", "", "file");
  const uploadForm = form([upload], "上传", async () => {
    const file = upload.input.files[0];
    check(file && file.size <= 16 * 1024 ** 2, "文件不能超过 16 MiB。");
    if (entries.some(e => e.path.split("/").pop() === file.name) && !confirm("覆盖同名文件？")) return;
    await request(endpoint + "/files", {method:"PUT",body:{path:path === "." ? file.name : path + "/" + file.name,
      data_base64:base64(new Uint8Array(await file.arrayBuffer()))}});
    await files(box, path);
  });
  const actions = group("actions",element("code", path));
  if (path !== ".") actions.append(button("上一级", () => files(box, path.includes("/") ? path.slice(0,path.lastIndexOf("/")) : ".")));
  const rows = entries.map(entry => {
    const name = entry.path.split("/").pop();
    check(name && ![".",".."].includes(name), "目录项名称无效。");
    const target = path === "." ? name : path + "/" + name;
    const query = endpoint + "/files?" + new URLSearchParams({path:target});
    const tools = group("actions");
    if (entry.kind === "directory") tools.append(button("打开", () => files(box,target)));
    if (entry.kind === "file") {
      tools.append(button("下载", async () => {
        const result = await request(query);
        const url = URL.createObjectURL(new Blob([decode(result.data_base64)], {type:"application/octet-stream"}));
        const link = element("a");
        link.href = url;
        link.download = name;
        link.click();
        setTimeout(() => URL.revokeObjectURL(url), 30000);
      }),button("删除", async () => {
        if (confirm("删除 " + target + "？")) {
          await remove(query);
          await files(box,path);
        }
      },"danger"));
    }
    return [name,entry.kind,entry.size + " B",tools];
  });
  openPanel("工作区文件 · " + short(box.id), actions,table(["名称","类型","大小","操作"],rows),uploadForm);
}

async function streamEvents(id, output, signal) {
  const decoder = new TextDecoder();
  let after = 0;
  for (let attempt = 0; attempt < 4; attempt++) {
    const response = await request("v1/executions/" + uuid(id) + "/events?after=" + after, {stream:true,signal});
    let buffer = "";
    const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
    try {
      while (true) {
        const {value, done} = await reader.read();
        if (done) break;
        buffer += value;
        const frames = buffer.split(/\r?\n\r?\n/);
        buffer = frames.pop();
        for (const frame of frames) {
          const line = frame.split(/\r?\n/).find(l => l.startsWith("data:"));
          if (!line) continue;
          const event = JSON.parse(line.slice(5));
          check(event.execution_id === id && event.sequence === after + 1, "执行事件的身份或顺序不匹配。");
          after = event.sequence;
          if (["stdout","stderr"].includes(event.kind)) {
            check(event.data.encoding === "base64", "未知的终端输出编码。");
            output.append(decoder.decode(decode(event.data.data), {stream:true}));
            output.scrollTop = output.scrollHeight;
          } else if (event.kind === "completed") {
            const execution = await request("v1/executions/" + id);
            check(execution.id === id, "执行记录已变化。");
            output.append(decoder.decode(), "\n[" + (labels[execution.state] || execution.state) +
              " · exit " + (execution.exit_code ?? "—") + (execution.output_truncated ? " · 输出截断" : "") + "]\n");
            return;
          }
        }
      }
    } finally {
      await reader.cancel().catch(() => {});
    }
  }
  throw new Error("输出流中断，尚未确认执行结果。执行 ID " + id);
}

async function terminal(box) {
  const path = boxPath(box.id);
  const output = element("pre", "", "terminal");
  const line = field("命令", "");
  const session = capable(box, "shell_sessions");
  const stop = new AbortController();
  let sid, sequence = 1, done = false, pending;
  const submit = form([line], "执行", async () => {
    const text = line.input.value;
    if (!session) {
      output.append("$ " + text + "\n");
      const cmd = await post(path + "/commands", {argv:["/bin/sh","-c",text]});
      check(cmd.sandbox_id === box.id, "执行记录与沙箱不匹配。");
      sessionExecutions.set(uuid(cmd.id),box.id);
      line.input.value = "";
      await streamEvents(cmd.id, output, stop.signal);
    } else {
      check(sid && !done, "当前会话已结束。");
      check(pending == null || pending === text, "上一条输入的送达状态尚未确认，请先重试原输入。");
      pending = text;
      const endpoint = "v1/sessions/" + sid + "/controls";
      const action = {kind:"write", data_base64:base64(new TextEncoder().encode(text + "\n"))};
      const receipt = await post(endpoint,{sequence, action});
      const settled = await until(async () => {
        const result = receipt.state === "pending" ? await request(endpoint + "/" + sequence) : receipt;
        check(result.execution_id === sid && result.sequence === sequence, "返回结果与本次命令不符，请在执行日志中核对命令状态。");
        return result.state === "pending" ? null : result;
      });
      check(settled.state === "applied", "命令送达状态为 " + settled.state + "。请检查会话。");
      sequence++;
      pending = null;
      line.input.value = "";
    }
    line.input.focus();
  });
  openPanel("在线终端 · " + short(box.id),element("small",session ? "持久 Shell 会话，关闭窗口将请求结束会话。" :
    "当前运行时按行启动独立命令。"), output, submit);
  closePanel = async () => {
    stop.abort();
    if (sid && !done) await post("v1/sessions/" + sid + "/cancel");
  };
  if (!session) return;
  line.input.disabled = true;
  const spec = {command:{argv:["/bin/sh"],timeout_seconds:600,env:{TERM:"dumb"}}};
  if (capable(box,"pty")) spec.terminal = {rows:30,columns:100};
  const result = await post(path + "/sessions", spec);
  check(result.execution.sandbox_id === box.id, "会话与沙箱不匹配。");
  sid = uuid(result.execution.id);
  sessionExecutions.set(sid,box.id);
  if (stop.signal.aborted) return post("v1/sessions/" + sid + "/cancel");
  line.input.disabled = false;
  line.input.focus();
  streamEvents(sid,output,stop.signal).then(() => {
    done = true;
    line.input.disabled = true;
  }).catch(error => {
    if (!stop.signal.aborted) notice(error.message, true);
  });
}

function newDesktop() {
  const session = lifetime.signal;
  const send = (path, options) => {
    session.throwIfAborted();
    return request(path, options);
  };
  const size = select("屏幕分辨率", ["1024x768","1280x720","1600x900"].map(s => [s,s]));
  const idle = select("空闲后休眠", [["0","关闭"],["120","2 分钟"],["300","5 分钟"],["600","10 分钟"]]);
  const retention = select("自动删除休眠快照", [["0","关闭"],["86400","休眠满 1 天"],["604800","休眠满 7 天"]]);
  const info = element("small","单次运行最多 20 分钟。休眠快照保留当前桌面，删除后无法恢复。");
  const pending = "goldenhoop.console.create." + health.installation_id;
  openPanel("创建云电脑",form([size,idle,retention,info], "启动桌面", async () => {
    const metadata = {};
    if (+idle.input.value || +retention.input.value) metadata["desktop.policy"] = "v1";
    if (+idle.input.value) metadata["desktop.idle_seconds"] = idle.input.value;
    if (+retention.input.value) metadata["desktop.retention_seconds"] = retention.input.value;
    const result = await provision(send, {keyName:pending, size:size.input.value, metadata,
      remember: id => { info.textContent = "工作区 " + id; }, progress: message => { info.textContent = message; }});
    if (location.hash !== "#workspaces") location.hash = "workspaces";
    await complete("工作区已创建 · " + result.workspace_id);
  }));
}

async function desktopAction(before, action) {
  const id = uuid(before.workspace_id);
  const path = "v1/workspaces/" + id + "/desktop/" + before.generation;
  if (action === "discard" && !confirm("永久删除工作区 " + id + " 的休眠快照？")) return;
  if (action === "connect") {
    const binding = await request("v1/workspaces/" + id + "/desktop");
    check(binding.sandbox_id === before.sandbox_id && binding.generation === before.generation &&
      binding.transport === "novnc", "桌面已变化，请刷新后连接。");
    const {ticket} = await post(path + "/tickets");
    check(/^[0-9a-f]{64}$/.test(ticket) && ticket !== token, "无效的连接票据。");
    const link = element("a","打开桌面");
    link.href = new URL(path + "/viewer#ticket=" + ticket,root).href;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    link.onclick = () => setTimeout(() => dialog.close(), 0);
    openPanel("接管桌面",link,element("small","连接票据在 60 秒内有效，仅可使用一次。"));
    return;
  }
  await post(path + "/" + action);
  const progress = {hibernate:"正在保存内存和磁盘",resume:"正在校验快照并恢复云电脑",discard:"正在回收快照"};
  notice(progress[action] + "。工作区 " + short(id) + " 的操作可能需要几分钟。");
  const goal = {hibernate:"hibernated",resume:"active",discard:"discarded"}[action];
  const result = await until(async () => {
    const item = await state(request,id);
    const expected = before.generation + Number(action === "resume" && item.phase === "active");
    check(item.generation === expected && !["failed","unavailable"].includes(item.phase),
      "桌面操作未完成 · " + item.phase);
    return item.phase === goal ? item : null;
  }, desktopTransitionMs);
  await complete("工作区 " + short(id) + " · " + labels[result.phase]);
}

// The stock loopback ports are independent origins. Switching opens a new
// page and never forwards this installation's token or session storage.
function pairedInstance(toDesktop) {
  const other = gateway.find(i => !i.active && (i.kind==="desktop")===toDesktop);
  if (other) {
    const link = element("a","打开"+other.label+" ↗","instance-link");
    link.href=other.url;
    link.target="_blank";
    link.rel="noopener noreferrer";
    link.title="在新页面使用 "+other.label+" 的令牌";
    return link;
  }
  const port = toDesktop ? "17892" : "17893";
  if (root.origin !== "http://127.0.0.1:" + (toDesktop ? "17893" : "17892") || root.pathname !== "/") return null;
  const link = element("a",toDesktop ? "打开云电脑实例 ↗" : "打开集群沙箱 ↗","instance-link");
  link.href = "http://127.0.0.1:" + port + "/console/#" + (toDesktop ? "workspaces" : "sandboxes");
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  link.title = "确认已转发端口 " + port + "，在新页面使用对应实例的令牌。";
  return link;
}

function updateSwitch() {
  const cluster = profiles.some(p => p.placement === "kubernetes");
  const desktop = profile("local-firecracker")?.capabilities.includes("memory_snapshot");
  const link = gateway.length > 1 ? instanceTabs() :
    cluster && !desktop ? pairedInstance(true) : desktop && !cluster ? pairedInstance(false) : null;
  if (link && gateway.length > 1) {
    for (const a of link.querySelectorAll("a:not([aria-current])")) a.target = "_blank";
  }
  const slot = byId("switch");
  slot.replaceChildren();
  if (link) slot.append(link);
  slot.hidden = !link;
}

function desktopHelp() {
  const vm = profile("local-firecracker");
  if (!health.worker_ready || vm?.availability === "unavailable") {
    return group("box",element("h2","桌面运行环境尚未就绪"),
      element("p","等待执行服务完成检查，再点右上角的刷新。若仍然不可用，请在桌面服务器上检查服务。"),
      element("code","sudo goldenhoop-desktop doctor"));
  }
  if (vm && !vm.capabilities.includes("memory_snapshot")) {
    return group("box",element("h2","桌面休眠检查未通过"),
      element("p","启动桌面需要保存并恢复内存。请在桌面服务器检查磁盘空间、读写速度和执行服务日志。"),
      element("code","sudo journalctl -u goldenhoop-desktop-worker -n 50"));
  }
  if (gateway.length) {
    const link = pairedInstance(true);
    return group("box",element("h2",link ? "切换到云电脑" : "尚未接入桌面服务"),
      element("p",link ? "此处是沙箱实例。请在新页面使用云电脑令牌登录。" :
        "请在服务器安装可休眠桌面，然后通过管理中心更新 HTTPS 入口。"),link);
  }
  return group("box",element("h2","请连接可休眠桌面实例"),
    element("p","在安装向导的「管理中心 → 查看连接」找到桌面地址。集群和桌面各有自己的地址和令牌。"),
    element("p","从 Windows 连接时，按向导给出的命令转发桌面端口，并保持 SSH 窗口打开。"),
    pairedInstance(true),
    element("small","请核对向导显示的地址。默认桌面入口为 "),
    element("code","http://127.0.0.1:17892/desktop/"));
}

async function desktops() {
  let items;
  try {
    items = await collection("v1/workspaces");
  } catch (error) {
    if (error.status !== 404) throw error;
    return [desktopHelp()];
  }
  if (!items.length && byId("create").hidden) return [desktopHelp()];
  const controls = {active:[["连接","connect"],["休眠","hibernate"]],
    hibernated:[["恢复","resume"],["删除快照","discard"]]};
  const list = rows => table(["工作区","沙箱","代次","状态","操作"],rows.map(d => [
    identifier(d.workspace_id),identifier(d.sandbox_id),"第 "+d.generation+" 代",badge(d.phase),
    group("actions",...(controls[d.phase] || []).map(([name,action]) =>
      button(name,() => desktopAction(d,action),action === "discard" ? "danger" : action === "connect" ? "terminal-action" : "")),
      copyButton("复制 ID",d.workspace_id),button("任务时间轴",() => timeline(d.sandbox_id)),detail("详情",d))
  ]),"还没有云电脑。点右上角的「创建云电脑」，选择分辨率和空闲休眠时间。");
  const current = items.filter(d => !["discarded","unavailable"].includes(d.phase));
  const archived = items.filter(d => ["discarded","unavailable"].includes(d.phase));
  const nodes = [];
  if (byId("create").hidden) nodes.push(desktopHelp());
  else {
    const assigned = new Set(items.map(d => d.sandbox_id));
    const native = (await collection("v1/sandboxes")).filter(b => b.profile==="local-firecracker" &&
      b.cleanup!=="complete" && !assigned.has(b.id));
    if (native.length) {
      const details = group("box",element("h2","有 "+native.length+" 个沙箱正在占用桌面主机资源"),
        element("p","已启动的命令沙箱与云电脑共享容量。可以等待到期，或确认任务完成后在「沙箱」里终止。"));
      for (const box of native) details.append(group("row",element("code",short(box.id)),
        element("span","到期时间 "+date(box.expires_at)),button("查看沙箱",() => {
          sandboxFilter = {query:box.id,state:"current",profile:box.profile};
          location.hash="sandboxes";
        })));
      nodes.push(details);
    }
  }
  if (current.length || !byId("create").hidden) nodes.push(list(current));
  if (archived.length) {
    const history = element("details","","workspace-history");
    history.append(element("summary","已回收或暂不可用 · " + archived.length),list(archived));
    nodes.push(history);
  }
  return nodes;
}

async function capture(box) {
  const result = await post(boxPath(box.id) + "/snapshots",{kind:"rootfs"});
  await operation(result.operation);
  const snapshot = await request("v1/snapshots/" + uuid(result.snapshot.id));
  check(snapshot.state === "ready", "快照尚未就绪。");
  await complete("根文件系统快照已就绪 · " + snapshot.id);
}

async function clone(snapshot, count=1, replay=key()) {
  const original = await request(boxPath(snapshot.source_sandbox_id));
  const target = {profile:original.profile, image:original.image, resources:original.resources, ttl_seconds:600};
  const jobs = await Promise.allSettled(Array.from({length:count}, async (_,i) => {
    const result = await post("v1/snapshots/" + uuid(snapshot.id) + "/restore",{target},replay+"-"+i);
    await operation(result.operation);
    const box = await request(boxPath(result.sandbox.id));
    check(box.id !== original.id && box.state === "running", "分支尚未就绪 · "+box.id);
    return box.id;
  }));
  const ids = jobs.filter(j => j.status === "fulfilled").map(j => j.value);
  const failures = jobs.filter(j => j.status === "rejected").map(j => j.reason.message);
  check(!failures.length,"已就绪 "+ids.join(", ")+" · "+failures.join(" · ")+"。保留原参数重试。");
  await complete("独立根磁盘沙箱已启动 · " + ids.join(", "));
}

function branches(snapshot) {
  const count = field("独立分支数","2","number",{min:1,max:16});
  const replay = key();
  openPanel("并行分叉",form([count,element("small","每个分支从同一磁盘独立启动，有效期 10 分钟。")],"创建分支",async () => {
    count.input.readOnly = true;
    await clone(snapshot, count.input.valueAsNumber, replay);
  }));
}

async function snapshots() {
  const items = await collection("v1/snapshots");
  return [table(["快照","源沙箱","类型","状态","操作"],items.map(s => {
    const actions = group("actions",detail("详情",s));
    if (s.state === "ready" && s.kind === "rootfs") actions.append(button("克隆沙箱",() => clone(s)),
      button("并行分叉",() => branches(s)));
    if (s.state === "ready") actions.append(button("删除",async () => {
      if (!confirm("删除快照 " + s.id + "？")) return;
      await operation(await remove("v1/snapshots/" + uuid(s.id)));
      await complete("快照已回收");
    },"danger"));
    return [identifier(s.id),identifier(s.source_sandbox_id),s.kind,badge(s.state),actions];
  }))];
}

async function templates() {
  const items = await collection("v1/templates");
  const rows = items.map(t => {
    const path = "v1/templates/" + uuid(t.id);
    const buttons = group("actions",detail("详情",t));
    if (t.current_version && t.state === "active") buttons.append(button("创建沙箱",async () => {
      const result = await post(path + "/allocations",{version_id:t.current_version});
      await operation(result.operation);
      await complete("已分配沙箱 · " + result.sandbox.id);
    }));
    if (t.state === "active") buttons.append(button("发布版本", async () => {
      const roots = (await collection("v1/snapshots")).filter(s => s.kind === "rootfs" && s.state === "ready");
      check(roots.length, "请先在“快照”中创建根文件系统快照，等状态变为“就绪”后再发布。");
      const source = select("根文件系统快照",roots.map(s => [s.id,
        date(s.created_at) + " · 源沙箱 " + short(s.source_sandbox_id) + " · 快照 " + short(s.id)]));
      const replay = key();
      openPanel("发布模板版本", form([source],"发布",async () => {
        const snapshot = roots.find(s => s.id === source.input.value);
        const box = await request(boxPath(snapshot.source_sandbox_id));
        const defaults = {profile:box.profile, image:box.image, resources:box.resources,ttl_seconds:600};
        const release = await post(path + "/versions", {snapshot_id:snapshot.id, definition:{defaults},
          expected_current:t.current_version},replay);
        await operation(release.operation);
        await complete("模板版本已发布 · " + release.version.id);
      }));
    }),button("停用模板",async () => {
      if (!confirm("停用模板 " + t.name + "？停用后将无法用它创建新沙箱。")) return;
      await operation(await remove(path));
      await complete("模板已停用");
    },"danger"));
    return [t.name,t.current_version ? identifier(t.current_version) : "—",badge(t.state),buttons];
  });
  const start = button("新建模板", () => {
    const name = field("模板名称");
    const replay = key();
    openPanel("新建模板",form([name],"创建",async () => {
      const result = await post("v1/templates",{name:name.input.value.trim()},replay);
      await operation(result.operation);
      await complete("模板已创建，请选择快照发布版本。");
    }));
  });
  const sources = await imageSources();
  const available = profiles.filter(p => p.availability === "available");
  const choices = available.flatMap(p => imageChoices(p,sources).map(row => ({...row,profile:p.id})));
  const result = [
    group("section-title",element("h2","可选镜像"),available.length ? button("创建沙箱",() => createSandbox(),"primary") : null),
    table(["镜像","运行环境","完整引用","操作"],choices.map(({value,profile:id,label}) => [
      label,runtimeName(id),group("image-ref",element("code",value),copyButton("复制",value)),
      button("使用镜像",() => createSandbox({profile:id,image:value}))
    ]),"没有匹配当前运行环境的镜像记录。请先在执行主机准备镜像。")
  ];
  if (available.some(p => p.id === "local-gvisor")) {
    const instructions = element("details","","box catalog");
    instructions.append(element("summary","准备本机开发环境"),
      element("p","先在执行主机运行构建命令。只有已准备的镜像才能创建沙箱。"),
      table(["模板","环境","准备方式","操作"],catalog.map(([name,description]) => {
        const command = "goldenhoop catalog build " + name;
        return [name,description,element("code",command),group("actions",
          copyButton("复制命令",command),button("已构建，使用",() =>
            createSandbox({profile:"local-gvisor",image:"goldenhoop-env/"+name+":1"})))];
      })));
    result.push(instructions);
  }
  if (sources.desktop && profile("local-firecracker")?.capabilities.includes("memory_snapshot")) {
    result.push(group("box row",element("strong","云电脑 · XFCE 桌面"),button("前往云电脑",() => {location.hash="workspaces";})));
  }
  result.push(group("section-title",element("h2","我的模板"),start),
    table(["模板","当前版本","状态","操作"],rows,"暂无模板。可用就绪的根文件系统快照发布模板版本。"));
  return result;
}

function poolProfiles() {
  return profiles.filter(p => p.availability === "available" && p.capabilities.includes("warm_pool"));
}

function newPool(sources) {
  const available = poolProfiles();
  check(available.length,"没有可预热的运行环境。");
  const runtime = runtimeSelect(available);
  const image = imagePicker(sources,{pool:true});
  const hint = element("small");
  const count = Array.from({length:8},(_,i) => [String(i+1),(i+1)+" 个"]);
  const idle = select("最多保留",count);
  const minimum = select("至少保留",count);
  const forecast = select("需求预测",[["1m","最近一分钟领取数"],["5m","近一分钟和五分钟均值取较大值"]]);
  let replay,lastBody;
  function constrain() {
    if (+minimum.input.value > +idle.input.value) minimum.input.value = idle.input.value;
    for (const item of minimum.input.options) item.disabled = +item.value > +idle.input.value;
    forecast.label.hidden = minimum.input.value === idle.input.value;
  }
  function update() {
    const p = profile(runtime.input.value);
    const desktop = p.id === "local-firecracker";
    image.reset(p);
    idle.input.value = desktop ? "1" : "2";
    minimum.input.value = "1";
    constrain();
    hint.textContent = desktop
      ? "从实例默认镜像启动。领取时至少剩余 10 分钟，请为正常创建和恢复保留资源。"
      : "按领取量和节点余量补充。最少与最多数量相同时保持固定数量，已领取的沙箱不会再次分配。";
  }
  idle.input.onchange = minimum.input.onchange = constrain;
  runtime.input.onchange = update;
  update();
  openPanel("创建预热池",form([runtime,image,group("resource-fields",idle.label,minimum.label),forecast,hint],"创建预热池",async () => {
    const session = lifetime.signal;
    const p = profile(runtime.input.value);
    const desktop = p.id === "local-firecracker";
    const source = image.value();
    check(usableImage(p,source,true),"请选择预热镜像，或填写该运行环境要求的完整摘要。");
    check(!desktop || source === sources.desktop?.image,"桌面默认镜像不可用。请检查云电脑实例。");
    const template = {profile:p.id,image:source,ttl_seconds:desktop ? 1200 : 900, metadata:{},
      resources:desktop ? {cpu_millis:1000,memory_bytes:536870912,pids:256} :
        {cpu_millis:250,memory_bytes:402653184,pids:p.id === "kubernetes-gvisor" ? p.max_resources.pids : 256},
      required_capabilities:desktop ? ["commands","files","memory_snapshot","network_isolation"] : ["commands","files"]};
    if (+minimum.input.value < +idle.input.value) {
      template.metadata["goldenhoop.pool.min_idle"] = minimum.input.value;
      if (forecast.input.value === "5m") template.metadata["goldenhoop.pool.forecast"] = "5m";
    }
    const spec = {template,idle_replicas:Number(idle.input.value),min_remaining_seconds:desktop ? 600 : 120};
    const encoded = JSON.stringify(spec);
    if (encoded !== lastBody) { lastBody = encoded; replay = key(); }
    const pool = await post("v1/sandbox-pools",spec,replay);
    session.throwIfAborted();
    await complete("已提交预热池 · " + short(pool.id));
  }));
}

function nodeMemory(value) {
  const match = /^(\d+)(Ki|Mi|Gi)$/.exec(value);
  if (!match) return value;
  const units = { Ki:1024, Mi:1024 ** 2, Gi:1024 ** 3 };
  const text = element("span",bytes(Number(match[1]) * units[match[2]]));
  text.title = value;
  return text;
}

async function cluster() {
  const clusterScope = health?.instances?.find(i=>i.kind==="cluster") || accountScope();
  const [pools, nodes, boxes, quota] = await Promise.all([
    collection("v1/sandbox-pools"), request("v1/nodes"), collection("v1/sandboxes"), request(scoped("v1/quota",clusterScope))
  ]);
  const enabled = poolProfiles().length > 0;
  const sources = enabled ? await imageSources({pools,boxes}) : null;
  const rows = pools.map(pool => {
    const path = "v1/sandbox-pools/" + uuid(pool.id);
    const actions = group("actions",detail("详情",pool));
    const desktop = pool.spec.template.profile === "local-firecracker";
    const keyName = "goldenhoop.console.pool." + health.installation_id + "." + pool.id;
    if (desktop && (pool.ready || sessionStorage.getItem(keyName))) {
      actions.append(button("领取并打开云电脑",async () => {
        const session = lifetime.signal;
        const send = (...args) => { session.throwIfAborted(); return request(...args); };
        const result = await provision(send,{keyName,poolId:pool.id,
          remember:id => notice("工作区 " + id),progress:message => notice(message)});
        session.throwIfAborted();
        location.hash = "workspaces";
        notice("请连接云电脑 " + result.workspace_id);
      }));
    }
    if (!desktop && (pool.ready || sessionStorage.getItem(keyName))) {
      actions.append(button("领取沙箱",async () => {
        const session = lifetime.signal;
        const pending = sessionStorage.getItem(keyName) || key();
        sessionStorage.setItem(keyName,pending);
        const claim = await post(path + "/claims",undefined,pending);
        session.throwIfAborted();
        check(claim.pool_id === pool.id && uuid(claim.allocation.sandbox.id), "预热池领取结果不匹配。");
        sessionStorage.removeItem(keyName);
        await complete("已领取 · " + claim.allocation.sandbox.id);
      }));
    }
    if (!pool.retired_at) {
      actions.append(button("停用预热池",async () => {
        if (confirm("停止补充该池并回收空闲实例？")) {
          await remove(path);
          await complete("已停止补充沙箱。请刷新查看空闲沙箱的清理进度。");
        }
      },"danger"));
    }
    return [identifier(pool.id),pool.spec.template.profile,String(pool.spec.idle_replicas),String(pool.ready),String(pool.starting),
      String(pool.collecting),String(pool.claimed),actions];
  });
  const inventory = nodes.enabled ? table(["节点","状态","可调度 CPU","内存","GPU","KVM 设备","运行时处理器","空闲等级","资源压力"],
    nodes.items.map(n => [n.name,badge(n.ready ? (n.cordoned ? "已封锁" : "ready") : "unavailable"),
      n.cpu,nodeMemory(n.memory),n.gpus,n.kvm,n.handlers.join(", ") || "未上报",n.capacity_tier || "未测量",
      n.pressure?.join(", ") || "—"])) :
    group("box empty","当前实例未配置节点观察凭据。");
  const samples = nodes.items.filter(n => n.ready && !n.cordoned && !n.pressure?.length &&
    n.estimate?.cpu_millis === 1000 && n.estimate.memory_mib === 1024 && n.capacity_tier !== "unknown");
  const slots = samples.reduce((total,n) => total+n.estimate.slots,0);
  const isCluster = profiles.some(p => p.placement==="kubernetes");
  const active = boxes.filter(b => b.cleanup !== "complete" && (!isCluster || b.profile.startsWith("kubernetes-")));
  const card = (title,value) => group("card",element("small",title),element("strong",value));
  const capacity = group("cards",card("运行中",active.filter(b => b.state==="running").length),
    card("等待与启动",active.filter(b => ["pending","starting"].includes(b.state)).length),
    card("预热就绪",pools.reduce((total,p) => total+p.ready,0)),
    samples.length ? card("节点预计余量",slots) : null,
    card("配额剩余",reservable(quota)),
    samples.length ? card("预计可申请",Math.min(slots,reservable(quota))) : null);
  const details = isCluster ? [element("h2","节点可分配资源"),inventory] : [];
  return [capacity,element("small","按 1 核、1 GiB、256 个进程估算配额。" +
      (samples.length ? "两分钟内的样本覆盖 "+samples.length+" 个可调度节点。" : "实际可用数量还取决于运行环境。")),
    ...details,element("h2","运行时与调度位置"),runtimeTable(),
    group("row",element("h2","预热池"),enabled ? button("新建预热池",() => newPool(sources)) : null),
    table(["资源池","运行环境","上限","就绪","启动","回收","累计领取","操作"],rows)];
}

async function keys() {
  const session = lifetime.signal, member = accountScope();
  const [boxes,events] = await Promise.all([collection(scoped("v1/sandboxes",member)).catch(error => {
    if (error.status === 403) return [];
    throw error;
  }),recentAudit(member)]);
  session.throwIfAborted();
  const grant = select("权限", [["read","只读"],["read,execute","读取和执行"],["read,write,execute","读写和执行"]]);
  const live = boxes.filter(b => b.cleanup !== "complete" && !["terminated","failed","stopping"].includes(b.state));
  const target = optionList("授权范围",[
    ...live.map(b => ({value:b.id,label:boxName(b),note:"只授权此沙箱 · "+b.id})),
    {value:"all",label:"整个实例（所有沙箱）",note:"此密钥对当前和以后创建的沙箱都生效。"}
  ],{manual:"指定其他沙箱 ID",search:"搜索沙箱、镜像或运行环境"});
  const hours = quantity("有效期","小时",[[1,"1 小时"],[8,"8 小时"],[24,"1 天"],[168,"7 天"],[720,"30 天"]],24);
  hours.limits(720);
  const choices = new Map([...sessionKeys].filter(([,port])=>port===(member?.port || 0)).map(([value])=>[value,"本次签发"]));
  for (const e of events) {
    if (e.action === "key_create" && e.phase === "created" && e.target_id) choices.set(e.target_id,date(e.timestamp));
    if (e.action === "key_revoke" && e.phase === "revoked") choices.delete(e.target_id);
  }
  const id = optionList("最近签发的密钥",[...choices].reverse().map(([value,when]) => ({
    value,label:when+" · "+short(value),note:value
  })),{manual:"输入其他密钥 ID",hint:"这里只需要密钥 ID，请勿输入令牌。",search:"搜索密钥 ID"});
  const create = form([grant,target,hours],"签发密钥", async () => {
    const scope = target.value();
    const resources = scope === "all" && target.input.value === "all" ? "all" : {sandboxes:[uuid(scope)]};
    if (resources === "all" && !confirm("确认对整个实例授权？该权限将覆盖所有沙箱。")) return;
    const expires_at = new Date(Date.now() + hours.value() * 3600000).toISOString();
    const issued = await request(scoped("v1/api-keys",member),{method:"POST",body:{
      permissions:grant.input.value.split(","),resources,expires_at}});
    session.throwIfAborted();
    const issuedId = uuid(issued.key.id);
    sessionKeys.set(issuedId,member?.port || 0);
    openPanel("新令牌仅显示一次",element("small","密钥 ID 用于查询和撤销。令牌用于登录，请妥善保管。"),
      group("row",element("code",issuedId),copyButton("复制 ID",issuedId)),
      element("pre",issued.token),copyButton("复制令牌",issued.token));
    await refresh();
  });
  const inspect = form([id],"检查密钥",async () => {
    const keyId = uuid(id.value());
    const path = scoped("v1/api-keys/" + keyId,member);
    const data = await request(path);
    session.throwIfAborted();
    check(data.id === keyId,"密钥记录与所选 ID 不一致。");
    const actions = group("actions",copyButton("复制 ID",keyId));
    if (!data.revoked_at) actions.append(button("撤销密钥",async () => {
      if (confirm("撤销 " + data.id + "？使用它的连接将失去访问权限。")) {
        const record = await remove(path);
        session.throwIfAborted();
        check(record.revoked_at, "服务尚未确认撤销。");
        sessionKeys.delete(keyId);
        await complete("已撤销密钥 · " + data.id);
      }
    },"danger"));
    openPanel("密钥权限",element("pre",JSON.stringify(data,null,2)),actions);
  });
  return [...(member ? [group("section-title",scopePicker("管理哪套服务的密钥"),element("small","新密钥只授权所选服务。"))] : []),
    group("box",element("h2","签发访问密钥"),create), group("box",element("h2","查询与撤销"),inspect)];
}

async function audit() {
  const member = accountScope();
  const list = group("");
  let after = 0, through;
  const history = [];
  const more = button("加载下一页", load);
  async function load() {
    const query = new URLSearchParams({after,limit:100});
    if (through != null) query.set("through",through);
    const page = await request(scoped("v1/audit?" + query,member));
    through ??= page.through_sequence;
    check(through === page.through_sequence, "审计记录范围已改变。");
    after = page.next_after;
    more.hidden = after == null;
    history.push(...page.items);
    list.replaceChildren(table(["序号","时间","主体","操作","阶段","HTTP","记录"],history.map(e =>
      [String(e.sequence),date(e.timestamp),e.actor,e.action,e.phase,String(e.http_status ?? "—"),detail("查看",e)])));
  }
  await load();
  return [...(member ? [scopePicker("查看哪套服务的记录")] : []),list,group("actions",more)];
}

function settings() {
  const seconds = select("自动刷新", [["0","手动"],["15","15 秒"],["60","1 分钟"]]);
  seconds.input.value = String(intervalSeconds);
  seconds.input.onchange = () => {
    intervalSeconds = Number(seconds.input.value);
    schedule();
  };
  return [group("box",element("h2","当前连接"),
    ...[["API",root.href],["安装 ID",health.installation_id],["服务版本",health.version],
      ["Worker",health.worker_ready ? "就绪" : "等待注册"]].map(([label,value]) => group("row",label,element("code",value)))),
    group("box",element("h2","本次会话"),seconds.label),
    group("box",element("h2","MCP 客户端"),
      element("small","在客户端设置 GOLDENHOOP_API_TOKEN。可在 API 密钥中限定权限和有效期。"),
      element("pre",JSON.stringify({mcpServers:{goldenhoop:{command:"goldenhoop",args:["--endpoint",root.href,"mcp"]}}},null,2)),
      element("code","goldenhoop mcp --check  ·  goldenhoop mcp --clients"))];
}

let sandboxFilter = {query:"",state:"current",profile:""};
async function sandboxes() {
  const boxes = await collection("v1/sandboxes");
  const search = field("搜索",sandboxFilter.query,"search",{required:false,placeholder:"沙箱 ID、镜像或运行环境"});
  const status = select("状态",[["current","当前沙箱"],["running","运行中"],["attention","需关注"],["past","已回收"],["all","全部记录"]]);
  status.input.value = sandboxFilter.state;
  const names = [...new Set(boxes.map(b => b.profile))];
  const runtime = select("运行环境",[["","全部环境"],...names.map(id => [id,runtimeName(id)])]);
  runtime.label.hidden = names.length < 2;
  if (names.length > 1 && names.includes(sandboxFilter.profile)) runtime.input.value = sandboxFilter.profile;
  const area = group("");
  const count = element("small");
  function draw() {
    const q = search.input.value.trim().toLowerCase();
    sandboxFilter = {query:search.input.value,state:status.input.value,profile:runtime.input.value};
    const shown = boxes.filter(b => {
      if (runtime.input.value && b.profile !== runtime.input.value) return false;
      if (status.input.value === "current" && b.cleanup === "complete") return false;
      if (status.input.value === "running" && b.state !== "running") return false;
      if (status.input.value === "attention" && !["failed","unknown"].includes(b.state)) return false;
      if (status.input.value === "past" && b.cleanup !== "complete") return false;
      return [b.id,b.image,imageName(b.image),b.profile,runtimeName(b.profile)].some(v => v?.toLowerCase().includes(q));
    }).sort((a,b) => Date.parse(b.created_at)-Date.parse(a.created_at));
    count.textContent = "显示 " + shown.length + " / " + boxes.length;
    area.replaceChildren(sandboxTable(shown,boxes.length ? "没有符合条件的沙箱。可选「全部记录」或清空筛选条件。" : undefined));
  }
  const clear = button("重置",() => {
    search.input.value = runtime.input.value = "";
    status.input.value = "all";
    draw();
  });
  search.input.oninput = status.input.onchange = runtime.input.onchange = draw;
  draw();
  return [group("box sandbox-search",search.label,status.label,runtime.label,group("actions",clear,count)),area];
}

const views = {
  overview, sandboxes,
  workspaces:desktops, snapshots, templates, cluster, evaluation: () => evaluation({button,form,openPanel}), keys, audit, settings
};
let intervalSeconds = 0;
let timer;
function schedule() {
  clearTimeout(timer);
  if (intervalSeconds && token) timer = setTimeout(() => {
    if (document.hidden || dialog.open || !["#overview","#cluster","#workspaces",""].includes(location.hash)) schedule();
    else refresh();
  },intervalSeconds * 1000);
}

async function refresh() {
  if (!token) return;
  const view = ++activeView;
  const route = location.hash.slice(1);
  const name = Object.hasOwn(views,route) ? route : "overview";
  for (const link of links) {
    if (link.hash === "#" + name) {
      byId("heading").textContent = link.textContent;
      link.setAttribute("aria-current","page");
    } else link.removeAttribute("aria-current");
  }
  const create = byId("create");
  create.textContent = name === "workspaces" ? "＋ 创建云电脑" : "＋ 创建沙箱";
  create.onclick = () => perform(create,() => name === "workspaces" ? newDesktop() : createSandbox());
  create.hidden = !["overview","sandboxes"].includes(name);
  content.setAttribute("aria-busy","true");
  notice("");
  try {
    const [identity, runtimes] = await Promise.all([request("healthz"),request("v1/profiles").catch(error => {
      if (error.status === 503) return [];
      throw error;
    })]);
    if (view !== activeView) return;
    check(identity.installation_id === health.installation_id, "实例身份已变化，请重新连接。");
    health = identity;
    profiles = runtimes;
    updateSwitch();
    if (name === "workspaces" && health.worker_ready) {
      const vm = profile("local-firecracker");
      if (vm?.availability === "available" && vm.capabilities.includes("memory_snapshot")) {
        const defaults = await request("desktop/defaults.json").catch(error => {
          if (error.status === 404) return null;
          throw error;
        });
        if (view !== activeView) return;
        create.hidden = !/^sha256:[0-9a-f]{64}$/.test(defaults?.image);
      }
    }
    byId("version").textContent = "v" + identity.version;
    const placement = health.instances ? "统一控制台" : profiles.some(p => p.placement === "kubernetes") ? "集群实例" :
      profile("local-firecracker")?.capabilities.includes("memory_snapshot") ? "桌面实例" : "当前实例";
    byId("identity").textContent = placement + " · " + location.host + " · " + (health.worker_ready ? "已连接" : "等待执行服务");
    byId("identity").classList.toggle("online", health.worker_ready);
    const nodes = await views[name]();
    if (view === activeView) content.replaceChildren(...nodes);
  } catch (error) {
    if (view === activeView) {
      content.replaceChildren();
      notice(error.message,true);
    }
  } finally {
    if (view === activeView) {
      content.removeAttribute("aria-busy");
      schedule();
    }
  }
}

function disconnect() {
  if (dialog.open) dialog.close();
  sessionExecutions.clear();
  sessionKeys.clear();
  managedPort = "";
  lifetime.abort();
  lifetime = new AbortController();
  activeView++;
  clearTimeout(timer);
  token = "";
  profiles = [];
  sandboxFilter = {query:"",state:"current",profile:""};
  updateSwitch();
  overviewFilter = "active";
  setMenu(false);
  health = undefined;
  body.replaceChildren();
  content.replaceChildren();
  byId("shell").hidden = true;
  byId("login").hidden = false;
  byId("secret").value = "";
  byId("loginError").textContent = "";
}

byId("authenticate").onsubmit = async event => {
  event.preventDefault();
  const submit = event.currentTarget.querySelector("button");
  submit.disabled = true;
  token = byId("secret").value.trim();
  byId("secret").value = "";
  try {
    check(window.isSecureContext,"远程连接控制台需要 HTTPS。");
    health = await request("healthz");
    uuid(health.installation_id);
    byId("shell").hidden = false;
    byId("login").hidden = true;
    await refresh();
  } catch (error) {
    disconnect();
    byId("loginError").textContent = error.message;
  } finally { submit.disabled = false; }
};
byId("endpoint").textContent = root.href;
byId("authenticate").querySelector("button").disabled = false;
const other = pairedInstance(true) || pairedInstance(false);
if (gateway.length) {
  const current = gateway.find(i => i.active);
  byId("endpoint").textContent = location.host + " · " + (current?.label || "实例");
  if (gateway.length>1 && current) {
    byId("endpoint").before(instanceTabs());
    byId("secret").placeholder = "使用"+current.label+"的令牌";
    byId("authenticate").append(element("small","各实例令牌独立。请先选择要连接的服务。"));
  }
} else if (other) {
  const switcher = group("login-switch",element("small","两个实例使用独立令牌，请核对转发端口。"),other);
  byId("authenticate").append(switcher);
}
byId("close").onclick = () => dialog.close();
dialog.onclose = () => {
  body.replaceChildren();
  const cleanup = closePanel;
  closePanel = undefined;
  if (cleanup) Promise.resolve(cleanup()).catch(error => { if (token) notice(error.message, true); });
};
byId("logout").onclick = disconnect;
byId("refresh").onclick = refresh;
window.addEventListener("hashchange", () => {
  if (dialog.open) dialog.close();
  refresh();
});
window.addEventListener("pagehide", disconnect);
