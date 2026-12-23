import { badge, bytes, date, element, field, group, identifier, labels, select, short, table } from "./ui.js";
import { projectCenter } from "./projects.js";
import { jobBoard } from "./jobs.js";
import { navigation,decorate } from "./navigation.js";
import { operationCenter } from "./operations.js";
import { workspaceUI } from "./workbench.js";
import { launchForm,variableFields } from "./launch.js";
import { developmentCenter } from "./projects.js";
import { evaluation } from "./evaluation.js";
import { panelNavigation } from "./panels.js";
import { clusterInventory, snapshotView, overviewMonitor, liveCapacity } from "./inventory.js";
import { skillView, skillLink } from "./skill.js";
import {manageResources,estimateCards} from "./capacity.js";
import { quotaPanel, reservable } from "./quota.js";
import { check, desktopTransitionMs, provision, state, until as poll, uuid } from "./provision.js";

import { boxName, catalog, imageChoices, imageName, imagePicker, optionList, quantity, runtimeName, ttlChoices, usableImage } from "./choices.js";

const byId = id => document.getElementById(id);
const root = new URL("../", location.href);
const instanceLabels = {cluster:"集群沙箱",desktop:"云电脑",sandbox:"单机沙箱"};
let accountsAvailable=false;
let loginProof=null;
if(/^#(activate|reset)=[a-f0-9]{32}\.[a-f0-9]{64}$/.test(location.hash)){
  const [action,code]=location.hash.slice(1).split("=");
  loginProof={action,code};
  history.replaceState(null,"",location.pathname);
}
const gateway = await gatewayInstances();
async function gatewayInstances() {
  if (location.protocol !== "https:" || !/^\/(i\/\d+\/)?$/.test(root.pathname)) return [];
  try {
    const response = await fetch(new URL("console/instances.json",root),
      {cache:"no-store",credentials:"omit",redirect:"error",signal:AbortSignal.timeout(5000)});
    if (!response.ok) return [];
    const items = await response.json();
    if (items?.unified === true) {
      accountsAvailable=items.accounts===true;
      byId("secret").placeholder = "管理员令牌或 API 密钥";
      byId("secret").parentElement.firstChild.textContent = "访问令牌";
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
decorate();
const navToggle = byId("navToggle");
function setMenu(open) {
  navToggle.setAttribute("aria-expanded", String(open));
  navToggle.textContent = open ? "收起" : "菜单";
}
navToggle.onclick = () => setMenu(navToggle.getAttribute("aria-expanded") !== "true");
document.querySelector("#shell .brand").addEventListener("click",()=>setMenu(false));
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
let access=null, workbench;
function accountScope() {
  return health?.instances?.[0];
}

function memberLabel(i) {
  if (health.shared_control) return "集群共享配额";
  if (health.kubernetes_only) return i.kind==="desktop"?"云电脑":"命令与开发沙箱";
  const repeated = health.instances.filter(v => v.kind === i.kind).length > 1;
  return instanceLabels[i.kind] + (repeated ? " · " + i.port : "");
}

function scoped(path, member = accountScope()) {
  return member && !health?.shared_control ? "i/" + member.port + "/" + path : path;
}

function ownerFor(profileId) {
  return health?.instances?.find(i => i.profiles.includes(profileId));
}


let activeView = 0;
let lifetime = new AbortController();
// Keep transient acknowledgements in the active top layer. A refresh may
// replace the entire list while an operation is still in flight.
const activity = element("div",null,"activity");
activity.setAttribute("role","status");
activity.setAttribute("aria-live","polite");
activity.setAttribute("aria-atomic","true");
document.body.append(activity);
const panels = panelNavigation(dialog,activity,error => { if (token) notice(userMessage(error),true); });
const openPanel = panels.open;
let noticeTimer, elapsedTimer, revision=0;
function notice(message, error=false, pending=false) {
  ++revision;
  clearTimeout(noticeTimer);
  clearInterval(elapsedTimer);
  const parent=dialog.open ? dialog : document.body;
  if (activity.parentNode!==parent) parent.append(activity);
  activity.className="activity "+(error?"failure":pending?"working":"success");
  activity.textContent=message;
  if (message && pending) {
    const since=performance.now();
    const elapsed=element("span","0 秒","elapsed");
    elapsed.setAttribute("aria-hidden","true");
    activity.append(elapsed);
    elapsedTimer=setInterval(()=>{
      elapsed.textContent=Math.floor((performance.now()-since)/1000)+" 秒";
    },1000);
  } else if (message) noticeTimer=setTimeout(()=>activity.replaceChildren(),error?8500:4600);
}

function userMessage(error) {
  if (error.status===401) return "登录已失效，请重新连接控制台。";
  if (error.status===403) return "当前令牌没有此操作的权限。请核对授权范围。";
  if (error.status===409 && /snapshot.*retained|restore a hibernated desktop/i.test(error.message)) return "快照仍被占用，请先查看来源沙箱和恢复点。";
  if (error.status===409 && /desktop sandbox|workspace generation/.test(error.message)) {
    return "桌面实例已停止或发生变化，请回到沙箱列表核对最新状态。";
  }
  if (error.name==="TimeoutError") return "服务响应超时。请刷新查看进度，已提交的操作可能仍在执行。";
  if (error instanceof TypeError && /fetch/i.test(error.message)) return "连接中断。请检查网络，刷新核对操作结果。";
  const known=[
    [/Project has active or retained/i,"仍有在用资源。请查看项目删除清单，处理完成后重试。"],
    [/Windows data disk not mounted/i,"尚未确认 GH-Projects 数据盘已挂载，请启动 Windows 后重新检查。"],
    [/Windows data disk file changed/i,"文件或目录已变化，请刷新列表再操作。"],
    [/Data disk folder not empty/i,"文件夹里还有内容，请先移走或删除其中的文件。"],
    [/Windows data disk file busy/i,"Windows 未完成操作。请检查文件是否被占用、盘内剩余空间和文件名。"],
    [/Project image still linked/i,"这个版本仍有关联项目，须先解除项目引用。回收站内的项目也会保留引用。"],
    [/Project image still in use/i,"项目中还有沙箱或保留盘使用这个版本，请先处理关联资源。"],
    [/Project sandbox limit/i,"当前项目的运行名额已用完。请先释放环境或联系项目负责人调整。"],
    [/Project name already used/i,"你已拥有同名项目，请检查回收站或更换名称。"],
    [/Another member is responsible/i,"任务已交给其他成员，请刷新确认。"],
    [/The project changed or is busy/i,"项目已更新，请刷新后核对再操作。"],
    [/CI requires an offline/i,"流水线需要使用新建的离线环境，并在成功后自动释放。"],
    [/desktop screenshot/i,"请检查桌面截屏权限和当前实例状态。"],
    [/workflow trigger/i,"流水线授权已过期或已被撤销。"],
    [/project permission/i,"当前账号在这个项目空间没有所需权限。"],
    [/project, file or test not found/i,"项目、文件或测试已移除，或访问权已变更。"],
    [/project name already used/i,"已有同名项目，请换一个名称。"],
    [/file version already exists/i,"同一路径已有这个版本，请更换版本号。"],
    [/file and folder names conflict/i,"文件或文件夹名称冲突，请检查保存路径。"],
    [/folder is not empty/i,"请先移走或删除文件夹内的内容。"],
    [/pinned by a running workflow/i,"分发或测试仍在使用这个版本，任务完成后才能删除。"],
    [/public desktop file|public windows desktop/i,"请核对公共桌面的文件名、大小以及 Windows 文件服务状态。"],
    [/project storage or task quota/i,"已达到存储或任务配额，请清理文件或等待其他任务完成。"],
    [/agent cannot stream/i,"该环境的文件接口无法处理此大小，请查看收发能力。"],
    [/native snapshot requires/i,"请使用已获快照授权的临时 Windows 桌面。"],
    [/automatic commands require/i,"自动执行需要受管镜像。仅桌面环境请选择人工测试或文件校验。"],
    [/collect the linked output/i,"收集结果失败，已暂停停止操作。请在「文件与存储」检查输出路径或解除关联。"],
    [/project file service unavailable/i,"项目存储暂时不可用，请重试或联系管理员。"],
    [/input files|distinct file names/i,"请选取名称不同的输入文件。"],
    [/file digest or length mismatch/i,"文件校验失败，请重新选择文件并上传。"],
    [/request key already used/i,"提交内容已变化，请关闭后重新打开操作窗口。"],
    [/Image file exceeds upload limit/,"镜像文件超过单文件上限，请核对镜像管理中的限额。"],
    [/Virtual disk capacity/,"展开后的系统盘超过虚拟磁盘容量上限。压缩文件不会改变虚拟容量。"],
    [/Not enough shared disk space/,"节点磁盘空间不足。需为上传、临时副本和系统盘保留空间。"],
    [/QEMU staging budget exceeded/,"上传空间不足。请先完成或取消其他导入。"],
    [/No Ready KVM node with the required Windows/,"没有就绪的节点支持所需的 Windows 虚拟时钟和中断功能。"],
    [/Online execution requires/,"此密钥没有当前沙箱的联网执行权限。请让所有者签发绑定本次运行的联网权限。"],
    [/Workspace checksum|Saved file checksum/i,"归档校验不一致。请保留原沙箱，在保存记录中检查其他版本。"],
    [/Connection was revoked|service connection target/,"服务凭据已撤销或变更，请移除旧引用并重新选择。"],
    [/Name or revision changed/,"名称已存在或版本已变化，请刷新后重新选择。"],
    [/Sandbox name or launch key/,"同名沙箱或请求已存在。请回到沙箱列表继续，或更换名称。"],
    [/Pairing or sandbox generation|Workspace version changed/i,"授权、运行实例或版本已经变化，请刷新后重新核对。"],
    [/Workspace busy|Sandbox busy|launch in progress/,"沙箱正在执行上一项操作，可在后台操作中查看进度。"],
    [/variable|non-secret|credentials or proxy/i,"环境变量名或值不符合要求，敏感信息请使用凭据绑定。"],
    [/Waiting for the graphical|Display service|Graphical session/i,"桌面服务尚未就绪，请查看此沙箱的执行记录并重试。"],
    [/Finish running commands|stop.*terminal/i,"保存前请结束正在运行的命令并关闭终端。"],
    [/Project archive not saved/i,"有文件无法读取或正在写入。沙箱已保留，请在执行记录查看归档错误后重试。"],
    [/Workspace archive|storage budget/i,"项目归档超出容量。原沙箱仍在，请先清理缓存或下载重要文件。"],
    [/Sandbox generation|Environment or sandbox changed|Workspace session changed/,"当前运行实例或设置已变化，请刷新后再操作。"],
    [/Workspace operation did not finish|Unable to allocate/i,"启动或保存未完成，请检查配额、节点和沙箱状态。"],
    [/quota_exceeded|quota exceeded|capacity is reserved/i,"可用资源不足，请先停止闲置实例或调整申请。"]
  ];
  const match=known.find(([pattern])=>pattern.test(error.message||""));
  return match?.[1]||error.message || "操作未完成，请刷新检查服务状态。";
}

async function confirmAction(message, accept="确认") {
  const session=lifetime.signal;
  const modal=element("dialog",null,"confirmation");
  const cancel=element("button",accept==="取消复制"?"继续复制":"取消");
  cancel.autofocus=true;
  const yes=element("button",accept,"confirm-action");
  const title=element("h2","确认"+accept);
  title.id="confirmTitle";
  modal.setAttribute("aria-labelledby",title.id);
  modal.append(title,element("p",message),group("actions",cancel,yes));
  document.body.append(modal);
  const result=await panels.confirm(modal,cancel,yes);
  session.throwIfAborted();
  if (!result) notice(accept==="取消复制"?"已保留原任务":"已取消"+accept);
  else notice("正在"+accept+"…",false,true);
  return result;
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
  panels.remember(button);
  const session=lifetime.signal;
  const label=button.textContent.trim().replace(/^＋\s*/,"");
  const started=revision;
  const delay=setTimeout(()=>{
    if (started===revision && !session.aborted && !document.querySelector(".confirmation[open]")) {
      notice("正在处理「"+label+"」…",false,true);
    }
  },350);
  button.disabled=true;
  button.setAttribute("aria-busy","true");
  byId("dialogError").textContent="";
  try {
    await callback();
  } catch (error) {
    if (error.name!=="AbortError" && !session.aborted && token) {
      const message=userMessage(error);
      if (dialog.open && dialog.contains(button)) byId("dialogError").textContent=message;
      notice(message,true);
    }
  } finally {
    clearTimeout(delay);
    button.removeAttribute("aria-busy");
    button.disabled=false;
    if (!session.aborted && revision===started+1 && activity.classList.contains("working")) notice("");
  }
}

function button(text, callback, style = "") {
  const control = element("button", text, style);
  control.type = "button";
  control.addEventListener("click", () => perform(control, callback));
  return control;
}

function form(fields, title, callback) {
  const form = element("form");
  const submit = element("button", title, "primary");
  const cancel = element("button","取消","form-cancel");
  cancel.type = "button";
  cancel.onclick = panels.back;
  form.method="post";form.setAttribute("aria-label",title);
  form.append(...fields.map(f => f.label || f), group("form-actions",cancel,submit));
  form.onsubmit = async e => {
    e.preventDefault();
    if (submit.disabled) return;
    cancel.disabled = true;
    try { await perform(submit,callback); }
    finally { cancel.disabled = false; }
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

async function request(path, { method="GET", body, key, stream=false, signal, partHash, desktopFile=false,driveFolder=null,projectChunk=false } = {}) {
  const url = new URL(path, root);
  check(token && url.origin === root.origin && url.pathname.startsWith(root.pathname), "无效的服务地址。");
  const headers = { Authorization:"Bearer " + token };
  if(projectChunk){
    check(method==="PUT"&&/^v1\/workflow\/[a-f0-9-]{36}\/uploads\/[a-f0-9-]{36}\/\d+$/.test(path)&&body instanceof Blob,"项目分片地址无效。");
    headers["Content-Type"]="application/octet-stream";
  }else if(desktopFile){
    const valid=driveFolder===null?/^v1\/desktop-tools\/[a-f0-9-]{36}\/files$/:/^v1\/desktop-tools\/[a-f0-9-]{36}\/drive$/;
    check(method==="PUT"&&valid.test(path)&&body instanceof File,"文件或桌面无效。");
    if(driveFolder!==null)headers["X-GH-Folder"]=btoa(String.fromCharCode(...new TextEncoder().encode(driveFolder)));
    headers["Content-Type"]="application/octet-stream";
    headers["X-GH-File-Size"]=String(body.size);
    headers["X-GH-File-Name"]=btoa(String.fromCharCode(...new TextEncoder().encode(body.name)));
  }else if(partHash!==undefined){
    check(method==="PUT"&&/^v1\/qemu\/images\/[a-f0-9-]+\/parts\/\d+$/.test(path)&&body instanceof Blob&&/^[a-f0-9]{64}$/.test(partHash),"镜像分片无效。");
    headers["Content-Type"]="application/octet-stream";
    headers["X-Content-SHA256"]=partHash;
  }else if (body !== undefined) headers["Content-Type"] = "application/json";
  if (key) headers["Idempotency-Key"] = key;
  const signals = [lifetime.signal, signal || AbortSignal.timeout(30000)];
  const response = await fetch(url, {method, headers, body:partHash||desktopFile||projectChunk?body:JSON.stringify(body), redirect:"error",
    credentials:"omit", cache:"no-store", referrerPolicy:"no-referrer", signal:AbortSignal.any(signals)});
  if(response.status===401 && currentUser && headers.Authorization==="Bearer "+token)disconnect("登录已失效，请重新登录。");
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
    const result = await request(path + (path.includes("?")?"&":"?") + params);
    check(Array.isArray(result.items), "列表格式无效。");
    items.push(...result.items);
    if (result.next_cursor) {
      check(!cursor || result.next_cursor > cursor, "分页游标未向前移动。");
      cursor = uuid(result.next_cursor);
    } else break;
  } while (true);
  return items;
}

async function operation(op, timeoutMs) {
  const id = uuid(op.id);
  return until(async () => {
    const current = await request("v1/operations/" + id);
    check(current.id === id && current.resource_id === op.resource_id, "操作记录已变化。");
    if (current.state === "succeeded") return current;
    if (current.error?.message?.includes("capacity is reserved")) throw new Error("可用容量不足，请检查运行中的沙箱和预热池。");
    check(["pending","running"].includes(current.state), current.error?.message || "操作失败 · " + id);
    return null;
  },timeoutMs);
}

async function complete(message, origin) {
  if (panels.current() !== origin) {
    notice(message);
    if (!dialog.open) await refresh();
    return;
  }
  await panels.close();
  notice(message);
  await refresh();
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
  const disks=health.qemu===1?(await optional(()=>request("v1/sandboxes/catalog"),{})).environments?.filter(e=>e.qemu&&e.ready)||[]:[];
  return {boxes,pools,desktop,disks,prepared:ownerFor(commandProfile())?.catalog||{},
    approved:health.instances?.flatMap(m => Object.entries(m.images || {})) || []};
}

function runtimeSelect(enabled, current) {
  const runtime = select(health.kubernetes_only?"任务类型":"运行环境",enabled.map(p => [p.id,environmentLabel(p.id)]));
  if (enabled.some(p => p.id === current)) runtime.input.value = current;
  return runtime;
}

function commandProfile() {
  return health?.kubernetes_only?"kubernetes-gvisor":"local-gvisor";
}
function environmentLabel(id) {
  if(id==="kubernetes-qemu")return "QEMU · 桌面与终端";
  if(id==="kubernetes-qemu-console")return "QEMU · 仅桌面";
  if (health?.shared_control) return id==="local-firecracker"?"可休眠桌面沙箱":id==="kubernetes-gvisor"?"常规沙箱":runtimeName(id);
  if (!health?.kubernetes_only) return runtimeName(id);
  return id==="local-firecracker"?"云电脑":"命令沙箱";
}

function chooseEnvironment(defaults) {
  const runtime=profile(commandProfile());
  const member=ownerFor(commandProfile());
  const options=[];
  const base=member?.images?.[runtime?.id];
  if (runtime?.availability==="available" && base) {
    options.push({id:"base",label:"基础命令环境",image:base,tools:"Shell · 文件管理"});
    for (const [id,tools] of catalog) {
      const image=member.catalog?.[id];
      if (image) options.push({id,label:environmentNames[id],tools,image});
    }
  }
  const desktop=profile("local-firecracker");
  if (desktop?.availability==="available" && desktop.capabilities.includes("memory_snapshot")) {
    options.push({id:"desktop",label:"云电脑 · XFCE",tools:"图形界面、浏览器和可休眠工作区"});
  }
  check(options.length,"暂时没有就绪的环境。请在运行概览检查服务状态。");
  const initial=defaults?.profile==="local-firecracker"?options.find(o=>o.id==="desktop"):
    options.find(o=>o.image===defaults?.image);
  check(!defaults || initial,"这个镜像已不在当前环境目录中，请刷新后重新选择。");
  const env=select("使用环境",options.map(o=>[o.id,o.label]));
  env.input.value=(initial||options[0]).id;
  const target=()=>options.find(o=>o.id===env.input.value);
  const description=element("small");
  const cpu=quantity("CPU","毫核",[250,500,1000,2000,4000,8000].map(v=>[v,v/1000+" 核"]),1000);
  const memory=quantity("内存","MiB",[256,512,1024,2048,4096,8192].map(v=>[v,bytes(v*2**20)]),1024);
  const ttl=quantity("有效期","秒",ttlChoices,1200);
  const limits=group("resource-fields",cpu.label,memory.label,ttl.label);
  if (runtime) {
    cpu.limits(runtime.max_resources.cpu_millis,50);
    memory.limits(Math.floor(runtime.max_resources.memory_bytes/2**20),32);
    ttl.limits(runtime.max_ttl_seconds);
  }
  const note=element("small","系统自动安排运行节点。沙箱就绪后会打开终端，到期时自动回收。");
  const create=form([env,description,limits,note],"启动并打开终端",async ()=>{
    const item=target();
    if (item.id==="desktop") return newDesktop();
    await startEnvironment(item.id,item.image,runtime,submit,
      {cpu_millis:cpu.value(),memory_bytes:memory.value()*2**20,ttl_seconds:ttl.value()});
  });
  const submit=create.querySelector(".primary");
  env.input.onchange=()=>{
    const selected=target();
    description.textContent=selected.tools;
    note.hidden=limits.hidden=selected.id==="desktop";
    for(const input of limits.querySelectorAll("input,select")) input.disabled=!!input.closest("[hidden]");
    submit.textContent=limits.hidden?"下一步 · 设置云电脑":"启动并打开终端";
  };
  env.input.onchange();
  if(health.dev_workspaces){
    const remote=button("新建开发工作区",()=>center().startDevelopment(target().id));
    const more=group("row dev-choice",element("small","需要联网装包、保存代码或扩大工作目录？"),remote);
    const change=env.input.onchange;
    env.input.onchange=()=>{change();more.hidden=target().id==="desktop";};
    env.input.onchange();
    openPanel("创建沙箱",more,create);
  }else openPanel("创建沙箱",create);
}

async function createSandbox(defaults) {
  if (health.shared_control && workbench) {
    const approved=ownerFor(commandProfile());
    const environment=defaults?.environment||Object.entries(approved?.catalog||{}).find(([,image])=>image===defaults?.image)?.[0]||
      (defaults?.image===approved?.images?.[commandProfile()]?"base":undefined);
    return workbench.create(defaults?.profile==="local-firecracker"?"desktop":defaults?.preset||"develop",{environment});
  }
  if (health.kubernetes_only) return chooseEnvironment(defaults);
  const stillHere=panels.guard();
  const session = lifetime.signal;
  const enabled = profiles.filter(p => p.availability === "available");
  check(enabled.length, "暂时无法创建沙箱。请在运行概览检查执行服务。");
  check(!defaults || enabled.some(p => p.id === defaults.profile), "该镜像原先使用的运行环境当前不可用。");
  const runtime = runtimeSelect(enabled,defaults?.profile || (ownerFor("kubernetes-gvisor")?"kubernetes-gvisor":"local-gvisor"));
  const sources = await imageSources();
  session.throwIfAborted();
  if (!stillHere()) return;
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
    const origin=panels.current();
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
    notice("正在启动沙箱 " + short(created.sandbox.id) + "…",false,true);
    await operation(created.operation);
    session.throwIfAborted();
    const box = await request(boxPath(created.sandbox.id));
    session.throwIfAborted();
    check(box.state === "running" && box.profile === p.id, "沙箱尚未进入运行状态。");
    overviewPort = "";
    overviewFilter = "active";
    sandboxFilter = {query:"",state:"current",profile:""};
    await complete("沙箱已就绪 · " + short(box.id),origin);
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
  const origin=panels.current();
  const path = boxPath(box.id);
  if (action === "terminate" && !await confirmAction("沙箱 " + short(box.id) + " 将停止运行，临时数据会被删除。此操作无法撤销。","终止沙箱")) return;
  const op = action === "terminate" ? await remove(path) : await post(path + "/" + action);
  await operation(op);
  const current = await request(path);
  if (action === "terminate") {
    check(current.state === "terminated" && current.cleanup === "complete", "还无法确认资源是否已释放，请稍后刷新。沙箱 ID " + box.id);
  }
  else check(current.state===(action==="pause"?"paused":"running"),"状态尚未确认，请刷新沙箱列表。");
  await complete("沙箱 "+short(box.id)+(action==="terminate" ? " 已终止，资源已释放" : " · "+labels[current.state]),origin);
}

function sandboxActions(box) {
  const quick = group("actions sandbox-actions");
  const more = group("sandbox-options", detail("详情", box));
  const logs = button("执行日志", () => executionLog(box));
  if (box.state==="running" && capable(box,"commands")) more.append(button("新建任务",()=>jobs.submit(box)));
  if (box.state === "running") {
    if (box.desktop?.phase === "active") {
      quick.append(button("打开桌面",() => desktopAction(box.desktop,"connect"),"terminal-action"));
      if(capable(box,"memory_snapshot"))more.append(button("休眠",async () => {await panels.close();return desktopAction(box.desktop,"hibernate");}));
    }
    quick.append(button("终端", () => terminal(box), box.desktop ? "" : "terminal-action"), button("文件", () => files(box)));
    if (["local-gvisor","local-runc-dev","kubernetes-gvisor","kubernetes-kata"].includes(box.profile) && capable(box, "commands")) {
      more.append(button("服务预览", () => previewServices(box)));
    }
    if (capable(box, "rootfs_snapshot")) more.append(button("拍快照", () => capture(box)));
    if (!box.desktop && capable(box, "pause")) more.append(button("暂停", () => changeBox(box, "pause")));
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
  const stillHere=panels.guard();
  const url=boxPath(box.id)+"/preview-links";
  const apps=boxPath(box.id)+"/interactive-previews";
  const [response,issued,sessions]=await Promise.all([post(boxPath(box.id)+"/preview",{action:"ports"}),request(url),
    request(apps).catch(e=>{if([403,404,405].includes(e.status))return null;throw e;})]);
  const appRow=l=>{
    const item=group("row",element("small","交互应用 · 端口 "+l.port+" · 有效至 "+date(l.expires_at)),
      button("关闭预览",async()=>{await remove(apps+"/"+uuid(l.id));item.remove();notice("已关闭交互预览，沙箱里的应用仍在运行。");},"danger"));
    return item;
  };
  check(response.kind === "ports" && Array.isArray(response.ports),"当前 Agent 未提供服务预览。");
  const names = {3000:"Web",5173:"Vite",8000:"HTTP",8080:"HTTP",8888:"Jupyter"};
  const rows = response.ports.filter(p=>!box.devWorkspace || ![31808,31809].includes(p)).map(port => {
    check(Number.isInteger(port) && port >= 1024 && port <= 65535, "端口无效。");
    const command = "goldenhoop preview "+uuid(box.id)+" --port "+port+" --seconds 600";
    const links=group("actions");
    const open=button("打开首页",async()=>{
      const active=panels.guard();
      const win=window.open("about:blank","_blank");
      if(win)win.opener=null;
      const path=boxPath(box.id)+"/preview-links";
      try {
        const grant=await post(path,{port,ttl_seconds:600});
        const url=new URL(grant.relative_url,root);
        check(url.origin===root.origin && url.pathname===new URL("console/preview.html",root).pathname,"预览地址无效");
        const revoke=async()=>{await remove(path+"/"+uuid(grant.id));};
        if(!active()){win?.close();await revoke();return;}
        const row=group("actions",copyButton("复制临时链接",url.href),button("撤销链接",async()=>{
          await revoke();row.remove();notice("预览链接已撤销");
        },"danger"),element("small","有效至 "+date(grant.expires_at)));
        links.append(row);
        if(win)win.location.replace(url.href);
        notice(win?"已打开只读预览":"弹窗被阻止，请复制临时链接。");
      } catch(e) {win?.close();throw e;}
    });
    const launch=button("打开应用",async()=>{
      const active=panels.guard();
      const win=window.open("about:blank","_blank");
      check(win,"浏览器拦截了新标签页，请允许弹窗后重试。");
      win.opener=null;
      let grant;
      try {
        grant=await post(apps,{port,ttl_seconds:600});
        const address=new URL(grant.url);
        const loopback=["localhost","127.0.0.1"].includes(root.hostname)&&address.hostname==="127.0.0.1";
        check(address.protocol===root.protocol && (address.hostname===root.hostname||loopback) &&
          address.origin!==root.origin && Number(address.port)>=1024 && !address.username && !address.password &&
          address.pathname==="/_goldenhoop/open" && /^#[a-f0-9]{64}$/.test(address.hash),"预览地址无效。");
        if(!active()||win.closed){win.close();await remove(apps+"/"+uuid(grant.id));return;}
        win.location.replace(address.href);
        links.append(appRow(grant));
        notice("应用已在新标签页打开，10 分钟内可随时关闭。");
      } catch(e) {
        win.close();
        if(grant)await remove(apps+"/"+uuid(grant.id)).catch(()=>{});
        throw e;
      }
    },"primary");
    return [names[port] || "TCP",String(port),group("actions",...(sessions?[launch]:[]),open,links),
      button("复制本地预览命令",async () => {await navigator.clipboard.writeText(command);notice("已复制");})];
  });
  if (!stillHere()) return;
  const prior=issued.map(l=>{
    const item=group("row",element("small","端口 "+l.port+" · 有效至 "+date(l.expires_at)),button("撤销链接",async()=>{await remove(url+"/"+uuid(l.id));item.remove();notice("预览链接已撤销");},"danger"));
    return item;
  });
  openPanel("工作区服务",element("small","打开应用可操作网页、提交表单和使用 WebSocket。只读首页不执行脚本。授权最长 10 分钟，关闭预览会断开连接。"),
    table(["常用服务","监听端口","浏览器预览","本地命令"],rows,"未发现工作负载用户的监听端口。"),...(sessions||[]).map(appRow),...prior);
}

async function timeline(sandbox, profileId = "local-firecracker") {
  const stillHere=panels.guard();
  const data=await request(boxPath(sandbox)+"/timeline");
  if(!stillHere())return;
  check(data.sandbox_id===sandbox,"时间轴对应的工作区已变化。");
  const names={file_written:"写入文件",file_deleted:"删除文件",desktop_hibernate:"请求休眠",desktop_resume:"请求恢复",
    desktop_discard:"请求删除休眠快照",human_control:"人工接管",agent_control:"交还 Agent"};
  const events=[...data.activity.map(a=>({at:a.timestamp,title:names[a.kind]||a.kind,content:a.path||"服务已确认"})),
    ...data.executions.map(e=>({at:e.created_at,title:"执行命令",content:(labels[e.state]||e.state)+(e.exit_code==null?"":" · 退出码 "+e.exit_code),execution:e}))];
  events.sort((a,b)=>Date.parse(b.at)-Date.parse(a.at));
  function replay(e){
    const output=element("pre","","terminal");
    const controller=new AbortController();
    openPanel("输出回放 · "+short(e.id),output);
    panels.onClose(()=>controller.abort());
    return streamEvents(e.id,output,controller.signal);
  }
  const save=button("导出记录",()=>{
    const link=element("a");
    link.download="timeline-"+sandbox+".json";
    link.href=URL.createObjectURL(new Blob([JSON.stringify(data,null,2)],{type:"application/json"}));
    link.click();setTimeout(()=>URL.revokeObjectURL(link.href),15000);
  });
  openPanel("任务时间轴 · "+short(sandbox),
    group("actions",save,button("查看完整审计记录",()=>auditTimeline(sandbox,profileId))),
    element("small","记录命令、文件接口及桌面控制操作。程序内部修改的文件不在此列。"+(data.omitted?"已省略较早的 "+data.omitted+" 项操作。":"")),
    table(["时间","操作","结果 / 路径","操作详情"],events.map(e=>[date(e.at),e.title,e.content,
      e.execution?button("回放输出",()=>replay(e.execution)):"—"]),"还没有操作记录。"));
}

async function auditTimeline(sandbox, profileId = "local-firecracker") {
  const stillHere=panels.guard();
  const member = ownerFor(profileId);
  const items = [];
  let after = 0, through;
  do {
    const params = new URLSearchParams({after,limit:500});
    if (through != null) params.set("through",through);
    const page = await request(scoped("v1/audit?"+params,member));
    if (!stillHere()) return;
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
      button("查看日志 · "+short(e.target_id),() => executionLog({id:sandbox,profile:profileId},e.target_id)) :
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
  const stillHere=panels.guard();
  const session = lifetime.signal;
  const member=ownerFor(box.profile);
  const rows = await recentAudit(member);
  session.throwIfAborted();
  if (!stillHere()) return;
  const ids = new Map();
  if (known) ids.set(known,"所选执行");
  for (const [id,sandbox] of sessionExecutions) if (sandbox === box.id && !ids.has(id)) ids.set(id,"本次会话");
  for (const e of rows.slice().reverse()) {
    if (e.sandbox_id === box.id && e.action === "execution" && e.target_id && !ids.has(e.target_id)) {
      ids.set(e.target_id,date(e.timestamp));
    }
  }
  const options=()=>[...ids].map(([value,when]) => ({value,label:when+" · "+short(value),note:value}));
  const id = optionList("执行记录",options(),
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
  const earlier=button("查找更早的执行",async () => {
    let after=0,through;
    do {
      session.throwIfAborted();
      stop.signal.throwIfAborted();
      const params = new URLSearchParams({after,limit:500});
      if (through!=null) params.set("through",through);
      const page=await request(scoped("v1/audit?"+params,member));
      through??=page.through_sequence;
      check(page.through_sequence===through && (page.next_after==null || page.next_after>after),"审计记录范围已改变。");
      for (const e of page.items) {
        if (e.action==="execution" && e.sandbox_id===box.id && e.target_id && !ids.has(e.target_id)) {
          ids.set(e.target_id,date(e.timestamp));
        }
      }
      after=page.next_after;
    } while (after!=null);
    id.reset(options());
    earlier.textContent=ids.size ? "已找到 "+ids.size+" 条执行" : "未找到执行记录";
  });
  openPanel("执行日志 · " + short(box.id),read,earlier,output);
  panels.onClose(() => stop.abort());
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
    const env=Object.entries(ownerFor(box.profile)?.catalog||{}).find(([,ref])=>ref===box.image);
    const creating=box.profile==="local-firecracker" && !box.desktop && box.cleanup!=="complete" &&
      sessionStorage.getItem("goldenhoop.console.create."+health.installation_id+".sandbox")===box.id;
    const image=element("small",box.desktop?"云电脑 · "+short(box.desktop.workspace_id):creating?"XFCE 桌面":environmentNames[env?.[0]]||imageName(box.image),"image-name");
    image.title = box.image;
    const phase=box.desktop?.phase;
    const status = group("box-state",badge(creating && box.state==="running"?"enrolling":
      ["hibernating","resuming","discarding"].includes(phase)?phase:box.state));
    if (box.reason && ["failed", "unknown"].includes(box.state)) {
      const reason = element("small", box.reason.includes("native installation capacity is reserved") ?
        "Firecracker 容量已占用，请先检查其他虚拟机。" : box.reason, "failure-reason");
      reason.title = box.reason;
      status.append(reason);
    }
    const allocated=box.resources ? element("small",box.resources.cpu_millis/1000+" 核 · "+bytes(box.resources.memory_bytes)) : null;
    return [group("box-name", id, image),group("box-name",environmentLabel(box.profile),allocated),status,
      date(box.expires_at), sandboxActions(box)];
  });
  const list = table(["沙箱 / 镜像", health.kubernetes_only?"任务类型":"运行时", "状态", "到期时间", "快捷操作"], rows, empty);
  list.classList.add("sandbox-table");
  return list;
}

async function visibleSandboxes() {
  const boxes=await collection("v1/sandboxes");
  if (!boxes.some(box => box.profile==="local-firecracker" && box.cleanup!=="complete")) return boxes;
  const items=await collection("v1/workspaces").catch(error=>{
    if ([403,404].includes(error.status)) return [];
    throw error;
  });
  const bySandbox=new Map(items.map(item=>[item.sandbox_id,item]));
  return boxes.map(box=>bySandbox.has(box.id) ? {...box,desktop:bySandbox.get(box.id)} : box);
}

let overviewFilter = "active";

function recentSandboxes(boxes, counts={}) {
  const live = boxes.filter(box => box.cleanup !== "complete");
  const choices = [
    ["active", "当前沙箱", live, "暂无活动沙箱。选择「创建沙箱」开始运行任务。"],
    ["running", "运行中", live.filter(box => box.state === "running"), "暂无运行中的沙箱。"],
    ["attention", "需关注", live.filter(box => ["failed", "unknown"].includes(box.state)), "暂无失败或状态未知的沙箱。"]
  ];
  const list = group("sandbox-list");
  const filters = group("filters");
  filters.setAttribute("role", "group");
  filters.setAttribute("aria-label", "筛选沙箱");
  const all = element("a", "查看全部 →", "all-sandboxes");
  all.href = "#sandboxes";
  all.onclick = event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    return visitSandboxes("overview",{query:"",state:"all",profile:""});
  };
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
    control.append(element("span", counts[key] ?? matches.length));
    filters.append(control);
  }
  show(overviewFilter);
  return group("box sandbox-section", group("section-title", filters, all), list);
}

let overviewPort="";
function editResourcePolicy(){
  return manageResources({request,button,form,panels,confirmAction,complete,openPanel,notice,installation:health.installation_id});
}
async function scheduledOverview() {
  const [summary,nodes,catalog]=await Promise.all([request("v1/overview"),nodeStatus(),
    health.resource_policy===1?request("v1/sandboxes/catalog").catch(()=>null):null]);
  const recent=summary.recent;
  const missing=(summary.unavailable||[]).map(id=>health.instances.find(i=>i.installation_id===id)).map(i=>i?memberLabel(i):"未知服务");
  const settings={button,form,openPanel,request,complete};
  function allocations() {
    if(health.resource_policy===1&&access?.administrator)return editResourcePolicy();
    const cards=summary.pools.map((status,index)=>{
      const member=health.instances.find(i=>i.installation_id===status.installation_id);
      const title=member?memberLabel(member):"执行服务";
      const slot=group("quota-slot");
      const card=next=>quotaPanel(next,{...settings,title,afterSave:async (saved,editor)=>{
        summary.pools[index]=saved;
        slot.replaceChildren(card(saved));
        if (panels.current()===editor) {
          await panels.back();
          slot.querySelector("button").focus({preventScroll:true});
        }
        notice(title+"配额已更新");
        await refresh();
      }});
      slot.append(card(status));
      return slot;
    });
    openPanel("管理配额",element("small",health.shared_control?"所有沙箱和预热实例共用此配额。资源回收完成后，名额会自动恢复。":"分别调整各类任务的资源上限。"),...cards);
  }
  const capacity=summary.complete===false ?
    group("box capacity",element("h2","总配额暂不可用"),element("p","仅显示已连接服务的任务。"),button("查看可用服务配额",allocations)):
    quotaPanel(summary.quota,{...settings,title:"已分配 / 总配额",manage:allocations});
  const observed=summary.observations[0];
  const host=overviewMonitor(nodes) || group("box host-resources",element("h2","控制节点可用资源"),
    ...[["逻辑 CPU",String(observed.logical_cpus??"—")],["可用内存",bytes(observed.available_memory_bytes)],
      ["磁盘可用空间",bytes(observed.available_disk_bytes)]].map(([name,value])=>group("row",name,element("strong",value))));
  const timings=summary.observations.flatMap(r=>r.startup_samples||[]);
  const details=element("details","","workspace-history");
  details.append(element("summary","调度与运行环境详情"),runtimeTable());
  return [...(missing.length?[group("box in-progress",element("strong",missing.join("、")+" 暂时无法连接，列表和计数仅包含在线服务。"),button("重试",()=>refresh()))]:[]),
    ...(!health.shared_control?[recentSandboxes(recent.items,recent)]:[]),group("resources",capacity,host),
    ...(nodes.enabled && summary.complete!==false?[estimateCards(catalog,nodes)||launchRoom(nodes,summary.pools)]:[]),
    group("report-section",element("h2","启动与恢复耗时"),table(["类型","操作","样本","P50","P95"],timings.map(s=>[
      environmentLabel(s.profile),s.operation==="create"?"创建":"快照恢复",String(s.count),s.p50_ms+" ms",s.p95_ms+" ms"
    ]),"尚无已完成的启动样本。")),details];
}

async function overview() {
  if (health.kubernetes_only) return scheduledOverview();
  const targets = health.instances || [];
  const selected = targets.find(i => String(i.port) === overviewPort);
  const sources = selected ? [selected] : targets.length ? targets : [null];
  const [recent, hosts, quota] = await Promise.all([
    request(selected?scoped("v1/sandbox-overview",selected):"v1/sandbox-overview"),
    Promise.all(sources.map(i => request(i ? scoped("v1/host-resources",i) : "v1/host-resources"))),
    request(selected ? scoped("v1/quota",selected) : "v1/quota")
  ]);
  const active = recent.items;
  const capacity = quotaPanel(quota, {button, form, openPanel,
    request:(path,opts) => request(selected ? scoped(path,selected) : path,opts), complete});
  const host = group("box host-resources",element("h2","主机可用资源"),
    ...hosts.map((r,i) => group("row",element("strong",sources[i] ? memberLabel(sources[i]) : "本机"),
      group("host-values",element("span",(r.logical_cpus ?? "—")+" 逻辑 CPU"),
        element("span","内存 "+bytes(r.available_memory_bytes)),element("span","磁盘 "+bytes(r.available_disk_bytes))))));
  const timings = table(["运行环境","操作","样本","P50","P95"], hosts.flatMap(r => r.startup_samples || []).map(s =>
    [runtimeName(s.profile),s.operation === "create" ? "创建" : "快照恢复",String(s.count),s.p50_ms+" ms",s.p95_ms+" ms"]),
    "尚无已完成的启动样本。");
  const result=[];
  if (targets.length) {
    const filter=select("查看范围",[["","全部服务"],...targets.map(i=>[String(i.port),memberLabel(i)])]);
    filter.input.value=selected ? String(selected.port) : "";
    filter.input.onchange=()=>{overviewPort=filter.input.value;refresh();};
    result.push(group("scope-bar",filter.label,element("small","列表与配额按同一范围统计。配额显示申请量，实际可启动数量还受运行环境容量限制。")));
  }
  result.push(recentSandboxes(active,recent),group("resources", capacity, host),
    group("report-section", element("h2", "运行环境"), runtimeTable()),
    group("report-section", element("h2", "启动与恢复耗时"), timings));
  return result;
}

function runtimeTable() {
  return table(["用途","调度方式","隔离方式","状态","操作"],profiles.map(p=>{
    const kind=({gvisor:"gVisor",firecracker:"Firecracker 微型虚拟机",kata:"Kata 虚拟机",oci:"容器"})[p.isolation]||p.isolation;
    const where=health.kubernetes_only && p.id==="local-firecracker"?"Kubernetes 预留节点":
      p.id==="kubernetes-firecracker"?"Kubernetes 预留节点":p.placement==="kubernetes"?"Kubernetes Pod":"本机运行";
    return [environmentLabel(p.id),where,kind,group("",badge(p.availability),element("small",p.reason)),detail("查看配置",p)];
  }));
}

function base64(bytes) {
  let raw = "";
  for (let i=0; i<bytes.length; i+=16384) raw += String.fromCharCode(...bytes.subarray(i,i+16384));
  return btoa(raw);
}

const decode = text => Uint8Array.from(atob(text), c => c.charCodeAt(0));

async function files(box, path = ".", replace=false) {
  const stillHere=panels.guard();
  const endpoint = boxPath(box.id);
  const entries = await request(endpoint + "/directories?" + new URLSearchParams({path}));
  if (!stillHere()) return;
  const upload = field("上传文件到当前目录", "", "file");
  const uploadForm = form([upload], "上传", async () => {
    const origin=panels.current();
    const file = upload.input.files[0];
    check(file && file.size <= 16 * 1024 ** 2, "文件不能超过 16 MiB。");
    if (entries.some(e => e.path.split("/").pop() === file.name) && !await confirmAction("覆盖同名文件 "+file.name+"？","覆盖文件")) return;
    await request(endpoint + "/files", {method:"PUT",body:{path:path === "." ? file.name : path + "/" + file.name,
      data_base64:base64(new Uint8Array(await file.arrayBuffer()))}});
    if (panels.current()===origin) await files(box,path,true);
    notice("已上传 "+file.name);
  });
  const actions = group("actions",element("code", path==="."?"/workspace":"/workspace/"+path));
  const rows = entries.map(entry => {
    const name = entry.path.split("/").pop();
    check(name && ![".",".."].includes(name), "目录项名称无效。");
    const target = path === "." ? name : path + "/" + name;
    const query = endpoint + "/files?" + new URLSearchParams({path:target});
    const tools = group("actions");
    if (entry.kind === "directory") tools.append(button("打开", () => files(box,target)));
    if (entry.kind === "file") {
      tools.append(button("复制到…",()=>center().copyFile(box,target)),button("下载", async () => {
        const result = await request(query);
        const url = URL.createObjectURL(new Blob([decode(result.data_base64)], {type:"application/octet-stream"}));
        const link = element("a");
        link.href = url;
        link.download = name;
        link.click();
        notice("已请求浏览器下载 "+name);
        setTimeout(() => URL.revokeObjectURL(url), 30000);
      }),button("删除", async () => {
        if (await confirmAction("删除文件 " + target + "？","删除文件")) {
          const origin=panels.current();
          await remove(query);
          if (panels.current()===origin) await files(box,path,true);
          notice("已删除 "+name);
        }
      },"danger"));
    }
    return [name,({file:"文件",directory:"目录"})[entry.kind]||entry.kind,entry.kind==="directory"?"—":entry.size + " B",tools];
  });
  (replace ? panels.replace : openPanel)("工作区文件 · " + short(box.id), actions,table(["名称","类型","大小","操作"],rows),uploadForm);
}

async function streamEvents(id, output, signal, read=request) {
  const decoder = new TextDecoder();
  let after = 0;
  for (let attempt = 0; attempt < 4; attempt++) {
    const response = await read("v1/executions/" + uuid(id) + "/events?after=" + after, {stream:true,signal});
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

async function terminal(box,recipe,embedded) {
  const login=lifetime.signal;
  const stillHere=panels.guard();
  const {openTerminal} = await import("./terminal.js");
  if (embedded?embedded.isClosed():!stillHere()) return;
  login.throwIfAborted();
  const target = ownerFor(box.profile);
  const api = (path,options) => request(health.kubernetes_only?path:scoped(path,target),options);
  const send = (path,data,replay=key()) => api(path,{method:"POST",body:data,key:replay});
  const environment=recipe || Object.entries(target?.catalog||{}).find(([,image])=>image===box.image)?.[0];
  await openTerminal(box,{recipe:environment,button,openPanel,streamEvents:(...args)=>streamEvents(...args,api),
    post:send,request:api,until,capable,notice,login,
    encode:base64,remember:(id,sandbox) => sessionExecutions.set(id,sandbox),
    onClose:panels.onClose,embedded});
}

function newDesktop() {
  if (health.shared_control && workbench) return workbench.create("desktop");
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
    const origin=panels.current();
    const metadata = {};
    if (+idle.input.value || +retention.input.value) metadata["desktop.policy"] = "v1";
    if (+idle.input.value) metadata["desktop.idle_seconds"] = idle.input.value;
    if (+retention.input.value) metadata["desktop.retention_seconds"] = retention.input.value;
    const result = await provision(send, {keyName:pending, size:size.input.value, metadata,
      remember:id => {
        sessionStorage.setItem(pending+".sandbox",id);
        info.textContent = "工作区 " + short(id);
      },progress:message => {
        const hint=message.replace(/[a-f0-9-]{36}/g,short);
        info.textContent=hint;
        notice(hint,false,true);
      }});
    sessionStorage.removeItem(pending+".sandbox");
    overviewPort = "";
    if (origin===panels.current() && location.hash !== "#workspaces") {
      await panels.close();
      location.hash = "workspaces";
      notice("云电脑 "+short(result.workspace_id)+" 已就绪，可点击「连接」进入桌面");
    } else await complete("云电脑 "+short(result.workspace_id)+" 已就绪，可点击「连接」进入桌面",origin);
  }));
}

async function desktopAction(before, action, tools=false) {
  const origin=panels.current();
  const id = uuid(before.workspace_id);
  const path = "v1/workspaces/" + id + "/desktop/" + before.generation;
  if (action === "discard" && !await confirmAction("删除后，云电脑 "+short(id)+" 中保存的窗口和文件将无法恢复。确定删除这份休眠快照吗？","删除快照")) return;
  if (action === "connect") {
    const current=await state(request,id);
    if (current.phase!=="active" || current.generation!==before.generation || current.sandbox_id!==before.sandbox_id) {
      await refresh();
      throw new Error("云电脑 "+short(id)+" 的状态已更新，请按最新状态操作。");
    }
    const binding = await request("v1/workspaces/" + id + "/desktop");
    check(binding.sandbox_id === before.sandbox_id && binding.generation === before.generation &&
      binding.transport === "novnc", "桌面已变化，请刷新后连接。");
    const {ticket} = await post(path + "/tickets");
    check(/^[0-9a-f]{64}$/.test(ticket) && ticket !== token, "无效的连接票据。");
    const link = element("a","打开桌面");
    const reply = crypto.randomUUID();
    const back = typeof BroadcastChannel !== "undefined" ? new BroadcastChannel("goldenhoop-login-"+reply) : null;
    const session = lifetime.signal;
    if(back&&tools){
      const {serveTools}=await import("./desktop_tools.js");
      session.throwIfAborted();
      serveTools(reply,request,uuid(binding.sandbox_id),session);
    }
    if (back) {
      let busy=false,closed=false;
      function close(){closed=true;back.close();session.removeEventListener("abort",close)}
      back.onmessage=async ({data}) => {
        if(data==="closed"){close();return}
        const legacy=data==="reconnect";
        if(!legacy&&(data?.action!=="reconnect"||!/^[0-9a-f-]{36}$/.test(data.key)))return;
        if(busy||session.aborted||closed)return;
        const respond=value=>{if(!session.aborted&&!closed)back.postMessage(legacy?value:{key:data.key,value})};
        busy=true;
        try{
          const beforeRetry=await state(request,id);
          session.throwIfAborted();
          if(beforeRetry.phase!=="active"||beforeRetry.sandbox_id!==before.sandbox_id||beforeRetry.generation!==before.generation){
            respond("inactive");return;
          }
          const next=await request("v1/workspaces/"+id+"/desktop");
          session.throwIfAborted();
          if(closed)return;
          if(next.workspace_id!==id||next.transport!=="novnc"||next.sandbox_id!==before.sandbox_id||next.generation!==before.generation){
            respond("inactive");return;
          }
          const fresh=await post(path+"/tickets");
          respond(/^[0-9a-f]{64}$/.test(fresh.ticket)&&fresh.ticket!==token?fresh.ticket:"inactive");
        }catch(error){
          respond([401,403,404,410].includes(error.status)?"inactive":"retry");
        }finally{busy=false}
      };
      session.addEventListener("abort",close,{once:true});
    }
    link.href = new URL(path + "/viewer#ticket=" + ticket + (back?"&reply="+reply+(tools?"&tools=1":""):""),root).href;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    link.onclick = () => setTimeout(() => panels.close(), 0);
    const popup=window.open("about:blank","_blank");
    if (popup) {
      popup.opener=null;
      popup.location.replace(link.href);
      notice("已在新窗口打开云电脑 "+short(id));
    } else {
      openPanel("连接云电脑",link,element("small","浏览器拦截了新窗口，请在 60 秒内点上方链接。"));
    }
    return;
  }
  await post(path + "/" + action);
  const progress = {hibernate:"正在保存内存和磁盘",resume:"正在校验快照并恢复云电脑",discard:"正在回收快照"};
  notice(progress[action] + " · " + short(id) + "，可能需要几分钟。",false,true);
  const goal = {hibernate:"hibernated",resume:"active",discard:"discarded"}[action];
  const result = await until(async () => {
    const item = await state(request,id);
    const expected = before.generation + Number(action === "resume" && item.phase === "active");
    check(item.generation === expected && !["failed","unavailable"].includes(item.phase),
      "桌面操作未完成 · " + item.phase);
    return item.phase === goal ? item : null;
  }, desktopTransitionMs);
  if (action==="resume" && location.hash==="#snapshots" && panels.current()===origin) {
    await panels.close();
    location.hash="workspaces";
    notice("云电脑 "+short(id)+" 已恢复，点「连接」继续工作。");
    return;
  }
  await complete("工作区 " + short(id) + " · " + labels[result.phase],origin);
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

async function handoff(box){
  const active=panels.guard();
  const path=boxPath(box.id)+"/handoff";
  const current=await request(path);
  if(!active())return;
  const info=element("p",current.active?"人工接管至 "+date(current.until):"当前允许 Agent 操作。");
  const note=element("small","接管期间暂停新的自动化命令、终端输入和计划任务，使用成员密钥的桌面连接会断开。已经在运行的程序会继续运行。请使用管理员身份连接桌面。");
  const minutes=select("接管时长",[["600","10 分钟"],["1800","30 分钟"],["120","2 分钟"]]);
  const action=button(current.active?"交还 Agent":"开始接管",async()=>{
    const origin=panels.current();
    const changed=await post(path,{seconds:current.active?0:Number(minutes.input.value),expected_revision:current.revision});
    await complete(changed.active?"已接管，暂停新的 Agent 输入":"已交还 Agent",origin);
  },"primary");
  openPanel("人工接管 · "+short(box.id),info,note,...(current.active?[]:[minutes.label]),action);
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
  const boxes=byId("create").hidden ? [] : (await collection("v1/sandboxes")).filter(b=>b.profile==="local-firecracker");
  const lookup=new Map(boxes.map(b=>[b.id,b]));
  const list = rows => table(["云电脑","状态","沙箱","到期时间","操作"],rows.map(d => {
    const box=lookup.get(d.sandbox_id);
    const tools=group("actions",copyButton("复制工作区 ID",d.workspace_id),button("任务时间轴",()=>timeline(d.sandbox_id)),detail("详情",d));
    const actions=group("actions");
    for (const [name,action] of controls[d.phase]||[]) {
      const primary=action==="connect" || action==="resume";
      (action==="discard"?tools:actions).append(button(name,()=>desktopAction(d,action),
        action==="discard"?"danger":primary?"terminal-action":""));
    }
    if (box && d.phase==="active" && box.cleanup!=="complete") {
      actions.append(button("人工接管",()=>handoff(box)));
      tools.append(button("终止",()=>changeBox(box,"terminate"),"danger"));
    }
    actions.append(button("更多",()=>openPanel("云电脑 · "+short(d.workspace_id),tools)));
    return [group("box-name",identifier(d.workspace_id),element("small","第 "+d.generation+" 代")),
      badge(d.phase==="active"?"running":d.phase==="unavailable" && box?.cleanup==="complete"?"complete":d.phase),
      identifier(d.sandbox_id),d.phase==="active"&&box?date(box.expires_at):"—",actions];
  }),"还没有云电脑。点击右上角的「创建云电脑」开始使用。");
  const current = items.filter(d => !["discarded","unavailable"].includes(d.phase));
  const archived = items.filter(d => ["discarded","unavailable"].includes(d.phase));
  const nodes = [];
  if (byId("create").hidden) nodes.push(desktopHelp());
  else {
    const assigned = new Set(items.map(d => d.sandbox_id));
    const native=boxes.filter(b=>b.cleanup!=="complete" && !assigned.has(b.id));
    const pending="goldenhoop.console.create."+health.installation_id;
    const starting=sessionStorage.getItem(pending) && sessionStorage.getItem(pending+".sandbox");
    if (native.length) {
      const occupied=group("catalog-section",element("h2","正在使用桌面主机的沙箱"),
        element("small","以下沙箱与云电脑共用容量。命令沙箱没有图形桌面。"),
        table(["沙箱","用途","状态","分配资源","到期时间","操作"],native.map(box=>[
          identifier(box.id),box.id===starting?"云电脑":"命令沙箱",
          badge(box.id===starting && box.state==="running" ? "enrolling" : box.state),
          box.resources ? box.resources.cpu_millis/1000+" 核 · "+bytes(box.resources.memory_bytes):"—",
          date(box.expires_at),button("查看沙箱",()=>visitSandboxes("workspaces",
            {query:box.id,state:"current",profile:box.profile}))
        ])));
      nodes.push(occupied);
    }
  }
  if (current.length || !byId("create").hidden) nodes.unshift(list(current));
  if (poolProfiles().some(p=>p.id==="local-firecracker")) {
    const shortcut=element("a","查看可领取的预热云电脑 →","skill-link");
    shortcut.href="#pools";
    nodes.push(shortcut);
  }
  if (archived.length) {
    const history = element("details","","workspace-history");
    history.append(element("summary","已回收或暂不可用 · " + archived.length),list(archived));
    nodes.push(history);
  }
  return nodes;
}

async function capture(box) {
  const origin=panels.current();
  const result = await post(boxPath(box.id) + "/snapshots",{kind:"rootfs"});
  await operation(result.operation);
  const snapshot = await request("v1/snapshots/" + uuid(result.snapshot.id));
  check(snapshot.state === "ready", "快照尚未就绪。");
  await complete("根文件系统快照已就绪 · " + snapshot.id,origin);
}

async function clone(snapshot, count=1, replay=key()) {
  const origin=panels.current();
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
  await complete("独立根磁盘沙箱已启动 · " + ids.join(", "),origin);
}

function memoryCopies(snapshot) {
  const count=field("副本数量","2","number",{min:1,max:16,step:1});
  const replay=key(), ids=[];
  const progress=element("small");
  progress.setAttribute("role","status");
  openPanel("从内存快照创建副本",form([count,
    element("p","副本会从休眠时的程序状态继续运行。每台有独立的可写磁盘和 10 分钟有效期，原桌面仍可唤醒。"),
    element("small","副本也会继承内存里的登录状态、密钥和待执行任务。请只复制可信且允许重复执行的工作。"),progress],
    "确认并创建副本",async()=>{
      const total=count.input.valueAsNumber, origin=panels.current();
      check(Number.isInteger(total)&&total>=1&&total<=16,"请填写 1 到 16 的整数。");
      count.input.readOnly=true;
      while(ids.length < total && origin===panels.current()) {
        const index=ids.length;
        progress.textContent="正在启动第 "+(index+1)+" 台，共 "+total+" 台。"+(index?"已启动 "+ids.map(short).join("、"):"");
        const result=await post("v1/snapshots/"+uuid(snapshot.id)+"/fork",
          {acknowledge_private_state:true,ttl_seconds:600},replay+"-"+index);
        const sid=uuid(result.sandbox.id);
        check(result.operation.resource_id===sid,"副本启动记录不匹配。");
        await operation(result.operation,desktopTransitionMs);
        check((await request(boxPath(sid))).state==="running","副本尚未运行，请在沙箱列表中查看。");
        ids.push(sid);
      }
      await complete("已启动 "+ids.length+" 个内存副本 · "+ids.map(short).join("、"),origin);
    }));
}

function branches(snapshot) {
  const count = field("独立分支数","2","number",{min:1,max:16});
  const replay = key();
  openPanel("并行分叉",form([count,element("small","每个分支从同一磁盘独立启动，有效期 10 分钟。")],"创建分支",async () => {
    count.input.readOnly = true;
    await clone(snapshot, count.input.valueAsNumber, replay);
  }));
}

async function removeSnapshot(s,title) {
  const at=date(s.created_at);
  if (!await confirmAction("永久删除 "+at+" 保存的"+title+"（"+short(s.id)+"）？删除后无法找回。","删除快照")) return;
  try {
    await operation(await remove("v1/snapshots/"+uuid(s.id)));
    await complete("快照已删除，存储空间已释放");
  } catch (error) {
    if (error.status===409) throw new Error("这份快照仍被沙箱或模板使用。请先查看相关任务的状态。");
    throw error;
  }
}

async function snapshots() {
  const desktop=profile("local-firecracker")?.capabilities.includes("memory_snapshot");
  const hasRoots=profiles.some(p=>p.capabilities.includes("rootfs_snapshot"));
  if(health.shared_control){
    const targets=await workbench.recovery();
    let items;
    if(health.workflow&&access?.personal){
      const scoped=await Promise.all(targets.workspaces.map(async w=>{
        try{return await collection("v1/snapshots?sandbox_id="+uuid(w.workspace_id))}
        catch(e){if(e.status===403||e.status===404)return [];throw e}
      }));
      items=Array.from(new Map(scoped.flat().map(p=>[p.id,p])).values());
    }else items=await collection("v1/snapshots");
    if(workbench.context.flow?.filtered){
      const ids=new Set(targets.rows.flatMap(r=>[r.box?.id,r.desktop?.workspace_id,r.binding?.desktop_workspace_id]).filter(Boolean));
      items=items.filter(s=>ids.has(s.source_sandbox_id));
    }
    const roots=hasRoots?targets.boxes.filter(b=>b.state==="running"&&capable(b,"rootfs_snapshot")):[];
    const core=await snapshotView(items,targets.workspaces,{button,openPanel,copyButton,request,desktopAction:targets.action,clone,
      branches,memoryCopies,removeSnapshot,capture,sources:{desktop,roots},rights:targets.rights});
    if(!health.workflow)return core;
    const {recoveryCenter}=await import("./recovery.js");
    return recoveryCenter(workbench.context,targets,core,items);
  }
  const [items,workspaces,boxes]=await Promise.all([
    collection("v1/snapshots"),
    desktop?collection("v1/workspaces").catch(error=>{
      if ([403,404].includes(error.status)) return [];
      throw error;
    }):[],
    hasRoots?collection("v1/sandboxes").catch(error=>{
      if ([403,404].includes(error.status)) return [];
      throw error;
    }):[]
  ]);
  return snapshotView(items,workspaces,{button,openPanel,copyButton,request,desktopAction,clone,
    branches,memoryCopies,removeSnapshot,capture,sources:{desktop,roots:boxes.filter(b=>b.state==="running" && capable(b,"rootfs_snapshot"))}});
}

const environmentNames = {
  base:"基础命令环境", python:"Python", nodejs:"Node.js", rust:"Rust", browser:"浏览器自动化",
  office:"办公文档", "ai-coding":"AI 编程", "data-analysis":"数据分析", vscode:"VS Code"
};
const starterCommands = {
  python:"python3 --version && uv --version",nodejs:"node -v && pnpm -v",
  rust:"rustc --version && cargo --version",browser:"chromium --version",
  office:"libreoffice -env:UserInstallation=file:///tmp/lo-profile --headless --convert-to pdf 文档.docx","ai-coding":"git --version && gcc --version",
  "data-analysis":'python3 -c "import pandas, numpy; print(pandas.__version__)"',
  vscode:"code-server --version"
};
let catalogQuery="";
const launching = new Set();

// Retain the idempotency key while delivery is ambiguous. Only the same
// identity, recipe and immutable image may reuse it after a reload.
async function startEnvironment(name, image, runtime, control, custom) {
  if(health.shared_control&&workbench)return workbench.create("develop",{environment:name,cpu_millis:custom?.cpu_millis,memory_mib:custom?.memory_bytes/1048576,ttl_seconds:custom?.ttl_seconds});
  const session=lifetime.signal;
  const title=environmentNames[name];
  const owner=ownerFor(runtime.id);
  const scope=owner?.installation_id || health.installation_id;
  const origin=panels.current();
  const original=control.textContent;
  const pending="goldenhoop.console.recipe."+scope+"."+name+"."+image+"."+JSON.stringify(custom||{});
  if (launching.has(pending)) return notice(title+" 正在启动，可在「沙箱」查看进度。");
  const expected=name==="base"?owner?.images?.[runtime.id]:owner?.catalog?.[name];
  check(runtime.id===commandProfile() && runtime.availability==="available" &&
    (!owner || expected===image),"当前服务未准备此开发环境，请刷新核对。");
  const max=runtime.max_resources;
  const payload={profile:runtime.id,image,ttl_seconds:Math.min(1200,runtime.max_ttl_seconds),
    resources:{cpu_millis:Math.min(1000,max.cpu_millis),memory_bytes:Math.min(1073741824,max.memory_bytes),
      pids:Math.min(256,max.pids)}};
  if(custom){payload.resources.cpu_millis=custom.cpu_millis;payload.resources.memory_bytes=custom.memory_bytes;payload.ttl_seconds=custom.ttl_seconds;}
  const replay=sessionStorage.getItem(pending)||key();
  const clear=()=>{ if (sessionStorage.getItem(pending)===replay) sessionStorage.removeItem(pending); };
  sessionStorage.setItem(pending,replay);
  launching.add(pending);
  control.textContent="正在启动";
  const view=activeView;
  try {
    notice("正在创建 "+title+" 沙箱…",false,true);
    const result=health.kubernetes_only ?
      await post("v1/environments/"+name+"/sandboxes",custom||{},replay) :
      await post(scoped("v1/sandboxes",owner),payload,replay);
    session.throwIfAborted();
    const id=uuid(result.sandbox.id);
    check(result.operation.resource_id===id && result.sandbox.image===image &&
      result.sandbox.profile===runtime.id,"服务返回的开发环境不匹配。");
    notice("正在启动 "+title+" · "+short(id)+"，就绪后自动打开终端",false,true);
    try {await operation(result.operation);}
    catch (error) {
      session.throwIfAborted();
      const last=await request(health.kubernetes_only?boxPath(id):scoped(boxPath(id),owner));
      if (last.id===id && last.cleanup==="complete") {
        clear();
        throw new Error(title+" 启动失败，已回收资源。"+(last.reason || userMessage(error)));
      }
      throw error;
    }
    session.throwIfAborted();
    const box=await request(health.kubernetes_only?boxPath(id):scoped(boxPath(id),owner));
    session.throwIfAborted();
    check(box.id===id && box.image===image && box.profile===runtime.id,"沙箱身份已变化，已停止连接。");
    if (box.cleanup==="complete") clear();
    check(box.state==="running","沙箱 "+short(id)+" 当前"+(labels[box.state]||"不可用")+"。请查看沙箱列表。");
    clear();
    sandboxFilter={query:"",state:"current",profile:""};
    overviewPort="";
    overviewFilter="active";
    notice(title+" 已就绪 · "+short(id)+"，可在「沙箱」中管理");
    if (view===activeView && panels.current()===origin) {
      if (dialog.open) await panels.close();
      if (view!==activeView || dialog.open) return;
      await terminal(box,name);
      if (custom && view===activeView) await refresh();
    }
  } finally {
    launching.delete(pending);
    control.textContent=original;
  }
}

function environmentCatalog(sources, available) {
  const local=available.find(p=>p.id===commandProfile());
  const prepared=ownerFor(commandProfile())?.catalog || {};
  const developerImages=new Set(Object.values(prepared));
  const choices=available.flatMap(p=>imageChoices(p,sources)
    .filter(row=>p.id!==commandProfile() || !developerImages.has(row.value))
    .filter(row=>!health.kubernetes_only || row.value===sources.desktop?.image || row.value===ownerFor(p.id)?.images?.[p.id])
    .map(row=>({...row,profile:p.id})));
  const search=field("搜索镜像与模板",catalogQuery,"search",{required:false,placeholder:"搜索名称、工具、运行环境或镜像摘要"});
  const images=group("box image-list"), recipes=group("recipe-grid");
  const count=element("small");
  count.setAttribute("role","status");
  const reset=button("清空",()=>{search.input.value="";render();search.input.focus();});
  const ready=catalog.filter(([name])=>local && prepared[name]).length;
  const subtitle=ready ? "一键创建沙箱并打开终端。默认 "+Math.min(1000,local.max_resources.cpu_millis)/1000+" 核、"+
    bytes(Math.min(1073741824,local.max_resources.memory_bytes))+" 内存，有效期 "+Math.min(1200,local.max_ttl_seconds)/60+" 分钟。" :
    health.kubernetes_only?"没有已就绪的开发环境，请联系管理员确认集群镜像和节点状态。" :
    local?"使用本机 gVisor 运行开发环境。首次使用前需由管理员准备镜像。" :
    "当前没有可用的本机 gVisor 服务。下列模板仅供查看，可在安装向导中接入开发环境。";
  const intro=group("section-title",element("h2","开发环境"),element("small",ready+" / "+catalog.length+" 已准备"));
  const imageSection=group("catalog-section",element("h2","运行镜像"),images);
  const recipeSection=group("catalog-section",intro,element("small",subtitle),recipes);
  function exportRecipe(name,image) {
    const max=local.max_resources;
    const cpu=quantity("CPU · 毫核",[250,500,1000,2000].map(n=>[n,String(n)]),Math.min(1000,max.cpu_millis));
    const ram=quantity("内存 · MiB",[256,512,1024,2048].map(n=>[n,String(n)]),Math.min(1024,Math.floor(max.memory_bytes/2**20)));
    const ttl=quantity("有效期 · 秒",ttlChoices,Math.min(1200,local.max_ttl_seconds));
    cpu.limits(max.cpu_millis,50);ram.limits(Math.floor(max.memory_bytes/2**20),32);ttl.limits(local.max_ttl_seconds);
    const label=field("配方名称",environmentNames[name],"text",{maxLength:64});
    openPanel("分享环境配方",form([label,group("resource-fields",cpu.label,ram.label,ttl.label),element("small","仅包含固定镜像和资源规格。接收方需要先登记相同镜像。")],"下载配方",async()=>{
      const spec={format:"goldenhoop.environment/v1",title:label.input.value,environment:name,image,
        resources:{cpu_millis:cpu.value(),memory_bytes:ram.value()*2**20,ttl_seconds:ttl.value()}};
      const a=element("a");a.download="goldenhoop-"+name+".json";
      a.href=URL.createObjectURL(new Blob([JSON.stringify(spec,null,2)],{type:"application/json"}));
      a.click();setTimeout(()=>URL.revokeObjectURL(a.href),10000);notice("已下载环境配方");
    }));
  }
  const importRecipe=button("导入配方",()=>{
    const file=field("选择 GoldenHoop 环境配方","","file",{accept:".json"});
    openPanel("导入环境配方",form([file,element("small","导入后请核对配置，再选择是否启动。")],"检查配方",async()=>{
      const current=panels.guard();
      const f=file.input.files[0];check(f && f.size<=8192,"请使用不超过 8 KiB 的配方文件。");
      const spec=JSON.parse(await f.text());if(!current())return;
      const name=spec?.environment, ref=spec?.image, r=spec?.resources;
      check(local && spec?.format==="goldenhoop.environment/v1" && typeof spec.title==="string" && spec.title.length<=64 &&
        typeof name==="string" && catalog.some(([id])=>id===name) && typeof ref==="string" && prepared[name]===ref &&
        usableImage(local,ref) && Object.keys(spec).sort().join()==="environment,format,image,resources,title",
        "配方未通过核验。请确认服务已登记相同环境和镜像摘要。");
      check(r && Object.keys(r).sort().join()==="cpu_millis,memory_bytes,ttl_seconds" &&
        Object.values(r).every(n=>Number.isSafeInteger(n)&&n>0) && r.cpu_millis<=local.max_resources.cpu_millis &&
        r.memory_bytes<=local.max_resources.memory_bytes && r.ttl_seconds<=local.max_ttl_seconds,"资源配置超出当前环境限制。");
      const start=button("启动环境",()=>startEnvironment(name,ref,local,start,r),"primary");
      openPanel("确认环境配方",element("h3",spec.title),element("p",environmentNames[name]+" · "+r.cpu_millis+" 毫核 · "+bytes(r.memory_bytes)+" · "+r.ttl_seconds+" 秒"),
        element("code",ref),start);
    }));
  });
  const empty=group("box empty","没有找到对应的镜像或开发环境，请更换关键词或清空搜索。");
  function imageDetails(title,ref,description,...extra) {
    openPanel(title,element("small",description),group("reference-block",element("strong","完整镜像引用"),
      element("code",ref),copyButton("复制引用",ref)),...extra);
  }
  function render() {
    catalogQuery=search.input.value;
    const q=catalogQuery.trim().toLowerCase();
    const matches=(...values)=>values.join(" ").toLowerCase().includes(q);
    const found=choices.filter(item=>matches(item.value,item.label,item.profile,runtimeName(item.profile),
      item.profile==="local-firecracker"?"云电脑 XFCE 桌面":"沙箱"));
    const options=catalog.filter(([name,description])=>matches(name,environmentNames[name],description,prepared[name]));
    reset.hidden=!q;
    imageSection.hidden=!!q && !found.length;
    recipeSection.hidden=!!q && !options.length;
    empty.hidden=!imageSection.hidden || !recipeSection.hidden;
    count.textContent=found.length+" 个镜像 · "+options.length+" 个开发环境";
    images.replaceChildren(...found.map(({value,profile:id,label,note})=>{
      const desktop=id==="local-firecracker" && value===sources.desktop?.image && profile(id)?.capabilities.includes("memory_snapshot");
      const title=desktop?"云电脑 · XFCE":imageName(value).split(" · ")[0];
      const origin=label.split("  ·  ").at(-1);
      const detail=button("详情",()=>imageDetails(title,value,note));
      detail.setAttribute("aria-label",title+" 镜像详情");
      const target=desktop?button("创建云电脑",newDesktop,"primary"):
        button("创建沙箱",()=>createSandbox({profile:id,image:value}),"primary");
      const digest=value.match(/sha256:([a-f0-9]{12})/);
      return group("image-row",group("image-title",element("h3",title),
        group("actions",element("small",environmentLabel(id)),digest?element("code",digest[1]):null)),
        element("span",origin,"badge "+(origin==="曾使用"?"":"good")),group("actions",detail,target));
    }));
    if (!found.length) images.append(group("empty",q?"没有匹配的镜像。":"暂无可选择的镜像。"));
    recipes.replaceChildren(...options.map(([name,description])=>{
      const ref=prepared[name];
      const title=environmentNames[name];
      const command="goldenhoop catalog build "+name;
      const info=button("详情",()=>{
        if (ref && local) return imageDetails(title,ref,environmentLabel(local.id)+" · "+description,
          group("reference-block",element("strong","进入终端后可以试试"),element("code",starterCommands[name]),
          copyButton("复制示例",starterCommands[name])),button("自定义资源",()=>createSandbox({profile:local.id,image:ref})));
        if (health.kubernetes_only) return openPanel(title,element("p",description),
          element("p",ref?"执行服务暂未就绪，请稍后刷新。":"此环境尚未登记，请联系管理员检查集群开发镜像目录。"));
        openPanel(title,element("p",description),element("p",local?
          "此服务尚未登记这套环境。管理员可以在安装向导中批量准备镜像。":
          "需要本机 Docker 和 gVisor。管理员可在安装向导中安装普通沙箱，再接入统一控制台。"),
          group("reference-block",element("strong","管理员也可在执行主机单独构建"),element("code",command),
            copyButton("复制构建命令",command)));
      });
      info.setAttribute("aria-label",title+" 环境详情");
      let start;
      if (local && ref) {
        start=button("一键启动",()=>startEnvironment(name,ref,local,start),"terminal-action");
        start.setAttribute("aria-label","一键启动 "+title);
      } else if (local && !health.instances) {
        start=button("启动本地镜像",()=>startEnvironment(name,"goldenhoop-env/"+name+":1",local,start));
      }
      const card=group("box recipe-card",group("section-title",element("h3",title),
        element("span",ref&&local?"已准备":local?"未登记":"未接入","badge "+(ref&&local?"good":""))),
        element("small",description),group("actions",info,ref&&local?button("分享",()=>exportRecipe(name,ref)):null,start));
      card.dataset.recipe=name;
      return card;
    }));
    if (!options.length) recipes.append(group("box empty","没有匹配的开发环境。"));
  }
  search.input.oninput=render;
  render();
  return [group("image-search",search.label,reset,count,importRecipe,skillLink()),imageSection,recipeSection,empty];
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
        const origin=panels.current();
        const snapshot = roots.find(s => s.id === source.input.value);
        const box = await request(boxPath(snapshot.source_sandbox_id));
        const defaults = {profile:box.profile, image:box.image, resources:box.resources,ttl_seconds:600};
        const release = await post(path + "/versions", {snapshot_id:snapshot.id, definition:{defaults},
          expected_current:t.current_version},replay);
        await operation(release.operation);
        await complete("模板版本已发布 · " + release.version.id,origin);
      }));
    }),button("停用模板",async () => {
      if (!await confirmAction("停用后将无法用 "+t.name+" 创建新沙箱。","停用模板")) return;
      await operation(await remove(path));
      await complete("模板已停用");
    },"danger"));
    return [t.name,t.current_version ? identifier(t.current_version) : "—",badge(t.state),buttons];
  });
  const start = button("新建模板", () => {
    const name = field("模板名称");
    const replay = key();
    openPanel("新建模板",form([name],"创建",async () => {
      const origin=panels.current();
      const result = await post("v1/templates",{name:name.input.value.trim()},replay);
      await operation(result.operation);
      await complete("模板已创建，请选择快照发布版本。",origin);
    }));
  });
  const sources = await imageSources();
  const available = profiles.filter(p => p.availability === "available");
  const result=environmentCatalog(sources,available);
  if (items.length || available.some(p=>p.capabilities.includes("rootfs_snapshot"))) {
    result.push(group("section-title",element("h2","我的模板"),start),
      table(["模板","当前版本","状态","操作"],rows,"暂无模板。可用就绪的根文件系统快照发布模板版本。"));
  }
  return result;
}

