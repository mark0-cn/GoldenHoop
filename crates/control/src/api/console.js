import { check, provision, state, until as poll, uuid } from "./provision.js";

const byId = id => document.getElementById(id);
const root = new URL("../", location.href);
const dialog = byId("panel");
const content = byId("content");
const body = byId("dialogBody");
const links = [...document.querySelectorAll("nav a")];
const key = () => crypto.randomUUID();
const date = value => value ? new Date(value).toLocaleString("zh-CN", {hour12: false}) : "—";
const bytes = size => size == null ? "—" : size >= 1024 ** 3
  ? (size / 1024 ** 3).toFixed(1) + " GiB" : (size / 1024 ** 2).toFixed(1) + " MiB";
const short = id => String(id).slice(0, 8);
let token = "";
let health;
let profiles = [];
let activeView = 0;
let lifetime = new AbortController();
let closePanel;
const labels = {
  running:"运行中", pending:"等待中", starting:"启动中", stopping:"停止中", terminated:"已终止",
  unavailable:"不可用", unknown:"未确认", failed:"失败", complete:"已回收", cancelled:"已取消",
  paused:"已暂停", pausing:"暂停中", active:"可用", hibernated:"已休眠", hibernating:"休眠中",
  resuming:"恢复中", discarding:"回收中", discarded:"已回收", succeeded:"成功", ready:"就绪",
  available:"可用", collected:"已回收", retired:"已退役", rejected:"已拒绝", applied:"已送达"
};

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function group(className, ...children) {
  const node = element("div", null, className);
  node.append(...children.filter(child => child != null));
  return node;
}

function badge(value) {
  const tone = ["unknown","unavailable","failed","rejected"].includes(value) ? "bad"
    : ["running","available","active","complete","ready","succeeded"].includes(value) ? "good"
    : ["pending","hibernating","resuming","stopping","starting"].includes(value) ? "waiting" : "";
  return element("span", labels[value] || value || "—", "badge " + tone);
}

function notice(message, error = false) {
  const target = dialog.open ? byId("dialogError") : byId("notice");
  target.classList.toggle("error", error);
  target.textContent = message;
}

// Pending polls must never resume with the next operator's credentials.
function until(observe) {
  const session = lifetime.signal;
  return poll(() => {
    session.throwIfAborted();
    return observe();
  });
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

function field(text, value = "", type = "text", attrs = {}) {
  const label = element("label", text);
  const input = element("input");
  Object.assign(input, { type, value, required:true, autocomplete:"off" }, attrs);
  label.append(input);
  return { label, input };
}

function select(text, options) {
  const label = element("label", text);
  const input = element("select");
  for (const [value, title] of options) input.add(new Option(title, value));
  input.required = true;
  label.append(input);
  return { label, input };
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

function table(headers, rows, empty = "暂无记录") {
  if (!rows.length) return group("box empty", empty);
  const table = element("table");
  const header = table.createTHead().insertRow();
  for (const title of headers) header.append(element("th", title));
  const tbody = table.createTBody();
  for (const cells of rows) {
    const row = tbody.insertRow();
    for (const value of cells) row.insertCell().append(value ?? "—");
  }
  return group("box table", table);
}

function identifier(id) {
  const node = element("code", short(id));
  node.title = id;
  return node;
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
    check(["pending","running"].includes(current.state), current.error?.message || "操作失败 · " + id);
    return null;
  });
}

async function complete(message) {
  dialog.close();
  await refresh();
  notice(message);
}

