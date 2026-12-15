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

function meter(title,used,total,format,extra="") {
  const row=group("node-meter");
  const valid=Number.isFinite(used) && used>=0 && Number.isFinite(total) && total>0;
  const percent=valid ? Math.round(used*1000/total)/10 : null;
  row.append(group("quota-label",element("span",title),element("strong",valid?percent+"%":"暂无数据")));
  if (valid) {
    const bar=element("progress");
    bar.max=total;bar.value=used;
    bar.setAttribute("aria-label",title+" 使用率");
    if (percent>=90) bar.className="near-limit";
    row.append(bar,element("small",format(used)+" / "+format(total)+extra));
  }
  return row;
}

function schedulable(node) {
  return node.ready && !node.cordoned && !node.requires_toleration &&
    node.pressure_known===true && !node.pressure.length;
}

function desktopSlots(node,quotas,shared) {
  const m=node.metrics;
  if (!m?.desktop_installation_id || !Number.isInteger(m.desktop_limit)) return;
  const q=quotas?.find(i=>i.installation_id===m.desktop_installation_id);
  if (!q?.available || !q.used) return;
  // In shared mode, the global quota also includes command and graphical
  // development containers. Only the verified KVM worker knows native charges.
  if(shared&&(!Number.isSafeInteger(m.desktop_reserved)||m.desktop_reserved<0||
    !Number.isSafeInteger(m.desktop_available)||m.desktop_available<0||m.desktop_available>m.desktop_limit))return;
  const used=shared?m.desktop_reserved:q.used.sandboxes;
  const total=Math.min(m.desktop_limit,q.limits.max_sandboxes,Math.floor(q.limits.cpu_cores),
    Math.floor(q.limits.memory_gib*2),Math.floor(q.limits.max_pids/256));
  const available=m.kvm_available==null ? null :
     !schedulable(node) || !m.kvm_available ? 0 :
     Math.max(0,Math.min(shared?m.desktop_available:total-used,q.available.sandboxes,Math.floor(q.available.cpu_millis/1000),
        Math.floor(q.available.memory_bytes/(512*2**20)),Math.floor(q.available.pids/256),
        Math.floor((m.cpu_total_millis-m.cpu_millis)/1000),Math.floor((m.memory_total_bytes-m.memory_used_bytes)/(768*2**20))));
  return {used,total,available};
}

function pressure(node) {
  if (node.pressure?.length) return node.pressure.map(p=>pressures[p]||p).join("、");
  return node.pressure_known?"正常":"状态未知";
}

function device(node) {
  const available=node.metrics?.kvm_available;
  if (available===true) return "可用";
  if (available===false) return "不可用";
  return node.kvm!=null?"KubeVirt 配额 "+node.kvm:node.desktop_pool?"未能核实":"未检测";
}

function utilization(node) {
  const m=node.metrics;
  if (!m || node.monitor_state!=="active") {
    return element("small",node.monitor_state==="unavailable"?"监控数据暂不可用，请稍后刷新。":"尚未启用节点资源采样。");
  }
  const cores=v=>number(v/1000)+" 核";
  return group("node-meters",meter("CPU",m.cpu_millis,m.cpu_total_millis,cores),
    meter("内存",m.memory_used_bytes,m.memory_total_bytes,bytes),
    m.disk_total_bytes ? meter("系统盘",m.disk_used_bytes,m.disk_total_bytes,bytes):
      element("small",m.source==="host"?"系统盘读数暂不可用":"远程采样未提供磁盘数据"));
}