function poolProfiles() {
  return profiles.filter(p => p.availability === "available" && p.capabilities.includes("warm_pool"));
}

async function newPool(sources) {
  const catalog=health.resource_policy===1?await request("v1/sandboxes/catalog"):null;
  const available = poolProfiles().filter(p=>!p.id.startsWith("kubernetes-qemu")||sources.disks?.some(d=>d.profile===p.id));
  check(available.length,"没有可预热的运行环境。");
  const runtime = runtimeSelect(available);
  const image = imagePicker(sources,{pool:true});
  const hint = element("small");
  const limit=catalog?.environments.find(o=>o.name==="base")?.capacity?.limits?.warm_idle??8;
  const count = Array.from({length:Math.max(1,limit)},(_,i) => [String(i+1),(i+1)+" 个"]);
  const idle = select("最多保留",count);
  const minimum = select("至少保留",count);
  const size=select("开发沙箱规格",[["1000","1 核 · 1 GiB"],["2000","2 核 · 2 GiB"],["250","0.25 核 · 384 MiB"]]);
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
    const vm=p.id.startsWith("kubernetes-qemu");
    size.input.replaceChildren(...(vm?[["2 核 · 4 GiB","2000"],["4 核 · 8 GiB","4000"],["8 核 · 16 GiB","8000"]]:
      [["1 核 · 1 GiB","1000"],["2 核 · 2 GiB","2000"],["0.25 核 · 384 MiB","250"]]).map(([t,v])=>new Option(t,v)));
    size.label.hidden=size.input.disabled=desktop;
    idle.input.value = desktop || limit<2 ? "1" : "2";
    minimum.input.value = "1";
    constrain();
    hint.textContent = desktop
      ? "从实例默认镜像启动。领取时至少剩余 10 分钟，请为正常创建和恢复保留资源。"
      : "按领取量和节点余量补充。最少与最多数量相同时保持固定数量，已领取的沙箱不会再次分配。";
  }
  idle.input.onchange = minimum.input.onchange = constrain;
  runtime.input.onchange = update;
  update();
  openPanel("创建预热池",form([runtime,image,size,group("resource-fields",idle.label,minimum.label),forecast,hint],"创建预热池",async () => {
    const session = lifetime.signal;
    const p = profile(runtime.input.value);
    const desktop = p.id === "local-firecracker";
    const source = image.value();
    check(usableImage(p,source,true),"请选择预热镜像，或填写该运行环境要求的完整摘要。");
    check(!desktop || source === sources.desktop?.image,"默认桌面镜像不可用。请检查桌面服务。");
    const vm=p.id.startsWith("kubernetes-qemu");
    if(vm)check(sources.disks?.some(d=>d.profile===p.id&&d.image===source),"请先发布并选择 QEMU 镜像。");
    const template = {profile:p.id,image:source,ttl_seconds:desktop ? 1200 : vm?28800:900, metadata:{},
      resources:desktop ? {cpu_millis:1000,memory_bytes:536870912,pids:256} :
        {cpu_millis:Number(size.input.value),memory_bytes:size.input.value==="250"?402653184:Number(size.input.value)/1000*2**30*(vm?2:1),pids:p.id === "kubernetes-gvisor" ? p.max_resources.pids : 256},
      required_capabilities:desktop ? ["commands","files","memory_snapshot","network_isolation"] : vm?["network_isolation"]:["commands","files"]};
    if (+minimum.input.value < +idle.input.value) {
      template.metadata["goldenhoop.pool.min_idle"] = minimum.input.value;
      if (forecast.input.value === "5m") template.metadata["goldenhoop.pool.forecast"] = "5m";
    }
    const spec = {template,idle_replicas:Number(idle.input.value),min_remaining_seconds:desktop ? 600 : 120};
    const encoded = JSON.stringify(spec);
    if (encoded !== lastBody) { lastBody = encoded; replay = key(); }
    const origin=panels.current();
    const pool = await post(spec.idle_replicas>8?"v1/workbench/sandbox-pools":"v1/sandbox-pools",spec,replay);
    session.throwIfAborted();
    await complete("已提交预热池 · " + short(pool.id),origin);
  }));
}