function createSandbox(defaults) {
  const enabled = profiles.filter(p => p.availability === "available");
  check(enabled.length, "没有可用的运行时，请检查 worker 和运行时配置。");
  check(!defaults || enabled.some(p => p.id === defaults.profile), "该镜像原先使用的运行时当前不可用。");
  const runtime = select("运行时", enabled.map(p => [p.id, p.id]));
  const image = field("镜像名称或已核验的 SHA-256", defaults?.image || "");
  const ttl = field("有效期（秒）", "600", "number", {min:1});
  const cpu = field("CPU（毫核）", "1000", "number", {min:1});
  const ram = field("内存（MiB）", "512", "number", {min:1});
  const info = element("small");
  const selected = () => profile(runtime.input.value);
  function limits() {
    const p = selected();
    cpu.input.max = p.max_resources.cpu_millis;
    ram.input.max = Math.floor(p.max_resources.memory_bytes / 1048576);
    ttl.input.max = p.max_ttl_seconds;
    info.textContent = (p.id === "local-runc-dev" ? "仅用于受信任的代码。 " : "") +
      "上限 " + cpu.input.max + " 毫核 / " + ram.input.max + " MiB / " + ttl.input.max + " 秒";
  }
  runtime.input.value = defaults?.profile || enabled.find(p => p.id === "local-gvisor")?.id || enabled[0].id;
  runtime.input.onchange = limits;
  limits();
  const replay = key();
  openPanel("创建沙箱", form([runtime, info, image, cpu, ram, ttl], "创建并等待就绪", async () => {
    const p = selected();
    const created = await post("v1/sandboxes", {profile:p.id, image:image.input.value.trim(),
      ttl_seconds:ttl.input.valueAsNumber, resources:{cpu_millis:cpu.input.valueAsNumber,
        memory_bytes:ram.input.valueAsNumber * 1048576, pids:Math.min(256, p.max_resources.pids)}}, replay);
    notice("等待沙箱 " + created.sandbox.id);
    await operation(created.operation);
    const box = await request(boxPath(created.sandbox.id));
    check(box.state === "running" && box.profile === p.id, "沙箱尚未进入运行状态。");
    await complete("沙箱已就绪 · " + box.id);
  }));
}

async function changeBox(box, action) {
  const path = boxPath(box.id);
  if (action === "terminate" && !confirm("终止沙箱 " + box.id + " 并回收其临时数据？")) return;
  const op = action === "terminate" ? await remove(path) : await post(path + "/" + action);
  await operation(op);
  const current = await request(path);
  if (action === "terminate") {
    check(current.state === "terminated" && current.cleanup === "complete", "回收尚未确认 · " + box.id);
  }
  await complete(labels[current.state] + " · " + box.id);
}

function sandboxActions(box) {
  const actions = group("actions", detail("详情", box));
  actions.append(button("执行日志", () => executionLog(box)));
  if (box.state === "running") {
    actions.append(button("终端", () => terminal(box)), button("文件", () => files(box)));
    if (["local-gvisor","local-runc-dev"].includes(box.profile) && capable(box,"commands")) {
      actions.append(button("服务预览", () => previewServices(box)));
    }
    actions.append(button("任务时间轴", () => timeline(box.id)));
    if (capable(box, "rootfs_snapshot")) actions.append(button("拍快照", () => capture(box)));
    if (capable(box, "pause")) actions.append(button("暂停", () => changeBox(box, "pause")));
  }
  if (box.state === "paused") actions.append(button("继续", () => changeBox(box, "resume")));
  if (box.cleanup !== "complete" && box.state !== "stopping")
    actions.append(button("终止", () => changeBox(box, "terminate"), "danger"));
  return actions;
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

async function timeline(sandbox) {
  const items = [];
  let after = 0, through;
  do {
    const params = new URLSearchParams({after,limit:500});
    if (through != null) params.set("through",through);
    const page = await request("v1/audit?"+params);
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
    [date(e.timestamp),e.action,e.phase,String(e.http_status ?? "—"),element("code",e.target_id || "—")])));
  openPanel("任务时间轴 · "+short(sandbox),exportTrace,log);
}

function executionLog(box) {
  const id = field("执行 ID");
  const output = element("pre", "", "terminal");
  const stop = new AbortController();
  const read = form([id], "查看执行日志", async () => {
    const execution = await request("v1/executions/" + uuid(id.input.value.trim()));
    check(execution.sandbox_id === box.id, "执行记录与沙箱不匹配。");
    output.replaceChildren();
    await streamEvents(execution.id, output, stop.signal);
  });
  openPanel("执行日志 · " + short(box.id), read, output);
  closePanel = () => stop.abort();
}

function sandboxTable(boxes) {
  return table(["沙箱 / 镜像","运行时","状态","到期时间","操作"], boxes.map(box => [
    group("",identifier(box.id),element("small",box.image)), element("code",box.profile), badge(box.state),
    date(box.expires_at), sandboxActions(box)
  ]), "暂无沙箱。选择「创建沙箱」开始运行任务。");
}

