// System disks are separate from project file archives and memory snapshots.
// Only the server supplies the actor, version bindings and physical volumes.
import {element,group,field,short,bytes,date} from "./ui.js";

const tasks="v1/disk-tasks";
const phases={queued:"等待准备",copying:"正在复制磁盘",verifying:"正在核对磁盘",cleaning:"正在清理失败任务",deleting:"正在删除快照",failed:"未完成",ready:"已完成"};
const actions={prepare:"准备工作盘",restore:"恢复为新桌面",snapshot:"创建个人快照",save_version:"保存模板版本"};
export const pendingCopy=item=>["queued","copying","verifying","cleaning","deleting"].includes(item?.phase);

function toggle(label,checked,disabled) {
  const input=element("input");
  input.type="checkbox";input.id="right-"+crypto.randomUUID();input.checked=checked;input.disabled=disabled;
  const text=element("label",label);text.htmlFor=input.id;
  return {input,node:group("disk-toggle",input,text)};
}

export async function assignments(ctx,image,available) {
  const {check,button,request,notice,refresh,panels}=ctx;
  const url="v1/qemu/images/"+ctx.uuid(image.id)+"/access";
  const current=await request(url);
  check(current.sha256===image.sha256,"模板已变更，请刷新后重新选择。");
  const grants=new Map(current.grants.map(g=>[g.user_id,g]));
  const search=field("查找账号","","search",{placeholder:"输入邮箱筛选",required:false});
  const list=group("disk-roster");
  const count=element("small");
  count.setAttribute("role","status");
  const users=[...current.users].sort((a,b)=>Number(grants.has(b.id))-Number(grants.has(a.id))||a.email.localeCompare(b.email));
  const rows=users.map(user=>{
    const existing=grants.get(user.id);
    const reason=!user.enabled?"账号已停用":!user.activated?"等待激活":user.role!=="developer"?"只读账号":"";
    const use=toggle("可以使用",!!existing?.can_use&&!reason,!!reason);
    const snapshot=toggle("可以打快照",!!existing?.can_snapshot&&use.input.checked,!available||!use.input.checked);
    const row=element("fieldset",null,"disk-recipient");
    row.append(element("legend",user.email),group("disk-rights",use.node,snapshot.node));
    if(reason)row.append(element("small",reason+" · 请先在账号管理中启用开发权限"));
    use.input.onchange=()=>{
      snapshot.input.disabled=!available||!use.input.checked;
      if(!use.input.checked)snapshot.input.checked=false;
      summary();
    };
    snapshot.input.onchange=()=>{if(snapshot.input.checked)use.input.checked=true;summary()};
    list.append(row);
    return {row,user,use:use.input,snapshot:snapshot.input};
  });
  const empty=element("p","没有匹配的账号。");
  list.append(empty);
  function summary(){
    let matches=0;
    const query=search.input.value.trim().toLowerCase();
    for(const r of rows){r.row.hidden=!r.user.email.toLowerCase().includes(query);if(!r.row.hidden)matches++}
    empty.hidden=matches>0;
    count.textContent=rows.filter(r=>r.use.checked).length+" 人可以使用 · "+rows.filter(r=>r.snapshot.checked).length+" 人可以打快照";
  }
  search.input.oninput=summary;
  summary();
  const intro=group("disk-summary",element("strong",image.spec.name+" · "+short(image.id)),
    element("small","只对当前版本生效。用户只能给自己的桌面打快照。取消使用会断开桌面连接。"));
  if(!available)intro.append(element("small","该运行环境暂未启用离线磁盘快照。"));
  const clear=button("取消全部勾选",()=>{for(const r of rows){r.use.checked=false;r.snapshot.checked=false;r.snapshot.disabled=true}summary()});
  const send=async()=>{
    const selected=rows.filter(r=>r.use.checked).map(r=>({user_id:r.user.id,can_use:true,can_snapshot:r.snapshot.checked}));
    const expanded=selected.some(r=>!grants.has(r.user_id)||r.can_snapshot&&!grants.get(r.user_id).can_snapshot);
    if(expanded&&!await ctx.confirmAction("仅向勾选的 "+selected.length+" 个账号发布「"+image.spec.name+"」。请先核实使用授权，并清除磁盘上的私人文件、登录凭据和自动登录设置。","已核实，确认发布"))return;
    if(!selected.length&&grants.size&&!await ctx.confirmAction("撤销此版本的全部成员权限？已有桌面连接会断开，个人工作盘和快照会保留。","撤销全部授权"))return;
    let result;
    try{
      result=await request(url,{method:"PUT",body:{revision:current.revision,sha256:current.sha256,grants:selected}});
    }catch(e){
      if(e.status===409)throw new Error("其他管理员已修改权限。请重新打开授权面板再保存。");
      if(e.status===400)throw new Error("账号状态已变化，请刷新后重新选择已启用的开发账号。");
      throw e;
    }
    check(result.sha256===image.sha256&&result.grants.length===selected.length,"未确认授权结果，请刷新查看。");
    await panels.close();await refresh();
    notice(selected.length?"已向 "+selected.length+" 个指定账号开放当前版本":"该版本仅管理员可用");
  };
  const members=rows.length||grants.size?
    ctx.form([intro,search,group("row",count,clear),list,element("small","未勾选的账号无法使用。新版本需要重新授权。")],"保存授权",send):
    group("wb-stack",intro,element("p","尚无可选账号。请先在账号管理中创建账号并授予开发权限。"),
      button("前往账号管理",async()=>{await panels.close();location.hash="users"}));
  ctx.openPanel("发布给指定用户",members);
}