async function nodeStatus() {
  try { return await request("v1/nodes"); }
  catch(error) {
    if (error.status===401 || error.name==="AbortError") throw error;
    return {failed:true,items:[]};
  }
}

function launchRoom(nodes,quotas) {
  const owner=ownerFor("kubernetes-gvisor");
  const quota=owner?quotas.find(q=>q.installation_id===owner.installation_id):quotas[0];
  const desktop=profile("local-firecracker");
  return liveCapacity(nodes,quotas,quota?.available?reservable(quota):null,
    desktop?.availability==="available" && desktop.capabilities.includes("memory_snapshot"),health.shared_control);
}

async function cluster() {
  const clusterScope=health?.instances?.find(i=>i.kind==="cluster") || accountScope();
  const isCluster=profiles.some(p=>p.placement==="kubernetes") || health.kubernetes_only || clusterScope?.kind==="cluster";
  const [nodes,summary]=await Promise.all([
    isCluster?nodeStatus():{items:[]},
    health.kubernetes_only?request("v1/overview"):Promise.all([request(scoped("v1/quota",clusterScope)),
      request(scoped("v1/sandbox-overview",clusterScope))]).then(([q,recent])=>({pools:[q],recent}))
  ]);
  const {pools:quotas,recent}=summary;
  const pending=recent.pending;
  const pools=element("a","管理预热池 →","skill-link");
  pools.href="#pools";
  const workload=group("box cluster-work",group("section-title",element("h2","工作负载"),pools),
    element("p",(summary.complete===false?"部分服务离线，仅统计在线任务。":"")+"运行中 "+recent.running+" · 等待或启动中 "+pending),
    element("small","实际创建还需通过调度和资源检查。预热实例在被领取前也会占用资源。"));
  if (pending) workload.dataset.pending="true";
  const details=element("details","","workspace-history");
  details.append(element("summary","运行环境与调度详情"),runtimeTable());
  return [...(isCluster?[clusterInventory(nodes,{button,openPanel,copyButton,refresh,quotas,shared:health.shared_control})]:[]),
    ...(isCluster && nodes.enabled && summary.complete!==false?[launchRoom(nodes,quotas)]:[]),workload,details];
}

