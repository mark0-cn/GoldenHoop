// The endpoint and grant belong to the current connection. No credentials,
// workspace identifiers or private URL parameters go into the public skill.
import {element,group,select} from "./ui.js";

const periods=[[24,"每天"],[6,"每 6 小时"],[12,"每 12 小时"],[72,"每 3 天"],[168,"每周"]];
let hours=24;
export function periodChoice(){
  const choice=select("更新检查频率",periods);
  choice.input.value=String(hours);
  choice.input.addEventListener("change",()=>{hours=Number(choice.input.value)});
  return choice;
}
export function checkAdvice(){
  return "每 "+hours+" 小时检查更新，错过时下次补查。发现差异先提醒我，保留本地修改。";
}
async function published(entry){
  try{
    const r=await fetch(new URL("manifest.json",entry),{credentials:"omit",redirect:"error",cache:"no-store",referrerPolicy:"no-referrer",signal:AbortSignal.timeout(6000)});
    if(!r.ok)return null;
    const data=await r.json();
    if(data?.name!=="goldenhoop"||data.schema_version!==1||typeof data.version!=="string"||
       !/^[a-f0-9]{64}$/.test(data.sha256)||!Array.isArray(data.files))return null;
    return data;
  }catch{return null}
}

export function skillLink() {
  const link=element("a","让 Agent 使用 GoldenHoop →","skill-link");
  link.href="#skill";
  return link;
}

const reasons={permission_denied:"权限不足",unsupported:"未启用",quota_full:"名额已满",
  runtime_unavailable:"运行环境不可用",service_unavailable:"服务暂不可用",unverified:"待核实"};

