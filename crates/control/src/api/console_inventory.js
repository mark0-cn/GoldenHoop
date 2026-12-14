// Common labels for the cluster and snapshot views. Keep API identifiers in
// detail panels so that copy and support workflows retain the original values.
import { badge, bytes, date, element, group, identifier, labels, short, table } from "./ui.js";

const number = v=>v.toLocaleString("zh-CN",{maximumFractionDigits:2});
function cpu(value) {
  const match=/^(\d+(?:\.\d+)?)(m?)$/.exec(value);
  return match ? number(Number(match[1])/(match[2]?1000:1))+" 核" : (value??"未上报");
}
function memory(value) {
  const match=/^(\d+(?:\.\d+)?)(Ki|Mi|Gi|Ti)?$/.exec(value);
  if (!match) return value??"未上报";
  const n=Number(match[1])*({Ki:1024,Mi:1024**2,Gi:1024**3,Ti:1024**4}[match[2]]||1);
  return bytes(n);
}
const pressures={MemoryPressure:"内存紧张",DiskPressure:"磁盘空间不足",PIDPressure:"进程数紧张"};
function facts(rows) {
  return group("facts",...rows.filter(([,v])=>v!=null && v!=="").map(([label,value])=>
    group("fact",element("small",label),typeof value==="string"?element("span",value):value)));
}

export function clusterInventory(nodes,{button,openPanel,copyButton,refresh}) {
  if (!nodes?.enabled) {
    const failed=nodes?.failed;
    return group("box observer-message",element("h2",failed?"暂时无法读取集群状态":"尚未接入节点信息"),
      element("p",failed?"节点信息读取失败。下方任务来自执行服务，仍可查看。":
        "执行服务已接入。管理员开启只读节点观察后，这里会显示 Kubernetes 版本、节点健康状态和可分配资源。"),
      button("重新检查",()=>refresh()));
  }
  const total=nodes.items.length;
  const ready=nodes.items.filter(n=>n.ready).length;
  const accepting=nodes.items.filter(n=>n.ready && !n.cordoned && !n.requires_toleration && !n.pressure?.length).length;
  const version=nodes.server_version;
  const distribution=version?.includes("+k3s")?"K3s":"Kubernetes";
  const title=element("h2",distribution+" 集群");
  const status=element("span",total===0?"暂无节点":!ready?"暂无就绪节点":ready!==total?"部分节点未就绪":
    accepting!==total?"调度受限":"节点正常","badge "+(accepting===total && total?"good":"waiting"));
  const heading=group("section-title",group("actions",title,status),element("small",nodes.observed_at?"更新于 "+date(nodes.observed_at):""));
  const identity=nodes.cluster_uid?button("集群详情",()=>openPanel("集群详情",
    facts([["集群 ID",element("code",nodes.cluster_uid)],["服务端版本",version],["工作负载命名空间",nodes.namespace],["观测时间",date(nodes.observed_at)]]),
    group("actions",copyButton("复制集群 ID",nodes.cluster_uid)))):null;
  const summary=group("cluster-metrics",
    group("fact",element("small","Kubernetes 版本"),element("strong",version||"未上报")),
    group("fact",element("small","就绪节点 / 总数"),element("strong",ready+" / "+total)),
    group("fact",element("small","无调度限制的节点"),element("strong",String(accepting))),
    group("fact",element("small","沙箱命名空间"),element("strong",nodes.namespace||"未上报")));
  const panel=group("box cluster-profile",heading,summary);
  if (identity) heading.append(identity);
  const rows=nodes.items.map(n=>{
    const blocked=!n.ready?"未就绪":n.cordoned?"已暂停调度":n.requires_toleration?"需容忍污点":n.pressure?.length?"资源紧张":"就绪";
    const flags=(n.pressure||[]).map(p=>pressures[p]||p);
    const name=group("box-name",element("strong",n.name),element("small",
      [n.control_plane?"控制平面":null,n.desktop_pool?"云电脑节点":null].filter(Boolean).join(" · ")||"工作节点"));
    const state=group("box-state",element("span",blocked,"badge "+(!n.ready?"bad":blocked==="就绪"?"good":"waiting")),
      flags.length?element("small",flags.join("，")):null);
    const inspect=button("查看节点",()=>openPanel("节点详情 · "+n.name,
      facts([["节点状态",blocked],["资源压力",flags.join("，")||"未报告异常"],["Kubelet 版本",n.kubelet_version],
        ["操作系统",n.os_image],["处理器架构",n.architecture],["容器运行时",n.container_runtime],
        ["可分配 CPU",cpu(n.cpu)],["可分配内存",memory(n.memory)],["Pod 数量上限",n.pod_limit],
        ["云电脑节点池",n.desktop_pool?"已登记":null],["运行时处理器",n.handlers?.join("，")||"未上报"],
        ["GPU 配额",n.gpus],["KVM 设备配额",n.kvm]]),
      group("actions",copyButton("复制节点名称",n.name))));
    return [name,state,cpu(n.cpu),memory(n.memory),n.pod_limit||"—",inspect];
  });
  return group("catalog-section",panel,element("h2","节点与资源"),
    table(["节点名称","状态","可分配 CPU","可分配内存","Pod 上限","操作"],rows,"集群已连接，暂未返回节点。"),
    element("small","可分配资源是节点能提供给所有 Pod 的总量。正在运行的任务会占用其中一部分。"));
}