async function warmPools() {
  const pools=await collection("v1/sandbox-pools");
  const enabled=poolProfiles().length>0;
  const current=[],past=[];
  let available=0,preparing=0,collecting=0;
  for (const pool of pools) {
    const path = "v1/sandbox-pools/" + uuid(pool.id);
    const desktop=pool.spec.template.profile==="local-firecracker";
    const title=desktop?"可休眠桌面 · XFCE":environmentLabel(pool.spec.template.profile);
    const retired=Boolean(pool.retired_at);
    const gone=retired && !(pool.ready || pool.starting || pool.collecting);
    const phase=gone?"已停用":retired?"停用中":pool.ready?"可领取":pool.refill_error?"补充失败":
      pool.starting?"准备中":pool.collecting?"回收中":"等待补充";
    const status=element("span",phase,"badge "+(gone?"":retired || pool.starting || pool.collecting?"waiting in-progress":
      pool.ready?"good":pool.refill_error?"bad":"waiting"));
    const reason=gone?"空闲实例已释放。已领取的实例单独管理。":retired?
      "停止补充，正在释放剩余实例。":pool.refill_error?"上一次补充未成功，请检查资源配额和节点状态。":
      "领取后会按预热策略补充空闲实例。";
    const inspect=button("详情",()=>{
      const raw=element("details","","reference");
      raw.append(element("summary","技术信息"),element("pre",JSON.stringify(pool,null,2)));
      openPanel("预热池 · "+short(pool.id),element("p",reason),
        group("row","预热池 ID",element("code",pool.id)),group("row","创建时间",date(pool.created_at)),
        group("row","累计领取",pool.claimed+" 次"),retired?group("row","停用时间",date(pool.retired_at)):null,raw);
    });
    const actions=group("actions");
    const keyName = "goldenhoop.console.pool." + health.installation_id + "." + pool.id;
    if (!retired && desktop && (pool.ready || sessionStorage.getItem(keyName))) {
      actions.append(button(health.shared_control?"领取并打开桌面":"领取并打开云电脑",async () => {
        const session = lifetime.signal;
        const send = (...args) => { session.throwIfAborted(); return request(...args); };
        const result = await provision(send,{keyName,poolId:pool.id,
          remember:id => notice("工作区 " + id),progress:message => notice(message)});
        session.throwIfAborted();
        if(health.shared_control){
          location.hash="sandbox/"+uuid(result.workspace_id)+"/desktop";
          notice("桌面沙箱已就绪");
        }else{
          location.hash="workspaces";
          notice("请连接云电脑 " + result.workspace_id);
        }
      }));
    }
    if (!retired && !desktop && (pool.ready || sessionStorage.getItem(keyName))) {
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
    actions.append(inspect);
    if (!retired) {
      actions.append(button("停用",async () => {
        if (await confirmAction("停止补充并回收未领取的实例？已领取的实例会继续运行。","停用预热池")) {
          await remove(path);
          await complete("已停止补充。回收完成后，此池将移入已停用记录。");
        }
      },"danger"));
    }
    const identity=group("box-name",element("strong",title),element("small","预热池 "+short(pool.id)));
    if (gone) {
      past.push([identity,date(pool.retired_at),pool.claimed+" 次","已释放",actions]);
      continue;
    }
    available+=retired?0:pool.ready;
    preparing+=retired?0:pool.starting;
    collecting+=pool.collecting+(retired?pool.ready+pool.starting:0);
    current.push(group("box warm-pool",group("section-title",group("actions",identity,status),actions),
      group("node-facts",element("span","可领取 "+(retired?0:pool.ready)+" / "+pool.spec.idle_replicas),
        element("span","准备中 "+pool.starting),element("span","回收中 "+pool.collecting),
        element("span","累计领取 "+pool.claimed+" 次")),element("small",reason)));
  }
  const intro=group("box pool-intro",group("section-title",element("h2","提前准备常用沙箱"),
    enabled?button("新建预热池",async()=>newPool(await imageSources({pools})),"primary"):null),
    element("p","预热池会提前启动空闲实例，领取时可以少等一会儿。未领取的实例也占用名额。"),
    group("node-facts",element("strong","可领取 "+available),element("span","准备中 "+preparing),
      element("span","待释放 "+collecting)));
  if (current.length) intro.dataset.live="true";
  if (preparing || collecting) intro.dataset.pending="true";
  const result=[intro,...current];
  if (!current.length) result.push(group("box empty",element("strong","没有正在使用的预热池"),
    element("p",enabled?"按需创建沙箱时，无需设置预热池。":"当前没有可预热的环境。")));
  if (past.length) {
    const history=element("details","","workspace-history");
    history.append(element("summary","已停用 · "+past.length),table(["预热池","停用时间","累计领取","空闲实例","操作"],past));
    result.push(history);
  }
  return result;
}

async function keys() {
  const session = lifetime.signal;
  const unified=Boolean(health.instances);
  const [boxes,records,events]=await Promise.all([collection("v1/sandboxes").catch(error=>{
    if (error.status===403) return [];
    throw error;
  }), unified ? request("v1/api-keys").then(p=>p.items) : [],unified?[]:recentAudit(null)]);
  session.throwIfAborted();
  const grant = select("权限", [["read","只读"],["read,execute","读取和执行"],["read,write,execute","读写和执行"],
    ...(health?.dev_workspaces?[["read,write,execute,network","读写、执行和联网管理"]]:[])]);
  const live = boxes.filter(b => b.cleanup !== "complete" && !["terminated","failed","stopping"].includes(b.state));
  const target = optionList("授权范围",[
    ...live.map(b => ({value:b.id,label:short(b.id)+" · "+environmentLabel(b.profile),note:"只授权所选资源 · "+b.id})),
    {value:"all",label:unified?"全部资源（包含所有沙箱）":"全部资源",note:"覆盖当前和未来创建的资源。仅授权单个任务时，请选择具体资源。"}
  ],{manual:"指定其他沙箱 ID",search:"搜索沙箱、镜像或运行环境"});
  const hours = quantity("有效期","小时",[[1,"1 小时"],[8,"8 小时"],[24,"1 天"],[168,"7 天"],[720,"30 天"]],24);
  hours.limits(720);
  const choices = new Map([...sessionKeys].map(([value])=>[value,"本次签发"]));
  for (const k of [...records].reverse()) if (!k.revoked_at) choices.set(k.id,date(k.created_at));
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
    if (resources === "all" && !await confirmAction(unified?"授权范围包括当前和以后创建的所有沙箱及其桌面。":"该权限将覆盖当前和以后创建的所有沙箱。","授权全部资源")) return;
    const expires_at = new Date(Date.now() + hours.value() * 3600000).toISOString();
    const issued = await request("v1/api-keys",{method:"POST",body:{
      permissions:grant.input.value.split(","),resources,expires_at}});
    session.throwIfAborted();
    const issuedId = uuid(issued.key.id);
    sessionKeys.set(issuedId,true);
    openPanel("新令牌仅显示一次",element("small","密钥 ID 用于查询和撤销。令牌用于登录，请妥善保管。"),
      group("row",element("code",issuedId),copyButton("复制 ID",issuedId)),
      element("pre",issued.token),copyButton("复制令牌",issued.token));
    await refresh();
  });
  const perms=k=>k.permissions.map(p=>({read:"读取",write:"写入",execute:"执行",network:"网络",templates:"模板管理",template_use:"使用模板"})[p]||p).join("、");
  const status=k=>k.pending_revocations?"入口已禁用，等待 "+k.pending_revocations+" 个服务确认":k.revoked_at?"已撤销":Date.parse(k.expires_at)<=Date.now()?"已过期":"有效";
  const scope=k=>k.resources==="all"?"全部资源":k.resources.sandboxes.map(short).join("、");
  async function inspectKey(keyId) {
    const stillHere=panels.guard();
    const path = "v1/api-keys/" + keyId;
    const data = await request(path);
    session.throwIfAborted();
    if (!stillHere()) return;
    check(data.id === keyId,"密钥记录与所选 ID 不一致。");
    const actions = group("actions",copyButton("复制 ID",keyId));
    if(health.agent_pairing===1&&data.resources==="all"&&status(data)==="有效"){
      actions.append(button("轮换密钥",async()=>{
        if(!await confirmAction("新密钥将沿用项目、权限与原有效期。旧密钥会立即失效。","确认轮换"))return;
        const issued=await post(path+"/rotate",{});
        session.throwIfAborted();
        check(issued.key.id!==keyId&&issued.key.expires_at===data.expires_at,"请重新检查轮换记录。");
        sessionKeys.delete(keyId);
        openPanel("密钥已轮换",element("p","请将新令牌保存到客户端的安全配置中。令牌只显示一次，请勿粘贴到对话中。"),
          group("actions",identifier(issued.key.id),copyButton("复制令牌",issued.token)));
      }));
    }
    if (!data.revoked_at || data.pending_revocations) actions.append(button(data.pending_revocations?"重试撤销":"撤销密钥",async () => {
      if (await confirmAction("使用密钥 "+short(data.id)+" 的连接将失去访问权限。","撤销密钥")) {
        const origin=panels.current();
        const record = await remove(path);
        session.throwIfAborted();
        check(record.revoked_at, "服务尚未确认撤销。");
        sessionKeys.delete(keyId);
        await complete("已撤销密钥 · " + data.id,origin);
      }
    },"danger"));
    const technical=element("details","","reference");
    technical.append(element("summary","技术信息"),element("pre",JSON.stringify(data,null,2)));
    openPanel("密钥权限",group("row","密钥 ID",element("code",keyId)),
      group("row","状态",status(data)),group("row","权限",perms(data)),
      group("row","范围",unified && !records.some(k=>k.id===keyId)?"旧单实例密钥 · "+scope(data):scope(data)),
      group("row","有效期至",date(data.expires_at)),actions,technical);
  }
  const inspect=form([id],"检查密钥",()=>inspectKey(uuid(id.value())));
  const intro=group("box key-issue",element("h2","签发访问密钥"),create);
  if (!unified) return [group("settings-group",intro,group("box",element("h2","查询与撤销"),inspect))];
  const find=element("details","","workspace-history");
  find.append(element("summary","通过密钥 ID 查询，包括旧密钥"),inspect);
  const list=group("box key-list",group("section-title",element("h2","已签发的密钥"),skillLink()),
    element("small","密钥按授权范围访问沙箱及其桌面。仅授权当前运行实例时，重开或唤醒后需重新授权。"),
    table(["密钥","权限与范围","状态","操作"],records.map(k=>[
      group("box-name",identifier(k.id),element("small","到期 "+date(k.expires_at))),
      group("box-name",element("span",perms(k)),element("small",scope(k))),
      element("span",status(k),"badge "+(status(k)==="有效"?"good":"")),
      button("管理",()=>inspectKey(uuid(k.id)))
    ]),"还没有统一密钥。请先选择权限和授权范围，再签发密钥。"),find);
  return [group("key-layout",intro,list)];
}

