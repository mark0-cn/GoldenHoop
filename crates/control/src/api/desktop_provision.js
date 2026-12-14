const idPattern = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/;
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
function check(ok, message) { if (!ok) throw new Error(message); }
function uuid(v) {
  check(typeof v === "string" && idPattern.test(v) && v !== "00000000-0000-0000-0000-000000000000", "工作区或操作 ID 无效。");
  return v;
}
function binding(b, id) {
  check(b?.workspace_id === id && uuid(b.sandbox_id) && Number.isSafeInteger(b.generation) && b.generation >= 1
        && ((b.generation === 1) === (id === b.sandbox_id)), "服务返回的工作区身份不匹配。");
  return b;
}
async function until(observe, timeoutMs = 120000) {
  const end = performance.now() + timeoutMs;
  do {
    const result = await observe();
    if (result) return result;
    await delay(750);
  } while (performance.now() < end);
  throw new Error("等待超时。已提交的操作可能仍在执行，请用同一工作区 ID 查看状态。");
}
const statePath = id => "v1/workspaces/" + id + "/desktop-state";
function state(request, id) { return request(statePath(id)).then(value => binding(value, id)); }
// This immutable guest shipped a probe editor as part of its start sequence.
// Only during first enrollment, minimize its pristine window before offering a
// viewer. Never close a window, type into it, or touch a resumed desktop.
const legacyImage="sha256:8b08ed14c67b290f2dc83d4c1a24affa61feb9815cf3bb6269874cbb468cb6b3";
const minimizeProbe=`import os, pathlib, subprocess, time
session=pathlib.Path("/tmp/goldenhoop-desktop")
os.environ.update(DISPLAY=":1",XAUTHORITY=str(session/"Xauthority"))
for _ in range(250):
    if (session/"applications.sock").is_socket(): break
    time.sleep(.1)
else: raise RuntimeError("desktop service not ready")
def x(*args):
    return subprocess.run(["xdotool",*args],text=True,capture_output=True,timeout=4)
windows=x("search","--onlyvisible","--class","^Mousepad$").stdout.splitlines()
if len(windows)==1:
    wid=windows[0]
    name=x("getwindowname",wid).stdout.strip()
    if name=="Untitled 1 - Mousepad":
        x("windowminimize","--sync",wid).check_returncode()
`;
async function prepareFirstView(request,id) {
  const job=await request("v1/sandboxes/"+id+"/commands",{method:"POST",key:"desktop-first-view-"+id,
    body:{argv:["/usr/bin/python3","-c",minimizeProbe],timeout_seconds:38,max_output_bytes:1024}});
  const eid=uuid(job.id);
  check(job.sandbox_id===id,"启动任务与云电脑不匹配。");
  await until(async ()=>{
    const e=await request("v1/executions/"+eid);
    check(e.id===eid && e.sandbox_id===id,"启动任务身份已变化。");
    if (["pending","queued","running"].includes(e.state)) return false;
    check(e.state==="succeeded" && e.exit_code===0,"桌面初始化未完成，请重试。");
    return true;
  },45000);
}

