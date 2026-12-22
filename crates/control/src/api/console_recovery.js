// One storage view, with lifecycle-specific actions. Never infer a native
// restore point from a reservation or a hibernation record.
import {element,group,bytes,date,short} from "./ui.js";
import {desktopClient,mountTools} from "./desktop_tools.js";
import {capture,taskList} from "./disks.js";

function section(title,description){
  const part=group("gh-kind",element("h2",title),element("p",description));
  return part;
}
export function recoveryCenter(ctx,targets,core,items){
  const {rows:all,diskTasks}=targets;
  const rows=ctx.flow?ctx.flow.filter(all):all;
  const view=group("gh-recovery");
  const desktops=rows.filter(r=>r.work?.vm?.desktop_tools&&r.viewer&&r.mode==="temporary"&&r.state==="running"&&r.box);
  const eligible=desktops.filter(r=>r.work.vm.can_snapshot&&!r.unassigned&&ctx.can("write")&&ctx.can("execute"));
  const native=section("原生快照","恢复当前 Windows 实例的磁盘、内存和打开的程序。到期或删除实例时一起清除。");
  if(!eligible.length)native.append(element("small",desktops.length?"当前账号没有可管理的原生快照，请核对该镜像版本的快照授权。":"当前没有支持原生快照的临时桌面。"));
  for(const row of eligible){
    const vm=row.work.vm;
    const box=element("details");
    const summary=element("summary");
    const title=row.name.startsWith("qemu-")?vm.title:row.name;
    const count=element("span",null,"gh-count");
    const description=element("small");
    const setCount=(n,mib)=>{
      count.textContent=n==null?"":n+" 个快照";
      description.textContent=[short(row.box.id),mib?"已预留 "+bytes(mib*1048576):"",row.expires?"到期 "+date(row.expires):"","展开管理"].filter(Boolean).join(" · ");
    };
    setCount(vm.native_count,vm.native_reserved_mib);
    if(vm.native_count)count.textContent=vm.native_count+" 个预留，展开核实";
    summary.append(element("strong",title+"  "),count,description);
    const panel=group("gh-native-panel");
    panel.addEventListener("snapshot-change",({detail})=>setCount(detail.count,detail.count*(row.work.settings?.memory_mib||0)));
    const client=desktopClient(ctx.request,ctx.uuid(row.box.id));
    const bridge=mountTools(null,null,async (verb,value)=>{
      ctx.login.throwIfAborted();
      const res=await client(verb,value);
      if(verb==="status"&&res.view.job?.phase!=="pending"&&res.view.native)setCount(res.view.points.length,res.view.points.length*(row.work.settings?.memory_mib||0));
      return res;
    },()=>!ctx.login.aborted&&box.isConnected,panel);
    box.ontoggle=()=>{if(box.open)bridge.checkStatus()};
    box.append(summary,panel,group("actions",ctx.button("打开桌面",()=>ctx.go(row.id,"desktop"))));
    native.append(box);
    if(eligible.length===1)box.open=true;
  }
  const disks=section("个人磁盘快照","关机后保存工作盘。恢复时会创建一台新桌面，原工作盘和快照继续保留。");
  const choices=rows.filter(r=>r.mode==="machine"&&r.state==="stopped"&&r.binding?.generation>0&&r.work?.vm?.can_snapshot&&!r.job&&!r.unassigned);
  if(choices.length&&ctx.can("write")&&ctx.can("execute")){
    const create=ctx.button("创建磁盘快照",()=>ctx.openPanel("选择已停止的工作盘",...choices.map(r=>group("row",element("strong",r.name),ctx.button("选用",()=>capture(ctx,r,"snapshot"))))));
    disks.append(group("actions",create));
  }
  const points=taskList(ctx,ctx.flow?.filtered?diskTasks.filter(t=>rows.some(r=>r.id===t.project)):diskTasks,"points",rows);
  disks.append(points||element("small","还没有个人磁盘快照。"));
  const other=section("休眠与系统恢复点","查看可唤醒的桌面、可克隆的系统快照和已用恢复点。项目文件的历史版本在「项目归档」中。");
  const suspended=rows.filter(r=>r.vm&&r.mode==="memory"&&r.state==="hibernated");
  for(const row of suspended){
    const actions=group("actions");
    if(targets.rights.launch&&!row.unassigned)actions.append(ctx.button("唤醒",()=>ctx.act(row,"resume"),"primary"));
    if(targets.rights.write)actions.append(ctx.button("删除休眠快照",()=>ctx.act(row,"discard"),"danger"));
    other.append(group("row",group("wb-title",element("strong",row.name),element("small","Windows · "+date(row.work.saved_at)+" · 已释放计算资源")),actions));
  }
  if(items.length||targets.workspaces.length||core[0]?.querySelector("button"))other.append(...core);
  else if(!suspended.length)other.append(element("small","当前没有其他恢复点。"));
  view.append(native,disks,other);
  return [view];
}