export function liveCapacity(nodes,quotas,quotaLeft,desktopReady,shared=false) {
  const items=nodes?.items||[];
  const estimate=n=>n.estimate?.cpu_millis===1000 && n.estimate?.memory_mib===1024 && n.capacity_tier!=="unknown";
  const eligible=items.filter(n=>n.command_route===true && schedulable(n) && n.handlers?.includes("runsc-loopback"));
  const report=eligible.filter(estimate);
  const verified=items.length>0 && items.every(n=>typeof n.command_route==="boolean");
  const limit=verified && report.length===eligible.length ? report.reduce((s,n)=>s+n.estimate.slots,0):null;
  const commands=quotaLeft===0?0:limit!=null && quotaLeft!=null?Math.min(quotaLeft,limit):null;
  const desktops=items.map(n=>desktopSlots(n,quotas,shared)).filter(Boolean);
  const distinct=new Set(items.map(n=>n.metrics?.desktop_installation_id).filter(Boolean));
  const desktop=desktops.length && distinct.size===desktops.length && (!shared||distinct.size===1) ? {
    used:desktops.reduce((s,d)=>s+d.used,0), total:desktops.reduce((s,d)=>s+d.total,0),
    available:desktops.every(d=>Number.isInteger(d.available))?desktops.reduce((s,d)=>s+d.available,0):null
  }:null;
  const desktopSummary=!desktopReady?"可休眠桌面暂不可用":desktop ?
    "已占用 "+desktop.used+" / "+desktop.total+"，含预热和回收中的实例。按 1 核、512 MiB 估算。":
    "暂时无法核对桌面节点容量，请检查节点和执行服务。";
  const cell=(label,value,hint)=>group("fact",element("small",label),
    element("strong",value==null?"暂无估算":String(value)),element("small",hint));
  const area=group("box launch-room",cell(shared?"常规沙箱 · 预计可创建":"预计还能创建的命令沙箱",commands,quotaLeft==null?"配额暂不可用":(verified?"匹配执行路由的可用节点 "+eligible.length+" 台，按 1 核、1 GiB 估算":"执行路由尚未核实")+"，配额剩余 "+quotaLeft),
    cell("可休眠桌面沙箱 · 预计可创建",desktopReady?desktop?.available:null,desktopSummary));
  if(shared)area.append(element("small","两种规格共用配额，预计数量不能相加。开发环境开启桌面仍按常规沙箱计算。","capacity-note"));
  area.dataset.live="true";
  return area;
}

export function overviewMonitor(nodes) {
  const local=nodes?.items?.find(n=>n.metrics?.source==="host");
  if (!local) return null;
  const link=element("a","查看节点 →","skill-link");
  link.href="#cluster";
  return group("box overview-monitor",group("section-title",element("h2","节点资源使用率"),link),
    utilization(local),element("small",local.name+" · "+date(local.metrics.sampled_at)));
}

export function clusterInventory(nodes,{button,openPanel,copyButton,refresh,quotas,shared=false}) {
  if (!nodes?.enabled) {
    const failed=nodes?.failed;
    return group("box observer-message",element("h2",failed?"暂时无法读取集群状态":"尚未接入节点信息"),
      element("p",failed?"节点信息读取失败。下方任务来自执行服务，仍可查看。":
        "执行服务已接入。管理员开启只读节点观察后，这里会显示 Kubernetes 版本、节点健康状态和可分配资源。"),
      button("重新检查",()=>refresh()));
  }
  const total=nodes.items.length;
  const ready=nodes.items.filter(n=>n.ready).length;
  const accepting=nodes.items.filter(schedulable).length;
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
    const blocked=!n.ready?"未就绪":n.cordoned?"已暂停调度":n.requires_toleration?"调度受限":n.pressure?.length?"资源紧张":"就绪";
    const tier=({high:"充足",medium:"适中",low:"偏低",blocked:"调度受限",full:"已满"})[n.capacity_tier] ||
        (n.monitor_state==="disabled"?"未启用采样":"暂不可用");
    const roles=[n.control_plane?"控制平面":null,n.desktop_pool?"可休眠桌面节点":null].filter(Boolean).join(" · ")||"工作节点";
    const info=button("查看节点",()=>openPanel("节点详情 · "+n.name,
      facts([["节点状态",blocked],["命令任务路由",n.command_route==null?"尚未核实":n.command_route?"已登记，仍需通过调度检查":"当前部署未选择此节点"],["资源压力",pressure(n)],["Kubelet 版本",n.kubelet_version],
        ["操作系统",n.os_image],["处理器架构",n.architecture],["容器运行时",n.container_runtime],
        ["可分配 CPU",cpu(n.cpu)],["可分配内存",memory(n.memory)],["Pod 数量上限",n.pod_limit],
        ["KVM 设备",device(n)],["运行时处理器",n.handlers?.join("，")||"未上报"],
        ["GPU 配额",n.gpus],["KubeVirt 设备配额",n.kvm],
        ["最近采样",n.metrics?date(n.metrics.sampled_at):null]]),
      group("actions",copyButton("复制节点名称",n.name))));
    const header=group("section-title",group("actions",element("h3",n.name),
        element("span",blocked,"badge "+(!n.ready?"bad":blocked==="就绪"?"good":"waiting")),element("small",roles)),info);
    const vm=desktopSlots(n,quotas,shared);
    const factsRow=group("node-facts",
      element("span","KVM "+device(n)),
      vm?element("span","虚拟机名额已占 "+vm.used+" / "+vm.total):null,
      element("span","空闲程度 "+tier),
      element("span","资源压力 "+pressure(n)),
      element("span","Pod 上限 "+(n.pod_limit??"未上报")));
    return group("box monitored-node",header,utilization(n),factsRow,
      element("small","Kubernetes 可分配 "+cpu(n.cpu)+" · "+memory(n.memory)+
        (n.metrics?" · 采样于 "+date(n.metrics.sampled_at):"")));
  });
  const view=group("catalog-section",panel,element("h2","节点与资源"),...rows);
  if (!total) view.append(group("box empty","集群已连接，暂未返回节点。"));
  view.dataset.live="true";
  return view;
}