async function overview() {
  const [boxes, resources] = await Promise.all([collection("v1/sandboxes"), request("v1/host-resources")]);
  const card = (title, value) => group("card",element("small",title),element("strong",value));
  const live = boxes.filter(b => b.cleanup !== "complete");
  return [group("cards",card("运行中沙箱",live.filter(b => b.state === "running").length),
    card("逻辑 CPU",resources.logical_cpus ?? "—"),card("可用内存",bytes(resources.available_memory_bytes)),
    card("根分区可用空间",bytes(resources.available_disk_bytes))),
    group("row",element("h2","当前沙箱"),element("small","资源数据来自 API 进程可见的系统")),
    sandboxTable(live.slice(0,8)),
    element("h2","运行时"), runtimeTable(),
    element("h2","启动与恢复耗时"),
    table(["运行时","操作","成功样本","P50","P95"], (resources.startup_samples || []).map(s =>
      [s.profile,s.operation === "create" ? "创建" : "快照恢复",String(s.count),s.p50_ms+" ms",s.p95_ms+" ms"]),
      "尚无已完成的启动样本。")];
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
        check(result.execution_id === sid && result.sequence === sequence, "命令回执不匹配。");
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
  const goal = {hibernate:"hibernated",resume:"active",discard:"discarded"}[action];
  const result = await until(async () => {
    const item = await state(request,id);
    const expected = before.generation + Number(action === "resume" && item.phase === "active");
    check(item.generation === expected && !["failed","unavailable"].includes(item.phase),
      "桌面操作未完成 · " + item.phase);
    return item.phase === goal ? item : null;
  });
  await complete("工作区 " + short(id) + " · " + labels[result.phase]);
}