const kindNames={rootfs:"系统磁盘快照",volumes:"数据卷快照",memory_and_disk:"内存与磁盘快照"};
function snapshotName(item,linked) {
  return linked?"云电脑休眠快照":kindNames[item.kind]||"其他快照";
}

// One hibernation request belongs to a single workspace generation. Walk
// actual restore receipts, never infer success from a matching ID prefix.
async function workspaceLinks(items,workspaces,request) {
  const memory=new Map(items.filter(s=>s.kind==="memory_and_disk").map(s=>[s.id,s]));
  const links=new Map();
  if (!memory.size) return links;
  const bySource=new Map();
  for (const s of memory.values()) {
    if (!bySource.has(s.source_sandbox_id)) bySource.set(s.source_sandbox_id,[]);
    bySource.get(s.source_sandbox_id).push(s);
  }
  for (const w of workspaces) {
    const current=bySource.get(w.sandbox_id)||[];
    const live=current.filter(s=>s.cleanup!=="complete" && !["failed","collected"].includes(s.state));
    if (live.length===1 && ["hibernating","hibernated","resuming","discarding"].includes(w.phase)) {
      links.set(live[0].id,{workspace:w,current:true});
    }
    let target=w.sandbox_id;
    const seen=new Set();
    for (let g=w.generation;g>1 && !seen.has(target) && links.size<memory.size;g--) {
      seen.add(target);
      let receipt;
      try {receipt=await request("v1/sandboxes/"+target+"/restoration");}
      catch (error) {
        if (error.name==="AbortError") throw error;
        break;
      }
      const s=memory.get(receipt.snapshot_id);
      if (!s || receipt.sandbox?.id!==target || receipt.operation?.state!=="succeeded") break;
      links.set(s.id,{workspace:w,current:false,target,cleanup:receipt.sandbox.cleanup});
      target=s.source_sandbox_id;
    }
  }
  return links;
}

function describe(s,link) {
  if (s.cleanup==="complete" || s.state==="collected") return ["已回收","快照数据已删除，仅保留操作记录。",""];
  if (s.state==="failed") return ["保存失败",s.error?.message||"保存未完成，请检查来源状态。","bad"];
  if (s.state==="unknown") return ["待确认","尚未确认保存结果，请稍后刷新。","waiting"];
  if (s.state==="collecting") return ["回收中","正在释放快照占用的存储空间。","busy"];
  if (link?.current) {
    const phase=link.workspace.phase;
    if (phase==="resuming") return ["恢复中","正在申请资源并恢复桌面，请稍候。","busy"];
    if (phase==="discarding") return ["回收中","正在删除这次休眠保存的内容。","busy"];
    if (phase==="hibernated" && s.state==="ready") return ["可恢复","恢复后可继续使用原来的窗口、程序和文件。","good"];
    return ["保存中","正在保存桌面，完成后可恢复。","busy"];
  }
  if (s.state!=="ready") return ["保存中","请等待快照保存完成。","busy"];
  if (link) return ["已恢复",link.cleanup==="complete"?"这份快照已用过，恢复出的桌面已结束。不能再次恢复。":
    "这份快照已用过。请到「云电脑」查看当前桌面。",""];
  if (s.kind==="rootfs") return ["可克隆","从保存的系统磁盘创建新沙箱，程序需要重新启动。","good"];
  if (s.kind==="volumes") return ["数据已保存","包含数据卷中的文件，恢复时需要兼容的卷配置。",""];
  return ["已保存","已保存内存与磁盘，尚未确认可恢复的工作区。请查看来源和详情。",""];
}