async function audit() {
  const unified=Boolean(health.instances);
  const list=group("");
  let after=0,through;
  const history=[];
  const more=button("加载更多",load);
  const actions={read:"读取",write:"写入",execute:"执行",key_create:"签发密钥",key_revoke:"撤销密钥",audit:"查询审计",network:"网络策略"};
  const actors={bootstrap:"管理员",api_key:"API 密钥",anonymous:"未登录",system:"系统"};
  const phases={created:"已创建",revoked:"已撤销",completed:"已完成",authorized:"已授权",denied:"已拒绝",requested:"已请求",rejected:"已拒绝",accepted:"已接受",finished:"已完成"};
  async function load() {
    const query=new URLSearchParams();
    if (unified) {
      if (after) query.set("before",after);
    } else {
      query.set("after",after);query.set("limit",100);
      if (through!=null) query.set("through",through);
    }
    const page=await request((unified?"v1/activity":"v1/audit")+"?"+query);
    if (unified) after=page.next_before;
    else {
      through??=page.through_sequence;
      check(through===page.through_sequence,"审计记录范围已改变。");
      after=page.next_after;
    }
    more.hidden=after==null;
    history.push(...page.items);
    history.sort((a,b)=>Date.parse(b.timestamp)-Date.parse(a.timestamp));
    list.replaceChildren(table(["时间","主体","操作","阶段","HTTP","记录"],history.map(e=>
      [date(e.timestamp),group("box-name",element("span",actors[e.actor]||e.actor),e.key_id?identifier(e.key_id):null),
       actions[e.action]||e.action,phases[e.phase]||e.phase,String(e.http_status??"—"),detail("查看",e)])));
  }
  await load();
  return [list,group("actions",more)];
}