const kindNames={rootfs:"系统磁盘快照",volumes:"数据卷快照",memory_and_disk:"内存与磁盘快照"};
function snapshotName(item,linked,shared) {
  return linked?(shared?"桌面休眠快照":"云电脑休眠快照"):kindNames[item.kind]||"其他快照";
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

function describe(s,link,shared) {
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
  if(link&&shared)return link.cleanup==="complete"?
    ["已使用","恢复出的实例已经结束。此快照只能使用一次，清理后可释放空间。",""]:
    ["已使用","已从这里唤醒。恢复出的实例仍占用此快照，结束并完成回收后才能清理。",""];
  if (link) return ["已恢复",link.cleanup==="complete"?"这份快照已用过，恢复出的桌面已结束。不能再次恢复。":
    "这份快照已用过。请到「云电脑」查看当前桌面。",""];
  if (s.kind==="rootfs") return ["可克隆","从保存的系统磁盘创建新沙箱，程序需要重新启动。","good"];
  if (s.kind==="volumes") return ["数据已保存","包含数据卷中的文件，恢复时需要兼容的卷配置。",""];
  return ["已保存","已保存内存与磁盘，尚未确认可恢复的工作区。请查看来源和详情。",""];
}

export async function snapshotView(items,workspaces,{button,openPanel,copyButton,request,desktopAction,clone,branches,memoryCopies,removeSnapshot,capture,sources,rights}) {
  const shared=Boolean(rights);
  const {write,launch,view,fork}=rights||{write:true,launch:true,view:true,fork:true};
  const links=await workspaceLinks(items,workspaces,request);
  const cloud=workspaces.length>0 || sources.desktop;
  const go = (text,route,style="")=>{
    const a=element("a",text,"snapshot-link "+style);
    a.href="#"+route;
    return a;
  };
  const help=group("box snapshot-help",
    group("",element("h2",cloud?"下次从这里继续工作":"保存可重复使用的环境"),
      element("p",cloud&&shared?"在「沙箱」里为可休眠的桌面选择「休眠」。唤醒后仍是同一个沙箱。普通开发环境可在「项目归档」找回已保存的文件。":cloud?"在「云电脑」点「休眠」，保存打开的窗口、程序和文件。需要多台时，先点「创建内存副本」。原云电脑仍可恢复一次。":
        "在支持磁盘快照的运行中沙箱点「更多 → 拍快照」。保存后，可从同一份磁盘创建多个独立沙箱。")),
    group("actions",go(cloud&&!shared?"前往云电脑":"前往沙箱",cloud&&!shared?"workspaces":"sandboxes","primary")));
  const running=workspaces.filter(d=>d.phase==="active");
  if (running.length&&launch&&sources.desktop) {
    const choose=button("休眠并保存",()=>openPanel(shared?"选择要休眠的沙箱":"选择要休眠的云电脑",
      element("p","休眠会暂停桌面并保存当前工作。请先关闭正在查看桌面的标签页。"),
      ...running.map(d=>group("row",element("strong",shared?d.name+" · "+short(d.logical):"云电脑 "+short(d.workspace_id)),
        button("确认休眠",()=>desktopAction(d,"hibernate"),"primary")))));
    help.lastElementChild.prepend(choose);
  }
  if (write&&sources.roots.length) help.lastElementChild.append(button("保存系统磁盘",()=>openPanel("选择要保存的沙箱",
    ...sources.roots.map(b=>group("row",identifier(b.id),button("拍快照",()=>capture(b)))))));
  const live=[],past=[],spent=[];
  let restored=false;
  for (const s of [...items].sort((a,b)=>Date.parse(b.created_at)-Date.parse(a.created_at))) {
    const link=links.get(s.id), w=link?.workspace;
    const [status,reason,tone]=describe(s,link,shared);
    const title=snapshotName(s,link,shared);
    const used=shared&&link&&!link.current&&s.state==="ready"&&s.cleanup!=="complete";
    const tag=element("span",status,"badge "+(tone==="busy"?"waiting in-progress":tone));
    const actions=group("actions");
    const canResume=link?.current && w.phase==="hibernated" && s.state==="ready" && s.cleanup!=="complete";
    if (fork && s.state==="ready" && s.kind==="memory_and_disk" && s.cleanup!=="complete" && (!link||canResume)) {
      actions.append(button("创建内存副本",()=>memoryCopies(s)));
    }
    if (canResume&&launch) actions.append(button(shared?"唤醒沙箱":"恢复云电脑",()=>desktopAction(w,"resume"),"terminal-action"));
    if (launch&&s.state==="ready" && s.kind==="rootfs" && s.cleanup!=="complete") {
      actions.append(button("克隆沙箱",()=>clone(s),"terminal-action"),button("创建多个副本",()=>branches(s)));
    }
    if (view&&link && !link.current && w.phase==="active") actions.append(button("连接当前桌面",()=>desktopAction(w,"connect"),"terminal-action"));
    const inspect=button("详情",()=>{
      const raw=element("details","","reference");
      raw.append(element("summary","技术信息"),element("pre",JSON.stringify(s,null,2)));
      const view=facts([["类型",title],["当前状态",status],["创建时间",date(s.created_at)],
        [w?(shared?"沙箱 ID":"云电脑 ID"):"来源沙箱 ID",element("code",w?.logical||w?.workspace_id||s.source_sandbox_id)],
        ...(shared&&w?[["原运行实例",element("code",s.source_sandbox_id)]]:[]),
        ["快照 ID",element("code",s.id)],["恢复后的沙箱",link?.target?element("code",link.target):null]]);
      openPanel("快照详情",element("p",reason),view,group("actions",copyButton("复制快照 ID",s.id),
        copyButton("复制来源 ID",s.source_sandbox_id)),raw);
    });
    actions.append(inspect);
    if (canResume&&launch) actions.append(button("删除",()=>desktopAction(w,"discard"),"danger"));
    else if (write&&s.state==="ready" && s.cleanup!=="complete" && !link?.current &&
        (!link || link.cleanup==="complete")) {
      actions.append(button(used?"清理已用快照":"删除",()=>removeSnapshot(s,title),"danger"));
    }
    const row=[group("snapshot-title",element("strong",title),
      element("small",w&&shared?w.name+" · "+short(w.logical):(w?"云电脑 ":"来源沙箱 ")+short(w?.workspace_id||s.source_sandbox_id))),
      date(s.created_at),group("snapshot-state",tag,element("small",reason)),actions];
    if(used){spent.push(row);continue}
    if (link && !link.current && s.state==="ready" && s.cleanup!=="complete") restored=true;
    if (s.cleanup==="complete" || s.state==="collected" || (link && !link.current)) past.push(row);
    else live.push(row);
  }
  const list=rows=>table(["快照与来源","保存时间","状态与用途","操作"],rows);
  const result=[help];
  if (live.length) result.push(group("catalog-section",element("h2","当前快照 · "+live.length),list(live)));
  else if(!spent.length)result.push(group("box empty snapshot-empty",element("strong",past.length?"当前没有可恢复或克隆的快照":"还没有快照"),
       element("p",cloud?"需要保留桌面时，请在到期前休眠。关闭浏览器不会自动保存工作。":"保存快照后，它会出现在此处。")));
  if(spent.length){
    result.push(group("catalog-section",element("h2","已用快照 · 仍占用存储 "+spent.length+" 份"),
      element("small",write?"已用快照不能再次唤醒。计划升级或重启前，请确认恢复出的实例已结束，再清理不需要的快照。":"只能查看已用快照。需要清理时请联系有写入权限的管理员。"),list(spent)));
  }
  if (past.length) {
    const history=element("details","","workspace-history");
    history.open=!live.length && restored;
    history.append(element("summary","历史记录 · "+past.length),list(past));
    result.push(history);
  }
  return result;
}
