// The endpoint and grant belong to the current connection. No credentials,
// workspace identifiers or private URL parameters go into the public skill.
import {element,group} from "./ui.js";

export function skillLink() {
  const link=element("a","让 Agent 使用 GoldenHoop →","skill-link");
  link.href="#skill";
  return link;
}

const reasons={permission_denied:"权限不足",unsupported:"未启用",quota_full:"名额已满",
  runtime_unavailable:"运行环境不可用",service_unavailable:"服务暂不可用",unverified:"待核实"};

export async function skillView({health,profiles,request,copyButton,environmentNames}) {
  const entry=new URL("skills/goldenhoop/SKILL.md",location.origin+location.pathname);
  const prompt="请帮我安装并启用 GoldenHoop Skill（"+entry.href+"），按清单核对完整技能包，连接对应的已有服务。先做只读自检，告诉我可用的任务和限制。";
  const copy=copyButton("复制安装提示",prompt);
  copy.className="primary";
  function link(title,file) {
    const a=element("a",title,"skill-link");
    a.href=new URL(file,entry).href;
    a.target="_blank";a.rel="noopener noreferrer";
    return a;
  }
  const intro=group("box skill-intro",group("section-title",element("h2","让 Agent 使用 GoldenHoop"),copy),
    element("p","把下面这句话发给支持 Skill 的 Agent。安装只需要读取公开文件，不会创建沙箱。"),
    element("p",prompt,"skill-prompt"),group("actions",copyButton("复制 Skill 地址",entry.href),
      link("下载完整技能包","bundle.tar"),link("查看 SKILL.md","SKILL.md"),link("校验清单","manifest.json")),
    element("small","授权时请通过 Agent 的私密配置提供 API 密钥。复制内容不含令牌。"));
  const report=await request("v1/capabilities").catch(error=>{
    if (error.status===401 || error.name==="AbortError") throw error;
    return null;
  });
  const connect=element("details","","workspace-history");
  const keys=element("a","管理 API 密钥","skill-link");
  keys.href="#keys";
  connect.append(element("summary","接入方式与自检"),group("box skill-intro",
    element("p","按任务选择 MCP、命令行或 SDK。浏览器无法读取另一台设备的 Agent 配置。首次接入请让 Agent 运行只读自检。"),
    group("actions",link("Python","references/python-sdk.md"),link("Rust","references/rust-sdk.md"),
      link("TypeScript","references/typescript-sdk.md"),link("MCP 与 CLI","references/mcp.md"),link("HTTP","references/http.md")),
    group("row",element("code","goldenhoop mcp --check"),copyButton("复制自检命令","goldenhoop mcp --check")),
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
      !health.worker_ready || !fresh.size?"service_unavailable":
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
  add("使用云电脑","创建桌面，启动应用，查看屏幕并操作窗口。","在新桌面上打开文本编辑器。",["desktop_create","desktop_control"]);
  add("休眠与恢复","保存窗口和文件，恢复后继续工作。","恢复我上次休眠的云电脑。",["desktop_hibernate","desktop_resume"]);
  add("交互终端","连续执行命令，保留工作目录和环境变量。","打开终端，进入项目目录后运行测试。",["session"]);
  add("领取预热实例","查看预热池并领取已就绪的环境。","看看有没有已经启动的实例。",["pool_list","pool_claim"]);
  add("并行任务","批量启动沙箱，逐项检查结果和清理。","分别测试两个版本，比较运行结果。",["batch","sandbox_exec"]);
  add("保存制品","保留运行结果，之后可以独立取回。","把本次构建报告保存为制品。",["artifacts"]);
  add("任务中心","在已有沙箱中定时执行，检查结果或取消后续任务。","每隔五分钟检查一次构建结果，共检查三次。",["job_submit","job_list"]);
  add("远程开发","在开发工作区编辑、编译和测试，保存项目与依赖缓存。","用 GoldenHoop 开发这个项目，只在远程运行和安装依赖。先确认同步范围和网络权限，完成后保存版本。",["dev_workspace"]);
  add("交互预览","在独立页面操作应用，支持表单和 WebSocket。","帮我打开沙箱 8000 端口的交互预览。",["interactive_preview"]);
  add("内存副本","管理员确认后，从同一休眠状态创建独立副本。","确认工作负载可安全重复执行后，为我的休眠桌面创建两个副本。",["memory_fork"]);
  add("只读预览","创建最长十分钟的只读首页链接。","打开当前沙箱中 8000 端口的首页预览。",["preview_link"]);
  add("代码上下文","在同一内核执行多段代码。","把上一步的变量用于下一段计算。",["code_context"]);
  add("磁盘快照","保存可复用的系统磁盘。","把我的沙箱保存为快照。",["snapshot"]);
  add("模板复用","从已发布的版本分配环境。","基于我指定的模板创建一个副本。",["template_use"]);
  add("持久项目","用同一块数据盘重新启动项目，继续使用上次保存的文件。","打开我的报表项目，检查上一次的输出。",["project_list","project_open"]);
  add("持久卷","管理可在沙箱之间复用的存储。","列出可挂载的卷。",["volume"]);
  const summary=group("section-title",element("h2","安装后，Agent 能做什么？"),
    element("small","当前支持 "+cards.length+" 项 · "+new Date().toLocaleTimeString("zh-CN",{hour12:false})+" 更新"));
  const capacity=report.runtimes.filter(r=>r.ready && Number.isInteger(r.available_slots)).map(r=>
    (r.profile==="local-firecracker"?"云电脑":"命令沙箱")+"配额剩余 "+r.available_slots);
  const area=group("catalog-section",summary,element("small","依据本次登录的权限和运行状态。Agent 使用自己的密钥时，以它的自检结果为准。"),
    capacity.length?element("small",capacity.join(" · ")+" · 实际创建还需满足节点资源限制。"):null,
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