export async function loadTasks(ctx){
  if(!ctx.health.shared_control||ctx.health.qemu!==1||!(ctx.access?.administrator||ctx.access?.personal))return [];
  try{return (await ctx.request(tasks)).items||[]}
  catch(e){if([403,404].includes(e.status))return [];throw e}
}
export async function submitCopy(ctx,body,id){
  let task;
  try{task=await ctx.request(tasks+"/"+ctx.uuid(id),{method:"PUT",body})}
  catch(e){
    if(e.status===403||e.status===404)throw new Error("该版本或快照不可用，请核实当前账号的使用和快照权限。");
    if(e.status===409)throw new Error("请检查桌面是否已经停止、名称是否重复，或等待其他磁盘任务完成后重试。");
    if(e.status===413||e.status===429)throw new Error("工作盘或快照数量已达上限，或节点可用空间不足。请先清理不用的磁盘。");
    throw e;
  }
  ctx.check(task.id===id&&task.action===body.action&&task.image===body.image,"磁盘任务身份不符，请刷新重试。");
  await ctx.panels.close();
  const next=body.action==="save_version"?"#images":"#sandboxes";
  if(location.hash!==next)location.hash=next;else await ctx.refresh();
  ctx.notice(actions[body.action]+"已提交。可以离开页面，稍后查看进度。");
}
export function capture(ctx,row,action){
  const save=action==="save_version";
  const label=save?"保存为新版本":"创建个人快照";
  const request=ctx.key();
  const name=field(save?"新版本名称":"快照名称",row.name.slice(0,42)+(save?" · 新版本":" · 快照"),"text",{maxLength:60});
  const copy=ctx.form([name,element("p",save?"保存这台桌面上的软件、文件和系统设置。原模板和草稿保持不变，新版本默认仅管理员可用。":"保存已关机的系统盘，包含软件和文件，不包含内存。恢复时会新建桌面，原桌面保留。"),
    element("small","保存期间不能启动或删除来源桌面。独立副本会额外占用磁盘空间。")],label,
    ()=>submitCopy(ctx,{action,name:name.input.value.trim(),image:row.work.vm.version_id,project:row.id,generation:row.binding.generation},request));
  ctx.openPanel(label+" · "+row.name,copy);
}
function restore(ctx,item) {
  const id=ctx.key();
  const name=field("新桌面名称",item.name.slice(0,44)+" · 恢复","text",{maxLength:60});
  ctx.openPanel("恢复为新桌面",ctx.form([name,element("p","从「"+item.name+"」创建独立工作盘。不会覆盖原桌面，复制完成后可在沙箱列表中启动。")],
    "开始恢复",()=>submitCopy(ctx,{action:"restore",name:name.input.value.trim(),image:item.image,point:item.id},id)));
}

export function taskList(ctx,items,scope,rows=[]){
  const active=items.filter(pendingCopy);
  const points=items.filter(t=>t.action==="snapshot"&&t.phase==="ready");
  const failed=items.filter(t=>t.phase==="failed").slice(0,3);
  const tasks=scope==="points"?points:scope==="images"?active.filter(t=>t.action==="save_version"):active;
  if((scope==="points"&&!points.length)||(!tasks.length&&!failed.length&&(!points.length||scope!=="list")))return null;
  const section=group("box disk-jobs");
  const title=element("h2",scope==="points"?"Windows 个人快照":"系统盘任务");
  section.dataset.pending=String(tasks.some(pendingCopy));
  const tools=group("actions");
  if(scope==="list"&&points.length)tools.append(ctx.button("我的 Windows 快照 · "+points.length,()=>ctx.openPanel("我的 Windows 快照",taskList(ctx,items,"points",rows))));
  if(!tasks.length&&scope==="list")title.textContent="Windows 工作盘";
  section.append(group("section-title",title,tools));
  for(const item of tasks){
    const ready=item.phase==="ready";
    const info=group("wb-stack",element("strong",item.name),
      element("small",ready?date(item.completed_at)+" · 系统盘 "+bytes(item.bytes)+" · 不含内存":
        actions[item.action]+" · "+date(item.created_at)+" · "+bytes(item.bytes)));
    const actionsBar=group("actions");
    if(ready){
      const source=rows.find(r=>r.id===item.project);
      info.append(element("small","来源 "+(source?.name||short(item.project))+" · 仅自己可用"));
      if(source?.work?.vm?.can_snapshot===false)info.append(element("small","恢复需要此版本的快照权限。"));
      else actionsBar.append(ctx.button("恢复为新桌面",()=>restore(ctx,item)));
      actionsBar.append(ctx.button("删除",async()=>{
        if(!await ctx.confirmAction("永久删除快照「"+item.name+"」？不会影响已经恢复的桌面。","删除快照"))return;
        await ctx.remove("v1/disk-tasks/"+ctx.uuid(item.id));
        await ctx.panels.close();await ctx.refresh();ctx.notice("正在删除个人快照");
      },"danger"));
    }else actionsBar.append(element("span",phases[item.phase],"badge waiting in-progress"));
    section.append(group("row disk-job",info,actionsBar));
  }
  if(failed.length&&scope!=="points"){
    const history=element("details");
    history.append(element("summary","最近未完成的磁盘任务 · "+failed.length));
    for(const job of failed)history.append(element("p",job.name+" · "+actions[job.action]+"失败。来源盘未变。请检查存储空间、运行权限与节点状态。"));
    section.append(history);
  }
  return section;
}