async function desktops() {
  let items;
  try {
    items = await collection("v1/workspaces");
  } catch (error) {
    if (error.status !== 404) throw error;
    return [group("box empty","当前服务未启用桌面接口。请连接安装了可休眠桌面的实例。")];
  }
  const controls = {active:[["连接","connect"],["休眠","hibernate"]],
    hibernated:[["恢复","resume"],["删除快照","discard"]]};
  return [table(["工作区","沙箱","代次","状态","操作"],items.map(d => [
    identifier(d.workspace_id),identifier(d.sandbox_id),String(d.generation),badge(d.phase),
    group("actions",...(controls[d.phase] || []).map(([name,action]) =>
      button(name,() => desktopAction(d,action),action === "discard" ? "danger" : "")),
      button("任务时间轴",() => timeline(d.sandbox_id)),detail("详情",d))
  ]),"暂无已登记的桌面。桌面需要启用 Firecracker 和已验证的桌面镜像。")];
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
      check(roots.length, "请先创建就绪的根文件系统快照。");
      const source = select("根文件系统快照",roots.map(s => [s.id,s.id]));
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
    }),button("退役",async () => {
      if (!confirm("退役模板 " + t.name + "？")) return;
      await operation(await remove(path));
      await complete("模板已退役");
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
  const images = new Map();
  for (const box of await collection("v1/sandboxes")) {
    if (box.image) images.set(box.profile + ":" + box.image,box);
  }
  const catalog = [["python","Python · pip · uv"],["nodejs","Node.js · npm · pnpm"],["rust","Rust · Cargo"],
    ["browser","Chromium · Playwright"],["office","LibreOffice · PDF"],["ai-coding","Git · Node.js · Python · 编译工具"],
    ["data-analysis","Jupyter · Pandas · NumPy"],["vscode","code-server"]];
  const prepared = catalog.map(([name,description]) => [name,description,
    element("code","goldenhoop catalog build "+name),button("使用模板",() =>
      createSandbox({profile:"local-gvisor", image:"goldenhoop-env/"+name+":1"}))]);
  prepared.push(["desktop","XFCE · Chromium · Firefox","安装向导 1",button("创建云电脑",newDesktop)]);
  return [element("h2","官方环境模板"),element("small","请先在执行主机准备对应镜像。Docker 模板使用本机 gVisor，桌面使用本机 Firecracker。"),
    table(["模板","环境","主机准备方式","操作"],prepared),
    group("row",element("h2","模板目录"),start),table(["模板","当前版本","状态","操作"],rows),
    element("h2","使用过的镜像"),table(["运行时","镜像","操作"],[...images.values()].map(box =>
      [box.profile,element("code",box.image),button("再次使用",() => createSandbox(box))]))];
}

function newPool() {
  const image = field("已批准的 Agent 镜像摘要");
  const idle = field("最大预热实例数", "2", "number",{min:1,max:8});
  const minimum = field("最低预热实例数", "1", "number",{min:1,max:8});
  const replay = key();
  const forecast = select("需求预测",[["1m","最近一分钟领取数"],["5m","近一分钟和五分钟均值取较大值"]]);
  openPanel("创建预热池",form([image,minimum,idle,forecast],"创建",async () => {
    check(+minimum.input.value <= +idle.input.value, "最低预热数不能超过上限。");
    const template = {profile:"kubernetes-gvisor",image:image.input.value.trim(),ttl_seconds:900,
      metadata:{"goldenhoop.pool.min_idle": minimum.input.value},
      resources:{cpu_millis:250,memory_bytes:402653184,pids:256},required_capabilities:["commands","files"]};
    if (forecast.input.value === "5m") template.metadata["goldenhoop.pool.forecast"] = "5m";
    const pool = await post("v1/sandbox-pools",{template,idle_replicas:idle.input.valueAsNumber,
      min_remaining_seconds:120},replay);
    await complete("已提交预热池 · " + pool.id);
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
  const [pools, nodes, boxes] = await Promise.all([collection("v1/sandbox-pools"), request("v1/nodes"),collection("v1/sandboxes")]);
  const enabled = profile("kubernetes-gvisor")?.capabilities.includes("warm_pool");
  const rows = pools.map(pool => {
    const path = "v1/sandbox-pools/" + uuid(pool.id);
    const actions = group("actions",detail("详情",pool));
    if (!pool.retired_at) {
      if (pool.ready) actions.append(button("领取沙箱",async () => {
        const claim = await post(path + "/claims");
        await complete("已领取 · " + claim.allocation.sandbox.id);
      }));
      actions.append(button("退役",async () => {
        if (confirm("停止补充该池并回收空闲实例？")) {
          await remove(path);
          await complete("已提交退役请求，请检查回收计数。");
        }
      },"danger"));
    }
    return [identifier(pool.id),String(pool.spec.idle_replicas),String(pool.ready),String(pool.starting),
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
  const active = boxes.filter(b => b.profile.startsWith("kubernetes-") && b.cleanup !== "complete");
  const card = (title,value) => group("card",element("small",title),element("strong",value));
  return [group("cards",card("运行中",active.filter(b => b.state==="running").length),
    card("等待与启动",active.filter(b => ["pending","starting"].includes(b.state)).length),
    card("预热就绪",pools.reduce((total,p) => total+p.ready,0)),
    card("预计余量 · 1 CPU / 1 GiB",samples.length ? slots : "—")),
    element("small","余量按两分钟内的资源样本估算，覆盖 "+samples.length+" 个可调度节点。"),
    element("h2","节点可分配资源"),inventory,element("h2","运行时与调度位置"),runtimeTable(),
    group("row",element("h2","预热池"),enabled ? button("新建预热池",newPool) : null),
    table(["资源池","上限","就绪","启动","回收","累计领取","操作"],rows)];
}

function evaluation() {
  const upload = field("打开评测目录中的 report.json","","file",{accept:".json,application/json"});
  const view = group("");
  const load = form([upload],"查看结果",async () => {
    const file = upload.input.files[0];
    check(file && file.size <= 32*1024*1024,"请选择 32 MiB 以内的报告。");
    const report = JSON.parse(await file.text());
    check(Array.isArray(report.trials) && report.trials.length > 0 && report.trials.length <= 256 &&
      report.total === report.trials.length && report.trials.every(t => typeof t.success === "boolean" &&
        (t.steps == null || Array.isArray(t.steps) && t.steps.length <= 512)), "评测报告格式无效。");
    const passed = report.trials.filter(t => t.success && t.cleanup_complete).length;
    view.replaceChildren(element("h2",report.task+" · "+passed+"/"+report.total+" 通过"),
      table(["Agent","模型","提示词版本","结果","耗时","操作数","回收","轨迹"],report.trials.map(t => [
        t.agent,t.model || "—",String(t.variant+1),badge(t.success && t.cleanup_complete ? "succeeded":"failed"),
        t.elapsed_ms == null ? "—" : t.elapsed_ms+" ms",String(t.operations ?? "—"),
        badge(t.cleanup_complete ? "complete":"unknown"),button("查看",() =>
          openPanel(t.directory,element("p",t.error || t.setup_error || t.cleanup_error || t.sha256 || ""),
            table(["步骤","工具","相对时间","结果"],(t.steps || []).map(s => [
              String(s.step),s.tool,s.elapsed_ms+" ms",badge(s.ok ? "succeeded":"failed")]))))
      ])));
  });
  return [group("box",element("h2","运行评测"),
    element("code","goldenhoop eval task.yaml --agent ./adapter --repeat 3 --output results"),
    element("small","报告仅在当前浏览器中读取。"),load),view];
}

function keys() {
  const grant = select("权限", [["read","只读"],["read,execute","读取和执行"],["read,write,execute","读写和执行"]]);
  const target = field("限定沙箱 ID（留空表示所有沙箱）","","text",{required:false});
  const hours = field("有效期（小时）","24","number",{min:1,max:720});
  const id = field("密钥 ID");
  const create = form([grant,target,hours],"签发密钥", async () => {
    const resources = target.input.value.trim() ? {sandboxes:[uuid(target.input.value.trim())]} : "all";
    const expires_at = new Date(Date.now() + hours.input.valueAsNumber * 3600000).toISOString();
    const issued = await request("v1/api-keys",{method:"POST",body:{
      permissions:grant.input.value.split(","),resources,expires_at}});
    openPanel("新密钥仅显示一次",element("code",uuid(issued.key.id)),element("pre",issued.token));
  });
  const inspect = form([id],"检查密钥",async () => {
    const path = "v1/api-keys/" + uuid(id.input.value.trim());
    const data = await request(path);
    openPanel("密钥权限",element("pre",JSON.stringify(data,null,2)),button("撤销密钥",async () => {
      if (confirm("撤销 " + data.id + "？")) {
        const record = await remove(path);
        check(record.revoked_at, "服务尚未确认撤销。");
        await complete("已撤销密钥 · " + data.id);
      }
    },"danger"));
  });
  return [group("box",element("h2","签发访问密钥"),create), group("box",element("h2","查询与撤销"),inspect)];
}

async function audit() {
  const list = group("");
  let after = 0, through;
  const history = [];
  const more = button("加载下一页", load);
  async function load() {
    const query = new URLSearchParams({after,limit:100});
    if (through != null) query.set("through",through);
    const page = await request("v1/audit?" + query);
    through ??= page.through_sequence;
    check(through === page.through_sequence, "审计记录范围已改变。");
    after = page.next_after;
    more.hidden = after == null;
    history.push(...page.items);
    list.replaceChildren(table(["序号","时间","主体","操作","阶段","HTTP","记录"],history.map(e =>
      [String(e.sequence),date(e.timestamp),e.actor,e.action,e.phase,String(e.http_status ?? "—"),detail("查看",e)])));
  }
  await load();
  return [list,group("actions",more)];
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

const views = {
  overview, sandboxes:async () => {
    const boxes = await collection("v1/sandboxes");
    const search = field("搜索沙箱 ID、镜像或运行时","","search",{required:false});
    const area = group("");
    const draw = () => {
      const q = search.input.value.trim().toLowerCase();
      area.replaceChildren(sandboxTable(boxes.filter(b => [b.id,b.image,b.profile].some(v => v.toLowerCase().includes(q)))));
    };
    search.input.oninput = draw;
    draw();
    return [search.label,area];
  },
  workspaces:desktops, snapshots, templates, cluster, evaluation, keys, audit, settings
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
    if (name === "workspaces") {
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
    byId("identity").textContent = location.host + "  /  " + (health.worker_ready ? "Worker 已就绪" : "Worker 未就绪");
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
  lifetime.abort();
  lifetime = new AbortController();
  activeView++;
  clearTimeout(timer);
  token = "";
  profiles = [];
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