export async function skillView({health,profiles,request,copyButton,environmentNames,installer}) {
  const entry=new URL("skills/goldenhoop/SKILL.md",location.origin+location.pathname);
  const prompt=()=>"请帮我安装并启用 GoldenHoop Skill（"+entry.href+"）。校验完整技能包，只读检查可用权限。"+checkAdvice();
  const choice=periodChoice();
  const message=element("p","","skill-prompt");
  const copy=group("actions");
  const updates=group("actions");
  const render=()=>{
    message.textContent=prompt();
    const send=copyButton("复制安装提示",message.textContent);send.className="primary";copy.replaceChildren(send);
    const text="请检查已安装的 GoldenHoop Skill（"+entry.href+"）是否有更新。先核对同源清单与文件摘要，若旧版没有检查脚本，请提示我更新完整技能包。"+checkAdvice();
    updates.replaceChildren(copyButton("复制检查提示",text),copyButton("复制常驻检查命令","python -B scripts/updates.py --watch --interval-hours "+hours));
  };
  choice.input.onchange=render;
  render();
  function link(title,file) {
    const a=element("a",title,"skill-link");
    a.href=new URL(file,entry).href;
    a.target="_blank";a.rel="noopener noreferrer";
    return a;
  }
  const intro=group("box skill-intro skill-install",group("section-title",element("h2","让 Agent 使用 GoldenHoop"),copy),
    element("small","仅安装 Skill 时需要自行配置访问凭据。安装不会创建沙箱。"),
    message,group("actions",copyButton("复制 Skill 地址",entry.href),
      link("下载完整技能包","bundle.tar"),link("查看 SKILL.md","SKILL.md"),link("校验清单","manifest.json")));
  const current=health.shared_control?await published(entry):null;
  const edition=current?"服务端 v"+current.version+" · "+current.sha256.slice(0,12):"服务端版本以校验清单为准";
  const schedule=group("wb-stack skill-update",group("section-title",element("strong","定期检查更新"),element("small",edition)),
    group("row",choice.label,updates),
    element("small","选择频率后，把提示发给 Agent。已有安装选「复制检查提示」。需要按时检查，请在技能目录运行常驻命令。检查无需密钥，也不会自动覆盖。"));
  if(health.agent_pairing===1&&installer){
    const more=element("details","","agent-advanced");
    more.append(element("summary","手动安装 Skill 与下载文件"),...intro.childNodes,schedule);
    intro.append(element("h2","安装 GoldenHoop 并连接 Agent"),
      element("p","选择客户端，复制提示给 Agent。已有项目可直接到「沙箱 → 连接 Agent」完成安装和配对。"),
      await installer(),more);
  }else intro.append(schedule);
  const report=await request("v1/capabilities").catch(error=>{
    if (error.status===401 || error.name==="AbortError") throw error;
    return null;
  });
  const connect=element("details","","workspace-history");
  const keys=element("a","管理 API 密钥","skill-link");
  keys.href="#keys";keys.hidden=report?.administrator!==true;
  connect.append(element("summary","连接 Codex、Claude Code、SDK 与自检"),group("box skill-intro",
    element("p","按任务选择 MCP、命令行或 SDK。浏览器无法读取另一台设备的 Agent 配置。首次接入请让 Agent 运行只读自检。"),
    group("actions",link("Python","references/python-sdk.md"),link("Rust","references/rust-sdk.md"),
      link("TypeScript","references/typescript-sdk.md"),link("MCP 与 CLI","references/mcp.md"),link("HTTP","references/http.md")),
    group("row",element("code",health.agent_pairing===1?"goldenhoop agent doctor":"goldenhoop mcp --check"),
      copyButton("复制自检命令",health.agent_pairing===1?"goldenhoop agent doctor":"goldenhoop mcp --check")),
    element("small","还没有 CLI 时，可在技能目录中运行 python scripts/doctor.py。二进制文件工具需要在客户端设置专用交换目录 GOLDENHOOP_TRANSFER_DIR。"),keys));
  if (!report || report.schema_version!==1 || report.installation_id!==health.installation_id) {
    const info=group("box skill-intro",element("h2","能力清单暂不可用"),
      element("p","暂时无法核对服务版本和权限，请检查连接或升级服务。页面会自动重试。"));
    info.dataset.live="true";
    return [intro,connect,info];
  }
  const actions=new Map(report.actions.map(a=>[a.id,a]));
  const runtime=new Map(report.runtimes.map(r=>[r.profile,r]));
  const fresh=new Set(profiles.filter(p=>p.availability==="available").map(p=>p.id));
  const names=report.environments.filter(e=>runtime.get(e.profile)?.ready && fresh.has(e.profile)).map(e=>e.name);
  const friendly=names.map(k=>Object.hasOwn(environmentNames,k)?environmentNames[k]:k);
  const have=(...ids)=>ids.some(k=>names.includes(k));
  const cards=[],missing=[];
  function add(title,description,sample,required,available=true) {
    const checks=required.map(k=>actions.get(k));
    const failed=checks.find(a=>!a?.ready);
    const reason=checks.some(a=>a?.authorized===false)?"permission_denied":
      !fresh.size?"service_unavailable":
      checks.includes(undefined)?"unverified":failed?.reason || (!available?"unsupported":"");
    const card=group("skill-item",group("section-title",element("h3",title),
        element("span",reason?(reasons[reason]||"暂不可用"):"支持","badge "+(reason?"":"good"))),
      element("p",description));
    if(!reason) card.append(element("small","试着说"),element("span",sample,"example"));
    (reason?missing:cards).push(card);
  }
  add("运行代码",friendly.length?"已登记环境包括 "+friendly.join("、"):"需要有权使用的命令环境。",
    have("python")?"用 Python 运行这段代码并解释输出。":"在沙箱里运行这个脚本。",["environment_create","sandbox_exec"],names.length>0);
  add("读写文件","传输文本、工作簿和图片，可校验二进制文件。","上传文件并下载处理后的报告。",["file_read","file_write"]);
  add("办公与数据分析","处理表格、生成图表或转换文档。",have("data-analysis")?"按月汇总销售数据并核对金额。":"把文档转成 PDF。",
    ["environment_create","sandbox_exec","file_write","file_read"],have("office","data-analysis"));
  add("浏览器自动化","使用浏览器环境中的 Chromium 和 Playwright。访问范围取决于网络策略。","检查本地网页的表单。",
    ["environment_create","sandbox_exec"],have("browser"));
  add("操作图形桌面","启动应用，查看屏幕并操作窗口。","在桌面上打开文本编辑器。",["desktop_create","desktop_control"]);
  add("休眠与恢复","适用于可休眠的桌面沙箱。保存程序和窗口，恢复后继续工作。","唤醒我上次休眠的沙箱。",["desktop_hibernate","desktop_resume"]);
  add("交互终端","连续执行命令，保留工作目录和环境变量。","打开终端，进入项目目录后运行测试。",["session"]);
  add("领取预热实例","查看预热池并领取已就绪的环境。","看看有没有已经启动的实例。",["pool_list","pool_claim"]);
  add("并行任务","批量启动沙箱，逐项检查结果和清理。","分别测试两个版本，比较运行结果。",["batch","sandbox_exec"]);
  add("保存制品","保留运行结果，之后可以独立取回。","把本次构建报告保存为制品。",["artifacts"]);
  if(health.workflow){
    add("项目存储","按授权列出项目、文件和构建版本。","查看我的项目空间，找出最近的构建版本。",["storage_list"]);
    add("文件分发","在沙箱间传送已核对的版本，按目标逐个核实。","把我选定的构建包发送到指定的 Windows 桌面，交付后告诉我实际文件名。",["project_files","storage_distribute"]);
    add("多环境测试","提交已审核计划，分别检查结果、日志和回收状态。","运行我的兼容性计划，对比上次结果，只重试已确认的失败项。",["test_workflows"]);
  }
  add("任务中心","在已有沙箱中定时执行，检查结果或取消后续任务。","每隔五分钟检查一次构建结果，共检查三次。",["job_submit","job_list"]);
  add("远程开发","在沙箱中编辑、编译和测试，保存项目与依赖缓存。","用 GoldenHoop 开发这个项目，只在远程运行和安装依赖。先确认同步范围和网络权限，完成后保存版本。",["dev_workspace"]);
  add("交互预览","在独立页面操作应用，支持表单和 WebSocket。","帮我打开沙箱 8000 端口的交互预览。",["interactive_preview"]);
  add("内存副本","管理员确认后，从同一休眠状态创建独立副本。","确认工作负载可安全重复执行后，为我的休眠桌面创建两个副本。",["memory_fork"]);
  if(actions.has("sandbox_launch")){
    add("统一沙箱","选择环境、保存方式和联网范围，以固定 ID 继续上次工作。","打开我的 Python 项目，确认上次保存的版本。",["sandbox_launch"]);
    if(health.shared_control&&fresh.has("kubernetes-qemu-console")){
      const catalog=await request("v1/sandboxes/catalog").catch(err=>{
        if(err.status===401||err.name==="AbortError")throw err;
        return null;
      });
      const disks=catalog?.can_create?catalog.environments?.filter(e=>e.qemu&&e.os==="windows"&&e.ready&&!e.managed)||[]:[];
      if(disks.some(e=>e.project_disk))add("Windows 项目盘","保留独立数据盘，重开时重置系统盘。Agent 需单独获得目标版本的权限。",
        "先检查可用的 Windows 版本和项目盘权限，告诉我能保留哪些文件。",["sandbox_launch"]);
      if(disks.some(e=>e.hibernate))add("Windows 休眠","保存系统盘、内存和设备状态。唤醒后用固定 ID 确认新的运行实例。",
        "检查这台 Windows 桌面能否休眠，先不要停止它。",["sandbox_launch"]);
    }
    add("为开发环境开启桌面","在支持的开发环境中开启图形界面，与终端共用文件。","在当前沙箱开启桌面，保留正在运行的程序。",["development_desktop"]);
    add("环境变量","调整普通变量，对新命令生效。","将沙箱的 RUST_LOG 改为 warn，再用新命令验证。",["workspace_variables"]);
    add("工作目录扩容","对支持在线扩容的环境，先确认容量和可选范围。","检查这个项目可用的工作目录容量。",["workspace_resize"]);
    add("个人与团队模板","按版本使用已审阅的配置，启动前核对命令。","列出已授权的模板，先不要启动。",["workspace_presets"]);
    add("服务凭据","仅使用已授权的服务代理，密钥留在后台。","检查我能使用的服务名称和请求范围。",["service_connections"]);
  }
  add("只读预览","创建最长十分钟的只读首页链接。","打开当前沙箱中 8000 端口的首页预览。",["preview_link"]);
  add("代码上下文","在同一内核执行多段代码。","把上一步的变量用于下一段计算。",["code_context"]);
  add("磁盘快照","保存可复用的系统磁盘。","把我的沙箱保存为快照。",["snapshot"]);
  add("模板复用","从已发布的版本分配环境。","基于我指定的模板创建一个副本。",["template_use"]);
  add("持久项目","用同一块数据盘重新启动项目，继续使用上次保存的文件。","打开我的报表项目，检查上一次的输出。",["project_list","project_open"]);
  add("持久卷","管理可在沙箱之间复用的存储。","列出可挂载的卷。",["volume"]);
  const summary=group("section-title",element("h2","安装后，Agent 能做什么？"),
    element("small","当前支持 "+cards.length+" 项 · "+new Date().toLocaleTimeString("zh-CN",{hour12:false})+" 更新"));
  const ready=report.runtimes.filter(r=>r.ready&&fresh.has(r.profile)&&Number.isSafeInteger(r.available_slots)&&r.available_slots>=0);
  let capacity="";
  if(ready.length&&report.global_access!==false){
    if(health.shared_control){
      // Each profile estimates a different request size against the same quota.
      const values=ready.map(r=>r.available_slots);
      const lo=Math.min(...values),hi=Math.max(...values);
      capacity="共享配额按默认规格估算还可申请 "+(lo===hi?lo:lo+"–"+hi)+" 个沙箱。实际数量取决于所选配置和节点容量。";
    }else{
      capacity=ready.map(r=>(r.profile==="local-firecracker"?"可休眠桌面":"命令沙箱")+"配额剩余 "+r.available_slots).join(" · ")+" · 实际创建还需满足节点资源限制。";
    }
  }
  const area=group("catalog-section",summary,element("small","依据本次登录的权限和运行状态。Agent 使用自己的密钥时，以它的自检结果为准。"),
    capacity?element("small",capacity):null,
    group("skill-items",...cards));
  if(missing.length) {
    const other=element("details","","workspace-history");
    other.open=!cards.length;
    other.append(element("summary","暂不可用 · "+missing.length),group("skill-items",...missing));
    area.append(other);
  }
  area.dataset.live="true";
  return [intro,connect,area];
}
