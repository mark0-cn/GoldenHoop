// Skill files are generic. Only the page knows the user's public endpoint.
import {element,group} from "./ui.js";

function capability(title,description,sample,enabled) {
  return group("skill-item",group("section-title",element("h3",title),
    element("span",enabled?"支持":"暂不可用","badge "+(enabled?"good":""))),
    element("p",description),element("small","试着说"),element("span",sample,"example"));
}

export function skillLink() {
  const link=element("a","让 Agent 使用 GoldenHoop →","skill-link");
  link.href="#skill";
  return link;
}

export async function skillView({health,profiles,request,copyButton,environmentNames}) {
  // Never copy search parameters, fragments, URL credentials or session state.
  const entry=new URL("skills/goldenhoop/SKILL.md",location.origin+location.pathname);
  const prompt="请帮我安装并启用 GoldenHoop Skill，地址是 "+entry.href+" 。安装后请连接这个地址对应的 GoldenHoop 服务，检查当前可用的能力并告诉我结果。";
  const copy=copyButton("复制安装提示",prompt);
  copy.className="primary";
  const link=element("a","查看 SKILL.md","skill-link");
  link.href=entry.href;
  link.target="_blank";
  link.rel="noopener noreferrer";
  const promptText=element("p",prompt,"skill-prompt");
  const intro=group("box skill-intro",group("section-title",element("h2","让 Agent 使用 GoldenHoop"),copy),
    element("p","把下面这句话发给支持 Skill 的 Agent，它就知道如何使用当前服务。"),
    promptText,group("actions",copyButton("复制 Skill 地址",entry.href),link),
    element("small","提示不含登录令牌。Agent 需要能访问此地址，并通过自己的凭据获得授权。"));
  const enabled=profiles.filter(p=>health.worker_ready && p.availability==="available");
  const has=(p,c)=>p?.capabilities?.includes(c);
  const shell=enabled.filter(p=>has(p,"commands") && p.id!=="local-firecracker");
  const files=enabled.some(p=>has(p,"files"));
  const member=health.instances?.find(i=>shell.some(p=>i.profiles?.includes(p.id)));
  const names=Object.keys(environmentNames).filter(id=>id!=="base" && member?.catalog?.[id]);
  const desktop=enabled.find(p=>p.id==="local-firecracker" && has(p,"memory_snapshot"));
  const defaults=desktop?await request("desktop/defaults.json").catch(error=>{
    if (error.status===401 || error.name==="AbortError") throw error;
    return null;
  }):null;
  const graphical=Boolean(desktop && /^sha256:[a-f0-9]{64}$/.test(defaults?.image));
  const caps=[
    capability("执行命令与代码",names.length?"可选环境包括 "+names.map(id=>environmentNames[id]).join("、"):"在可用的命令沙箱中运行脚本。",
      names.includes("python")?"用 Python 运行这段代码，解释输出。":"帮我在临时沙箱里测试这个脚本。",shell.length>0),
    capability("读写文件","在授权沙箱和当前工作区之间传输文件。","取回这次任务生成的报告。",files),
    capability("办公与数据分析",["office","data-analysis"].filter(k=>names.includes(k)).map(k=>environmentNames[k]).join("、") || "需要办公或数据分析环境。",
      names.includes("data-analysis")?"按月汇总表格数据，检查合计。":"将文档转换为 PDF。",names.some(k=>["office","data-analysis"].includes(k))),
    capability("浏览器自动化","使用浏览器环境中的 Chromium 和 Playwright，遵循沙箱网络限制。","检查这个本地网页的表单。",names.includes("browser")),
    capability("使用云电脑","连接图形桌面，按任务要求操作窗口。","在新云电脑里打开文本编辑器。",graphical),
    capability("休眠与恢复","保存窗口和文件，恢复后继续工作。","恢复我上次休眠的云电脑。",graphical),
    capability("交互终端","在同一个会话中连续执行命令。","打开终端，进入项目目录后运行测试。",enabled.some(p=>has(p,"shell_sessions"))),
    capability("领取预热实例","查看预热池，按需领取已就绪的环境。","检查有没有可以直接领取的沙箱。",enabled.some(p=>has(p,"warm_pool")))
  ];
  const count=caps.filter(c=>c.querySelector(".good")).length;
  const summary=group("section-title",element("h2","安装后，Agent 能做什么？"),
    element("small","当前支持 "+count+" 项 · "+new Date().toLocaleTimeString("zh-CN",{hour12:false})+" 更新"));
  const area=group("catalog-section",summary,element("small","根据当前服务、镜像和运行环境自动更新。实际操作还取决于 Agent 的权限与剩余配额。"),
    group("skill-items",...caps));
  area.dataset.live="true";
  return [intro,area];
}