export async function snapshotView(items,workspaces,{button,openPanel,copyButton,request,desktopAction,clone,branches,removeSnapshot,capture,sources}) {
  const links=await workspaceLinks(items,workspaces,request);
  const cloud=workspaces.length>0 || sources.desktop;
  const go = (text,route,style="")=>{
    const a=element("a",text,"snapshot-link "+style);
    a.href="#"+route;
    return a;
  };
  const help=group("box snapshot-help",
    group("",element("h2",cloud?"下次从这里继续工作":"保存可重复使用的环境"),
      element("p",cloud?"在「云电脑」点「休眠」，保存打开的窗口、程序和文件。回来后点「恢复云电脑」，每份休眠快照只能恢复一次。":
        "在支持磁盘快照的运行中沙箱点「更多 → 拍快照」。保存后，可从同一份磁盘创建多个独立沙箱。")),
    group("actions",go(cloud?"前往云电脑":"前往沙箱",cloud?"workspaces":"sandboxes","primary")));
  const running=workspaces.filter(d=>d.phase==="active");
  if (running.length) {
    const choose=button("休眠并保存",()=>openPanel("选择要休眠的云电脑",
      element("p","休眠会暂停这台云电脑并保存当前工作。请先关闭正在查看桌面的标签页。"),
      ...running.map(d=>group("row",element("strong","云电脑 "+short(d.workspace_id)),
        button("确认休眠",()=>desktopAction(d,"hibernate"),"primary")))));
    help.lastElementChild.prepend(choose);
  }
  if (sources.roots.length) help.lastElementChild.append(button("保存系统磁盘",()=>openPanel("选择要保存的沙箱",
    ...sources.roots.map(b=>group("row",identifier(b.id),button("拍快照",()=>capture(b)))))));
  const live=[],past=[];
  let restored=false;
  for (const s of [...items].sort((a,b)=>Date.parse(b.created_at)-Date.parse(a.created_at))) {
    const link=links.get(s.id), w=link?.workspace;
    const [status,reason,tone]=describe(s,link);
    const title=snapshotName(s,link);
    const tag=element("span",status,"badge "+(tone==="busy"?"waiting in-progress":tone));
    const actions=group("actions");
    const canResume=link?.current && w.phase==="hibernated" && s.state==="ready" && s.cleanup!=="complete";
    if (canResume) actions.append(button("恢复云电脑",()=>desktopAction(w,"resume"),"terminal-action"));
    if (s.state==="ready" && s.kind==="rootfs" && s.cleanup!=="complete") {
      actions.append(button("克隆沙箱",()=>clone(s),"terminal-action"),button("创建多个副本",()=>branches(s)));
    }
    if (link && !link.current && w.phase==="active") actions.append(button("连接当前桌面",()=>desktopAction(w,"connect"),"terminal-action"));
    const inspect=button("详情",()=>{
      const raw=element("details","","reference");
      raw.append(element("summary","技术信息"),element("pre",JSON.stringify(s,null,2)));
      const view=facts([["类型",title],["当前状态",status],["创建时间",date(s.created_at)],
        [w?"云电脑 ID":"来源沙箱 ID",element("code",w?.workspace_id||s.source_sandbox_id)],
        ["快照 ID",element("code",s.id)],["恢复后的沙箱",link?.target?element("code",link.target):null]]);
      openPanel("快照详情",element("p",reason),view,group("actions",copyButton("复制快照 ID",s.id),
        copyButton("复制来源 ID",s.source_sandbox_id)),raw);
    });
    actions.append(inspect);
    if (canResume) actions.append(button("删除",()=>desktopAction(w,"discard"),"danger"));
    else if (s.state==="ready" && s.cleanup!=="complete" && !link?.current &&
        (!link || link.cleanup==="complete")) {
      actions.append(button("删除",()=>removeSnapshot(s,title),"danger"));
    }
    const row=[group("snapshot-title",element("strong",title),
      element("small",(w?"云电脑 ":"来源沙箱 ")+short(w?.workspace_id||s.source_sandbox_id))),
      date(s.created_at),group("snapshot-state",tag,element("small",reason)),actions];
    if (link && !link.current && s.state==="ready" && s.cleanup!=="complete") restored=true;
    if (s.cleanup==="complete" || s.state==="collected" || (link && !link.current)) past.push(row);
    else live.push(row);
  }
  const list=rows=>table(["快照与来源","保存时间","状态与用途","操作"],rows);
  const result=[help];
  if (live.length) result.push(group("catalog-section",element("h2","当前快照 · "+live.length),list(live)));
  else result.push(group("box empty snapshot-empty",element("strong",past.length?"当前没有可恢复或克隆的快照":"还没有快照"),
       element("p",cloud?"需要保留桌面时，请在到期前休眠。关闭浏览器不会自动保存工作。":"保存快照后，它会出现在此处。")));
  if (past.length) {
    const history=element("details","","workspace-history");
    history.open=!live.length && restored;
    history.append(element("summary","历史记录 · "+past.length),list(past));
    result.push(history);
  }
  return result;
}