function settings() {
  const seconds = select("常规页面刷新", [["0","手动"],["15","15 秒"],["60","1 分钟"]]);
  seconds.input.value = String(intervalSeconds);
  seconds.input.onchange = () => {
    intervalSeconds = Number(seconds.input.value);
    schedule();
    notice((intervalSeconds?"已设置每 "+intervalSeconds+" 秒刷新":"常规页面已设为手动刷新")+"。监控、Skill 能力和进行中的任务会自动更新。");
  };
  const config=JSON.stringify({mcpServers:{goldenhoop:{command:"goldenhoop",args:["--endpoint",root.href,"mcp"]}}},null,2);
  const info=group("box",element("h2","当前连接"),group("row","服务地址",element("code",root.href)),
    group("row","服务版本",element("code",health.version)),group("row","执行服务",badge(health.worker_ready?"ready":"pending")),
    group("actions",copyButton("复制地址",root.href),copyButton("复制安装 ID",health.installation_id)));
  const prefs=group("box",element("h2","本次会话"),seconds.label,
    element("small","监控和 Skill 能力每 10 秒更新，进行中的任务每 3 秒检查一次。打开弹窗或切换标签页时暂停。"));
  const client=group("box",group("section-title",element("h2","MCP 客户端"),copyButton("复制配置",config)),
    element("p","客户端通过 GOLDENHOOP_API_TOKEN 登录。配置文件不含令牌。"),element("pre",config));
  const result=[group("settings-group",info,prefs)];
  if(health.resource_policy===1&&access?.administrator)result.push(group("box",group("section-title",element("h2","资源策略"),
    button("管理资源策略",editResourcePolicy)),element("p","系统按节点和存储余量计算可用资源。可为全局、用户或模板设置上限，并回收停用账号的资源。")));
  if (health.instances) {
    const technical=element("details","","workspace-history");
    technical.append(element("summary","执行服务详情"),table(["已接入服务","执行服务","运行环境","操作"],
    health.instances.map(i=>[memberLabel(i),badge(!i.online?"unavailable":i.worker_ready?"ready":"pending"),
      i.profiles.filter(id=>profile(id)?.availability==="available").map(runtimeName).join("，")||"—",
      copyButton("复制安装 ID",i.installation_id)])));
    result.push(technical);
  }
  return [...result,client];
}