async function provision(request, { keyName, remember, progress, size = "1024x768", metadata = {}, poolId, retryFailed = true }) {
  check(["1024x768","1280x720","1600x900"].includes(size), "不支持所选分辨率。");
  const args = ["/usr/local/bin/goldenhoop-desktop", "serve"];
  if (size !== "1024x768") {
    args.push("--size", size);
    metadata["desktop.size"] = size;
  }
  // A lost create response must not allocate a second VM on the next click.
  const prior = sessionStorage.getItem(keyName);
  const key = prior || crypto.randomUUID();
  sessionStorage.setItem(keyName, key);
  function forget() {
    if (sessionStorage.getItem(keyName) === key) sessionStorage.removeItem(keyName);
  }
  const {image, ttl_seconds = 1200, service_seconds = 1140, max_idle_seconds = 1080} = await request("desktop/defaults.json");
  if (metadata["desktop.idle_seconds"] !== undefined) {
    const idle = Number(metadata["desktop.idle_seconds"]);
    check(Number.isInteger(idle) && idle >= 30 && idle <= max_idle_seconds, "空闲时间需要为桌面启动和快照保留时间。");
  }
  check(/^sha256:[0-9a-f]{64}$/.test(image), "实例没有配置已验证的桌面镜像。");
  let created, timeout = service_seconds;
  if (poolId !== undefined) {
    check(!Object.keys(metadata).length, "预热桌面使用默认分辨率和休眠设置。");
    const path = "v1/sandbox-pools/" + uuid(poolId);
    const pool = await request(path);
    const template = pool.spec.template;
    const matches = sandbox => sandbox.profile === "local-firecracker" && sandbox.image === image &&
      sandbox.resources?.cpu_millis === 1000 && sandbox.resources.memory_bytes === 536870912 &&
      sandbox.resources.pids === 256;
    check(pool.id === poolId && matches(template) &&
      template.required_capabilities?.includes("memory_snapshot"), "预热池与本机桌面镜像不匹配。");
    const claim = await request(path + "/claims", {method:"POST",key});
    created = claim.allocation;
    const taken = Date.parse(claim.claimed_at);
    const remaining = Math.floor(Date.parse(created.sandbox.expires_at) / 1000) - Math.floor(taken / 1000);
    check(claim.pool_id === poolId && matches(created.sandbox) && created.operation.state === "succeeded" &&
      Date.parse(created.sandbox.created_at) <= taken && remaining >= 120, "预热桌面身份或剩余时间不符合要求。");
    // Retries must send exactly the original start command.
    timeout = Math.min(timeout, remaining - 60);
  } else {
    created = await request("v1/sandboxes", {method:"POST",key,body:{profile:"local-firecracker",image,
      ttl_seconds,metadata,resources:{cpu_millis:1000,memory_bytes:536870912,pids:256},
      required_capabilities:["commands","files","memory_snapshot","network_isolation"]}});
  }
  const id = uuid(created.sandbox.id), op = uuid(created.operation.id);
  check(created.operation.resource_id === id && created.sandbox.profile === "local-firecracker" && created.sandbox.image === image,
        "新建沙箱的身份或镜像不匹配。"); remember(id);
  progress("正在启动云电脑 " + id.slice(0,8));
  const result = await until(async () => {
    const o = await request("v1/operations/" + op);
    check(o.id === op && o.resource_id === id, "创建操作身份不匹配。");
    return ["running","pending"].includes(o.state) ? null : o;
  },180000);
  if (result.state !== "succeeded") {
    // A lost response still owns its key. Release only after the backend
    // confirms that both this operation and its exact sandbox have finished.
    const failed = await request("v1/sandboxes/" + id);
    const released = ["failed","cancelled"].includes(result.state) && failed.id === id &&
      ["failed","terminated"].includes(failed.state) && failed.cleanup === "complete";
    if (released) {
      forget();
      if (prior && retryFailed && !poolId) {
        return provision(request,{keyName,remember,progress,size,metadata,retryFailed:false});
      }
    }
    const reason = failed.reason || result.error?.message || "请检查执行服务的状态。";
    progress(released ? "本次启动未成功，申请的资源已回收。" : "工作区 " + id + " 正在等待回收。");
    if (reason.includes("capacity is reserved") || result.error?.code === "quota_exceeded") {
      throw new Error("桌面资源已占用。请检查运行中的 Firecracker 沙箱和预热池。休眠已有桌面或等待资源释放后重试。");
    }
    throw new Error("启动云电脑失败。" + reason);
  }
  // If enrollment succeeded just before the previous response was lost, use its
  // current generation (including a hibernated one) without starting the guest again.
  try {
    const s = await state(request, id);
    forget();
    return s;
  } catch (error) { if (error.status !== 404 || error.code !== "not_found") throw error; }
  progress("正在准备图形桌面 "+id.slice(0,8));
  const execution = await request("v1/sandboxes/" + id + "/commands", {method:"POST", key:"desktop-start-" + id,
    body:{argv:args,timeout_seconds:timeout,max_output_bytes:16384}});
  const eid = uuid(execution.id); check(execution.sandbox_id === id,"桌面服务与沙箱不匹配。");
  if (image===legacyImage) await prepareFirstView(request,id);
  await until(async () => {
    const e = await request("v1/executions/" + eid);
    check(e.id === eid && e.sandbox_id === id, "桌面进程身份不匹配。");
    check(["pending","queued","running"].includes(e.state), "桌面服务已停止，请检查沙箱执行记录。");
    if (e.state !== "running") return false;
    try {
      const b = binding(await request("v1/sandboxes/" + id + "/desktop", {method:"POST"}), id);
      check(b.generation === 1 && b.transport === "novnc", "初次桌面绑定无效。"); return b;
    } catch (error) { if (error.status !== 503 || error.code !== "backend_unavailable" || !error.retryable) throw error; }
  });
  const current = await state(request,id);
  forget();
  return current;
}

// Full memory and disk verification can outlast an ordinary create.
const desktopTransitionMs = 420000;
export { binding, check, desktopTransitionMs, provision, state, until, uuid };