let sandboxFilter = {query:"",state:"current",profile:""};
async function visitSandboxes(source, filter) {
  sandboxFilter=filter;
  history.pushState({sandboxesFrom:source},"","#sandboxes");
  panels.reset();
  window.scrollTo(0,0);
  await refresh();
}

async function sandboxes() {
  const boxes = await visibleSandboxes();
  const search = field("搜索",sandboxFilter.query,"search",{required:false,placeholder:"沙箱 ID、镜像或运行环境"});
  const status = select("状态",[["current","当前沙箱"],["running","运行中"],["attention","需关注"],["past","已回收"],["all","全部记录"]]);
  status.input.value = sandboxFilter.state;
  const names = [...new Set(boxes.map(b => b.profile))];
  const runtime = select(health.kubernetes_only?"任务类型":"运行环境",[["","全部环境"],...names.map(id => [id,environmentLabel(id)])]);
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
    notice("已清空筛选条件");
  });
  search.input.oninput = status.input.onchange = runtime.input.onchange = draw;
  draw();
  const list=[group("box sandbox-search",search.label,status.label,runtime.label,group("actions",clear,count)),area];
  const from=history.state?.sandboxesFrom;
  if (from==="overview" || from==="workspaces") {
    const link=element("a",from==="overview"?"← 返回运行概览":"← 返回云电脑","return-to-list");
    link.href="#"+from;
    link.onclick=e=>{
      if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      e.preventDefault();
      history.back();
    };
    list.unshift(link);
  }
  return list;
}

const jobs=jobBoard({request,post,button,form,panels,complete,confirmAction,streamEvents,notice,refresh,createSandbox,key,variableFields,
  capabilities:()=>access,shared:()=>health?.shared_control,feed:()=>health?.task_feed===1,inspectDisk:t=>workbench.inspectDisk(t),targets:async()=>(await workbench.inventory()).rows,background:()=>operations});
const operations=operationCenter({button,openPanel,panels,notice,userMessage,confirmAction});
function makeWorkbench(){
  return workspaceUI({
    get health(){return health},get profiles(){return profiles},get access(){return access},login:lifetime.signal,
    get interval(){return intervalSeconds},setIntervalSeconds(n){intervalSeconds=n;schedule()},
    request,post,remove,collection,operation,complete,button,form,panels,openPanel,notice,refresh,perform,confirmAction,
    until,check,uuid,key,base64,decode,root,copyButton,detail,terminal,jobs,streamEvents,center,capable,files,hostStatus:nodeStatus,developmentCenter,
    desktopAction,previewServices,executionLog,timeline,handoff,capture,clone,removeSnapshot,memoryCopies,changeBox,
    operations,userMessage,environmentNames,launchForm,profile,runtimeTable,legacyTemplates:templates,
    legacySandboxes:sandboxes,legacyDesktop:desktops,createSandbox,sessionExecutions,sessionKeys
  });
}
function center(){
  return projectCenter({request,post,remove,key,button,form,panels,complete,notice,confirmAction,refresh,development:health?.dev_workspaces,
    profiles,operation,terminal,files,createSandbox,preview:previewServices,jobs,copyButton,decode,check,
    images:p=>({boxes:[],pools:[],prepared:ownerFor(p.id)?.catalog||{},
      approved:health.instances?.flatMap(m=>Object.entries(m.images||{}))||[]})});
}
const views = {
  users:()=>accountModule.directory(accountContext()),
  projects:()=>center().view(),files:()=>workbench.storage(),
  archives:()=>workbench.archives(),volumes:()=>workbench.volumes(),images:()=>workbench.images(),
  network:()=>workbench.network(),connections:()=>workbench.connections(),client:()=>workbench.preferences(),sandbox:()=>workbench.detail(),
  team:()=>workbench.context.flow.teamPage(),
  "team-home":()=>workbench.context.flow.teamPage(true),
  jobs:()=>health.workflow&&access?.personal?workbench.context.flow.tests():jobs.view(),
  "test-runs":()=>workbench.context.flow.tests(),
  overview, sandboxes:()=>workbench.list(location.hash==="#workspaces"?"desktop":undefined),
  workspaces:desktops,
  snapshots, templates:()=>workbench.templates(), cluster, pools:warmPools,
  skill:async()=>workbench.integrations(await skillView({health,profiles,request,copyButton,environmentNames,installer:workbench.installer})), evaluation: () => evaluation({button,form,openPanel}), keys, audit, settings
};
let intervalSeconds = 0;
let timer;
function schedule() {
  clearTimeout(timer);
  if (!token || !["#overview","#projects","#team-home","#files","#jobs","#test-runs","#cluster","#workspaces","#sandboxes","#snapshots","#pools","#skill","#images","#archives",""].includes(location.hash)) return;
  const busy=content.querySelector(".in-progress,[data-pending=true]");
  const live=content.querySelector("[data-live=true]");
  const delay=busy?3000:live?10000:intervalSeconds*1000;
  if (!delay) return;
  timer=setTimeout(()=>{
    if (skipUpdate()) schedule();
    else refresh(true);
  },delay);
}

function skipUpdate() {
  return document.hidden || dialog.open || document.querySelector(".confirmation[open]") ||
    content.querySelector("button[aria-busy=true],.gh-points[aria-busy=true],.gh-point-buttons .gh-danger") ||
    (content.contains(document.activeElement) && document.activeElement.matches("input,select,textarea"));
}

async function refresh(quiet=false) {
  if (!token) return;
  clearTimeout(timer);
  const view = ++activeView;
  const route = location.hash.slice(1);
  const {name,blocked}=navigation(route,access,health,!!accountSignIn);
  if(!quiet)workbench?.leaveUnless(route);
  byId("shell").classList.toggle("in-sandbox",name==="sandbox");
  const create = byId("create");
  create.textContent = name === "workspaces"&&!health.shared_control ? "＋ 创建云电脑" : "＋ 新建沙箱";
  create.onclick = () => perform(create,() => name === "workspaces" ? newDesktop() : createSandbox());
  if (!quiet) {
    create.hidden = true;
    content.setAttribute("aria-busy","true");
    // An old page may contain controls with the same names but another scope.
    content.inert=true;
  }
  byId("notice").textContent="";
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
    if(blocked)throw new Error("此页面需要管理员权限。请返回沙箱，或用管理员令牌登录。");
    let hideCreate = !(health.shared_control?["sandboxes","templates"]:["overview","sandboxes"]).includes(name) || !runtimes.some(p => p.availability==="available");
    if (name === "workspaces" && health.worker_ready) {
      const vm = profile("local-firecracker");
      if (vm?.availability === "available" && vm.capabilities.includes("memory_snapshot")) {
        const defaults = await request("desktop/defaults.json").catch(error => {
          if (error.status === 404) return null;
          throw error;
        });
        if (view !== activeView) return;
        hideCreate = !/^sha256:[0-9a-f]{64}$/.test(defaults?.image);
      }
    }
    create.hidden=hideCreate||(access?.personal?
      !access.actions?.some(a=>a.id==="sandbox_launch"&&a.authorized):
      access?.global_access===false||access?.actions?.some(a=>a.id==="sandbox_create"&&a.authorized===false));
    const revision=/^[a-f0-9]{40}$/.test(identity.build_revision)?identity.build_revision:"";
    byId("version").textContent = "v" + identity.version + (revision ? " · "+revision.slice(0,8) : "");
    byId("version").title = revision;
    const placement = health.instances ? "统一控制台" : profiles.some(p => p.placement === "kubernetes") ? "集群实例" :
      profile("local-firecracker")?.capabilities.includes("memory_snapshot") ? "桌面实例" : "当前实例";
    const partial=health.instances?.some(i=>i.online===false || i.worker_ready===false);
    const connection=health.worker_ready?(partial?"部分服务不可用":"已连接"):"等待执行服务";
    const status=byId("identity");
    status.title=placement+" · "+location.host+" · "+connection;
    status.replaceChildren(element("strong",connection),element("span",location.host));
    byId("shell").classList.toggle("degraded",!health.worker_ready||!!partial);
    byId("identity").classList.toggle("online", health.worker_ready && !partial);
    if(health.workflow&&workbench?.context){
      const ctx=workbench.context;
      if(!ctx.flow){
        const {projectFlow}=await import("./flow.js");
        if(view!==activeView||ctx.login.aborted)return;
        ctx.flow=projectFlow(ctx);
      }
      await ctx.flow.sync(name);
    }else byId("projectScope").hidden=true;
    if(view!==activeView)return;
    const flow=workbench?.context?.flow;
    // A platform project is visible to the administrator before joining.
    // Never fetch member-only records or default a write to personal space.
    if(flow?.inspecting)create.hidden=true;
    const nodes = flow?.inspecting&&["team-home","templates","files","jobs","test-runs","snapshots","archives"].includes(name)
      ? await flow.teams.inspect(name) : await views[name]();
    if (view === activeView && !(quiet && skipUpdate())) {
      const open=quiet?[...content.querySelectorAll("details")].map(d=>d.open):[];
      content.replaceChildren(...nodes);
      workbench?.mounted(route);
      if (quiet) content.querySelectorAll("details").forEach((d,i)=>{if (i<open.length) d.open=open[i];});
      return true;
    }
  } catch (error) {
    if (view === activeView) {
      if (!quiet) content.replaceChildren();
      byId("notice").textContent=(quiet?"更新失败，保留上次结果。":"")+userMessage(error);
      byId("notice").classList.add("error");
    }
  } finally {
    if (view === activeView) {
      content.inert=false;
      content.removeAttribute("aria-busy");
      schedule();
    }
  }
}

let accountModule,accountSignIn,currentUser;
let sessionEnd;
function accountContext(){
  const caller=token,session=lifetime.signal;
  return {identity:currentUser,openPanel,panels,button,group,table,copyButton,confirmAction,notice,refresh,disconnect,
    async call(action,data){
      session.throwIfAborted();
      try{
        const result=await accountModule.authRequest(action,data,caller);
        session.throwIfAborted();return result;
      }catch(err){
        if(caller===token&&currentUser&&err.status===401)disconnect("登录已失效，请重新登录。");
        throw err;
      }
    }
  };
}
async function enterConsole(login,resuming=false){
  const scope=lifetime.signal;
  token=login.session;
  currentUser=login.user;
  try{
    check(window.isSecureContext,"远程连接控制台需要 HTTPS。");
    const identity=await request("healthz");
    scope.throwIfAborted();
    uuid(identity.installation_id);
    const capabilities=await request("v1/capabilities").catch(error=>{if(currentUser||error.status===401)throw error;return null});
    scope.throwIfAborted();
    health=identity;
    access=capabilities?.installation_id===identity.installation_id?capabilities:null;
    if(currentUser){
      check(access&&!access.administrator,"账号权限校验失败，请重新登录。");
      if(!resuming)accountModule.remember(login.resume);
      access.personal=true;
      if(!["sandboxes","sandbox","templates","files","archives","client","",...(health.workflow?["snapshots","jobs","test-runs","team","team-home"]:[])].includes(location.hash.slice(1).split("/")[0])){
        history.replaceState(null,"","#sandboxes");
      }
      const remaining=Date.parse(login.expires_at)-Date.now();
      check(remaining>0,"本次登录已到期，请重新登录。");
      sessionEnd=setTimeout(()=>disconnect("本次登录已到期，请重新登录。"),Math.min(remaining,2147483647));
    }
    const who=byId("userIdentity");who.hidden=!currentUser;
    if(currentUser){
      who.textContent=currentUser.email+" · "+(currentUser.role==="developer"?"开发者":"只读");
      who.title="修改密码";who.onclick=()=>accountModule.changePassword(accountContext());
    }
    byId("logout").textContent=currentUser?"退出登录":"断开连接";
    workbench=makeWorkbench();
    byId("shell").hidden=false;byId("login").hidden=true;
    await refresh();
  }catch(error){
    if(!scope.aborted)disconnect("",resuming&&![401,403].includes(error.status));
    throw error;
  }
}

function disconnect(hint="",preserve=false) {
  clearTimeout(sessionEnd);
  if(!preserve&&currentUser){
    accountModule.remember();
    if(token)accountModule.authRequest("logout",{},token,true).catch(()=>{});
  }
  currentUser=null;
  byId("userIdentity").replaceChildren();byId("userIdentity").hidden=true;
  byId("userIdentity").onclick=null;
  accountSignIn?.reset(typeof hint==="string"?hint:"");
  jobs.reset();
  panels.reset();
  workbench?.dispose();workbench=null;access=null;operations.clear();
  sessionExecutions.clear();
  sessionKeys.clear();
  catalogQuery="";
  launching.clear();
  overviewPort = "";
  lifetime.abort();
  notice("");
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
  submit.setAttribute("aria-busy","true");
  submit.textContent="正在连接…";
  const accessToken = byId("secret").value.trim();
  byId("secret").value = "";
  try {
    await enterConsole({session:accessToken});
    accountModule?.remember();
  } catch (error) {
    if(accountSignIn)byId("useToken").click();
    byId("loginError").textContent = error.status===401?"令牌不匹配，请核对当前登录入口和令牌。":userMessage(error);
  } finally { submit.disabled = false;submit.removeAttribute("aria-busy");submit.textContent="连接控制台"; }
};
byId("endpoint").textContent = root.href;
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
if(accountsAvailable){
  try{
    accountModule=await import("./accounts.js");
    const options=await accountModule.authRequest("options");
    if(options.email_login){
      let message="";
      if(!loginProof){
        byId("authenticate").hidden=true;
        byId("loginStatus").textContent="正在检查登录状态…";
        try{
          const saved=await accountModule.restore();
          if(saved)await enterConsole(saved,true);
        }catch(err){message=err.message}
      }
      accountSignIn=accountModule.signIn(options,loginProof,enterConsole);
      if(message)byId("loginStatus").textContent=message;
    }
  }catch{
    byId("loginStatus").textContent="邮箱登录暂不可用，仍可使用访问令牌。";
  }
}
loginProof=null;
byId("authenticate").querySelector("button").disabled=false;
byId("account").onclick=()=>workbench?.account();
byId("logout").onclick = ()=>{disconnect();history.replaceState(null,"",location.pathname)};
byId("refresh").onclick = event => perform(event.currentTarget,async ()=>{
  if (await refresh()) notice(byId("heading").textContent+"已刷新");
});
window.addEventListener("hashchange", async () => {
  const route=location.hash.slice(1);
  panels.reset();
  if(workbench&&!await workbench.approveNavigation(route))return;
  if(route===location.hash.slice(1))await refresh();
});
// A reload or back/forward cache transition is not a logout. Tear down
// viewers, polling and in-memory state and revalidate before displaying it.
window.addEventListener("pagehide",()=>disconnect("",true));
window.addEventListener("pageshow",event=>{if(event.persisted)location.reload()});
