// Multi-environment plans keep human decisions, byte verification and program
// results distinct. The server owns every job, including browser disconnects.
import {element,group,table,field,select,date,short} from "./ui.js";
import {finder,filters,matchesEnvironment} from "./choices.js";
import {checkField,downloadBlob,formatSize,help,link,many,picker} from "./flow.js";

const modes={deliver:"文件分发",manual:"人工测试",verify:"文件校验",command:"自动测试",handoff:"失败后人工接管"};
const states={queued:"排队中",starting:"启动中",transferring:"传输中",snapshotting:"创建快照",manual:"等待人工确认",
  executing:"执行中",collecting:"收集结果",held:"保留现场",restoring:"恢复中",releasing:"正在回收",passed:"通过",failed:"失败",delivered:"已送达",cancelled:"已取消"};
const terminal=s=>["passed","failed","delivered","cancelled"].includes(s);
function stateLabel(s){
  const tone=s==="passed"||s==="delivered"?"good":s==="failed"||s==="held"?"bad":s==="cancelled"?"":"waiting";
  return element("span",states[s]||s,"badge "+tone);
}
const names=(ctx,item)=>item?.title?[item.title,item.image_version].filter(Boolean).join(" · "):ctx.environmentNames[item?.name]||item?.name||"未登记";
function summary(nums){return Object.entries(nums).filter(([,n])=>n).map(([s,n])=>(states[s]||s)+" "+n).join(" · ")}
function reason(s){
  const patterns=[
    [/Waiting for (.+) capacity/,"资源不足，正在等待可用配额。"],[/Waiting for Windows/,"等待 Windows 文件服务就绪。"],
    [/Desktop file already exists/,"公共桌面有同名文件，原文件已保留。请改名后重试。"],
    [/cannot preserve this file name/,"Windows 未能保留原文件名，请改名后重试。"],
    [/Destination exists/,"目标存在同名文件，内容不同。请改名后重试。"],[/file name, guest agent/,"请检查公共桌面的文件名和文件服务。"],
    [/approved desktop screenshot/,"截图收集失败，请检查桌面状态和 KubeVirt 截图支持。"],[/Workspace store unavailable/,"存储正在重试，稍后再查看。"],
    [/Source file/,"找不到要收集的文件，请核对路径。"],[/project permission|Project permission/i,"项目权限已变更。"],
    [/quota|capacity/i,"请核对当前剩余配额。"],[/Awaiting verified/,"正在确认实例与写入层已回收。"],
    [/Sandbox stopped/,"测试完成前实例已停止。"],[/digest/,"文件回读校验未通过。"],
    [/Execution/,"命令未成功结束，请查看退出码和运行日志。"]
  ];
  return patterns.find(([r])=>r.test(s))?.[1]||s;
}
function section(title,...items){
  return group("flow-section",element("h3",title),...items);
}
export async function planDialog(ctx,api,id,files=[],test=false,chosen=null,skip=null){
  const {check,button,openPanel,form}=ctx,guard=ctx.panels.guard();
  const [inventory,catalog,project,team]=await Promise.all([ctx.inventory(),ctx.request(api.catalog(id)),files.length?null:api.list(id),
    test&&api.teams&&api.teamId()===id?api.teams.load(id):null]);
  if(!guard())return;
  const inputs=files.length?null:picker(project.items);
  const fileList=()=>inputs?inputs.selected():files;
  const targets=[];
  const live=group("flow-items"),templates=group("flow-items");
  for(const row of inventory.rows.filter(r=>!r.member&&(!r.work?.space||r.work.space===id)&&!r.unassigned&&r.state==="running"&&r.box?.id&&r.box.id!==skip)){
    if(row.viewer&&!row.work?.vm?.desktop_tools)continue;
    const option=checkField(api.name(row),row.id===chosen?.id);
    option.label.append(element("small",short(row.box.id)+" · "+(row.viewer?"仅桌面":"支持命令")));
    live.append(option.label);
    targets.push({option,viewer:row.viewer,keywords:[row.work?.vm?.title,row.work?.vm?.image_version,row.box.id],snapshot:row.viewer&&row.mode==="temporary"&&row.work?.vm?.can_snapshot,
      target:{kind:"sandbox",sandbox_id:ctx.uuid(row.box.id)}});
  }
  for(const env of catalog.environments.filter(e=>e.ready&&catalog.can_create&&!api.home.bound)){
    const viewer=env.qemu&&!env.managed;
    const option=checkField(names(ctx,env));
    option.label.append(element("small",viewer?"仅桌面":"支持命令"));
    templates.append(option.label);
    targets.push({option,viewer,keywords:[env.title,env.name,env.version_id,env.os],snapshot:viewer&&env.can_snapshot,web:env.desktop_web,
      target:{kind:"template",environment:env.name,desktop:!!env.qemu}});
  }
  const title=field("任务名称",test?"兼容性测试":"分发文件","text",{maxLength:96});
  const pick=select("目标来源",[...(live.children.length?[["sandbox","已有沙箱"]]:[]),...(templates.children.length?[["template","从模板新建"]]:[])]);
  if(test&&templates.children.length&&!chosen)pick.input.value="template";
  const search=field("筛选环境","","search",{required:false,placeholder:"Windows 7、Office 或名称"});
  const matchCount=element("small");matchCount.setAttribute("role","status");
  const groupBox=group("flow-stack",group("flow-pair",pick.label,search.label),live,templates,matchCount);
  const picked=group("flow-picked");
  const selected=()=>targets.filter(t=>t.option.input.checked);
  const selectAll=button("全选筛选结果",()=>toggle(true)),clear=button("清空选择",()=>toggle(false));
  function toggle(value){
    for(const t of targets)if(!value||(!t.option.label.hidden&&t.target.kind===pick.input.value))t.option.input.checked=value;
    update();
  }
  const destination=help(field("目标目录","","text",{required:false,placeholder:"留空使用各环境默认目录"}),"默认写入项目目录或 Windows 公共桌面。现有同名文件不会被覆盖。");
  if(chosen?.mode==="volume")destination.input.value="volumes/project";
  const network=select("新环境联网方式",[["offline","离线"],...(catalog.can_network?[["allowlist","默认白名单"]]:[]),...(catalog.can_network&&catalog.can_public!==false?[["public","开放公网"]]:[])]);
  const ttl=field("新环境有效时间（分钟）","60","number",{min:2,max:1440});
  const count=field("并行数量","","number",{min:1,required:false,placeholder:"自动 · 按实时资源排队"});
  const snapshot=checkField("分发后保存原生快照");
  const frame=checkField("提交人工结论时保存桌面截图到项目（成员可见）");
  const mode=select("运行方式",Object.entries(modes).filter(([m])=>m!=="deliver"));
  const modeHelp=element("small");
  const executable=help(field("程序","","text",{required:false,placeholder:"例如 python3"}),"只在支持命令的环境运行。不要在参数中填写凭据。");
  const argumentsField=many("程序参数（每行一个）","-m\npytest\n-q");
  const timeout=field("执行超时（秒）","300","number",{min:1,max:86400});
  const command=group("flow-stack",executable.label,argumentsField.label,timeout.label);
  const outputs=many("收集输出（每行一个文件）","例如 project/result.log。Windows 仅桌面环境填写公共桌面的完整文件名。");
  const release=checkField("成功后释放新建的测试环境",true);
  const hold=help(field("失败后保留现场（分钟）","15","number",{min:0,max:1440}),"保留到设置时间或实例到期，以较早者为准。已有沙箱始终由你管理。");
  const summaryRow=element("p",null,"flow-info");summaryRow.setAttribute("role","status");
  const dataNode=inputs?inputs.node:group("flow-selection",...files.map(f=>element("span",f.path+" · "+formatSize(f.size))));
  const submitAction=select("提交方式",[["run","保存计划并立即运行"],["save","只保存测试计划"]]);
  const testers=(team?.members||[]).filter(m=>m.id!==api.home.actor&&team.roles?.[m.role]?.process_tests&&!m.label.startsWith("API ·"));
  const owner=select("测试负责人",[["","我自己 · 提交后立即运行"],...testers.map(m=>[m.id,m.label+" · "+api.teams.role(m.role)])]);
  owner.input.required=false;
  const waiting=element("small","交给同事的任务领取后才启动。对方需要具备目标镜像和网络权限，资源计入对方及项目配额。");
  const handoff=group("flow-stack",owner.label,waiting);
  const advanced=element("details",null,"flow-attachments");
  advanced.append(element("summary","更多分发设置"),group("flow-stack",title.label,destination.label,count.label));
  const fields=[section("输入文件 · "+api.title(id),dataNode),
    section("目标环境",groupBox,group("actions",selectAll,clear),picked),
    group("flow-pair",network.label,ttl.label),snapshot.label,advanced];
  if(test){fields.unshift(title);advanced.querySelector(".flow-stack").prepend(destination.label)}
  if(test)fields.push(section("测试与回收",mode.label,modeHelp,command,outputs.label,frame.label,release.label,hold.label,submitAction.label,handoff));
  fields.push(summaryRow);
  const keys=new Map();
  const stable=k=>{if(!keys.has(k))keys.set(k,ctx.key());return keys.get(k)};
  const content=form(fields,test?"提交计划":"开始分发",async()=>{
    const rows=selected(),inputs=fileList().map(f=>f.id);
    check(rows.length>0,"请至少选择一个目标环境。");
    check(inputs.length||test&&mode.input.value!=="verify","请先选择文件。");
    if(rows.some(r=>r.viewer)&&destination.input.value.trim())throw new Error("仅桌面 Windows 自动使用公共桌面，请留空目标目录。");
    const argv=command.hidden||!test?[]:[executable.input.value.trim(),...argumentsField.values()];
    if(argv.length){check(argv[0],"请填写要运行的程序。");check(!rows.some(t=>t.viewer),"仅桌面环境不支持自动执行。请选择人工测试或文件校验。")}
    const targets=rows.map(t=>t.target.kind==="sandbox"?t.target:{...t.target,network:network.input.value});
    const plan={name:title.input.value.trim(),targets,inputs,mode:test?mode.input.value:"deliver",argv,
      outputs:test?outputs.values():[],destination:destination.input.value.trim(),timeout_seconds:Number(timeout.input.value),
      snapshot:!snapshot.input.disabled&&snapshot.input.checked,ttl_seconds:Number(ttl.input.value)*60,
      parallelism:count.input.value?Number(count.input.value):null,release_success:test&&release.input.checked,
      hold_failure_seconds:test?Number(hold.input.value)*60:0};
    if(plan.outputs.includes("@screen.png"))throw new Error("保存画面请勾选专门的截图选项。");
    if(test&&frame.input.checked&&!frame.label.hidden)plan.outputs.push("@screen.png");
    const fingerprint=JSON.stringify(plan);
    if(test){
      const saved=await api.call(id,"test_plan_create",{plan},stable(fingerprint));
      if(submitAction.input.value==="save"){await api.finish("测试计划已保存。",id,api.route());return}
      if(!handoff.hidden&&owner.input.value){
        const to=ctx.uuid(owner.input.value);
        const receipt=await api.call(id,"test_submit",{plan_id:saved.plan_id,assignee:to},stable("submit"+to+fingerprint));
        check(receipt.awaiting&&receipt.assignee===to,"未确认任务负责人，请刷新。");
        await api.finish("已提交给 "+owner.input.selectedOptions[0].text+"，等待领取。",id,api.route());return;
      }
      await api.call(id,"test_run",{plan_id:saved.plan_id},stable("run"+fingerprint));
    }else await api.call(id,"storage_distribute",{plan},stable(fingerprint));
    await api.finish("已提交 "+targets.length+" 个目标。离开页面后仍会继续处理。",id,api.route());
  });
  function update(){
    const rows=selected(),win=rows.some(t=>t.viewer),newVm=rows.some(t=>t.target.kind==="template");
    for(const t of targets)t.option.label.hidden=!matchesEnvironment(search.input.value,t.option.label.textContent,...t.keywords);
    const shown=targets.filter(t=>t.target.kind===pick.input.value&&!t.option.label.hidden);
    matchCount.textContent=shown.length?"可选 "+shown.length+" 个环境":"没有符合条件的环境，请调整筛选或目标来源。";
    clear.hidden=!rows.length;
    selectAll.hidden=!shown.length;
    const hidden=rows.filter(t=>!shown.includes(t));
    picked.hidden=!hidden.length;
    picked.replaceChildren(element("small","其他已选目标"),...hidden.map(t=>{
      const title=t.option.label.querySelector("span").textContent;
      const remove=button(title+" ×",()=>{t.option.input.checked=false;update();search.input.focus()},"flow-chip");
      remove.setAttribute("aria-label","移除 "+title);
      return remove;
    }));
    live.hidden=pick.input.value!=="sandbox";templates.hidden=!live.hidden;
    network.label.hidden=ttl.label.hidden=release.label.hidden=!newVm;
    handoff.hidden=!testers.length||submitAction.input.value!=="run"||rows.some(t=>t.target.kind!=="template")||!["manual","verify"].includes(mode.input.value);
    if(handoff.hidden)owner.input.value="";
    waiting.hidden=!owner.input.value;
    destination.label.hidden=win;
    if(win)destination.input.value="";
    count.label.hidden=rows.length<2;
    if(count.label.hidden)count.input.value="";
    advanced.hidden=test&&win&&count.label.hidden;
    content.querySelector(".form-actions .primary").disabled=!rows.length||(!fileList().length&&(!test||mode.input.value==="verify"));
    snapshot.input.disabled=!rows.length||rows.some(t=>!t.snapshot);
    snapshot.label.hidden=snapshot.input.disabled;
    frame.label.hidden=!rows.length||mode.input.value!=="manual"||rows.some(t=>!t.viewer);
    if(frame.label.hidden)frame.input.checked=false;
    for(const o of mode.input.options)if(["command","handoff"].includes(o.value))o.disabled=win;
    command.hidden=!["command","handoff"].includes(mode.input.value);
    executable.input.required=!command.hidden&&test;
    modeHelp.textContent=win?"仅桌面 Windows 支持人工测试或文件校验，无法自动执行程序。":
      mode.input.value==="verify"?"校验文件交付，不启动程序。":mode.input.value==="manual"?"在任务详情打开环境并提交人工结论。":"每个环境独立执行，收集退出码、日志和指定文件。";
    summaryRow.textContent="已选 "+fileList().length+" 个文件 · "+rows.length+" 个环境"+(newVm?" · 新环境将占用配额":"")+
      (rows.some(t=>t.target.kind==="sandbox")?" · 已有沙箱不自动回收":"");
  }
  // A text field fires change on blur, before the click on a removable
  // target. Replacing that button here would swallow the first click.
  content.onchange=e=>{if(e.target.matches("select,input[type=checkbox]"))update()};
  search.input.oninput=update;update();
  content.classList.add("plan-form");
  search.input.addEventListener("keydown",event=>{if(event.key==="Enter")event.preventDefault()});
  content.addEventListener("invalid",e=>{const detail=e.target.closest("details");if(detail)detail.open=true},true);
  openPanel(test?"创建测试任务":"发送到沙箱",content);
}

async function reportDialog(ctx,api,id,run,all){
  const {button,openPanel,form,confirmAction,panels,notice}=ctx;
  const guard=panels.guard();
  const [report,inventory,catalog]=await Promise.all([api.call(id,"test_results",{run}),ctx.inventory(),ctx.request(api.catalog(id))]);
  if(!guard())return;
  const index=new Map(catalog.environments.map(t=>[t.name,t]));
  const files=new Map(all.items.map(f=>[f.id,f]));
  const can=api.allowed(id)&&report.mine&&api.home.execute;
  const tasks=report.steps;
  const counts=tasks.reduce((n,t)=>(n[t.state]=(n[t.state]||0)+1,n),{});
  const status=group("flow-note",element("strong",modes[report.mode]),element("span",summary(counts)));
  const chips=group("flow-selection",...report.inputs.map(f=>element("span",f.path+" · "+f.sha256.slice(0,10))));
  async function decide(target,decision,note=""){
    await api.call(id,"test_decide",{run,step:target?.id||null,decision,note});
    await panels.close();await ctx.refresh();notice("操作已提交，请在任务状态中核对结果。");
  }
  function human(t){
    const result=select("测试结论",[["pass","通过"],["fail","失败"]]);
    const note=field("备注","","text",{required:false,maxLength:600});
    openPanel("提交人工测试结果",element("p",t.name+" · "+short(t.sandbox_id)),
      report.output_paths?.includes("@screen.png")?element("p","提交时将截取当前画面，项目成员可见。请先隐藏敏感信息。","flow-info"):null,
      form([result,note],"确认提交",()=>decide(t,result.input.value,note.input.value)));
  }
  const rows=tasks.map(t=>{
    const controls=group("actions");
    const role=inventory.rows.find(r=>r.box?.id===t.sandbox_id&&r.state==="running");
    if(role&&report.mine){
      controls.append(button(role.desktop?"接管桌面":"进入沙箱",async()=>{
        await panels.close();ctx.go(role.id,role.desktop?"desktop":"terminal");
      }));
    }
    if((can&&(!report.assignee||report.assignee===api.home.actor)||report.delegate)&&t.state==="manual")controls.append(button("提交结论",()=>human(t),"primary"));
    if(can&&["held","manual"].includes(t.state)&&t.snapshot&&role)controls.append(button("恢复初始快照",async()=>{
      if(await confirmAction("恢复会丢失初始快照之后的文件和运行状态。恢复后进入人工测试。","确认恢复"))await decide(t,"restore");
    }));
    if(can&&t.state==="held"){
      if(t.collection_error)controls.append(button("重新收集",()=>decide(t,"retry")));
      controls.append(button(t.target.kind==="template"?"释放现场":"结束保留",async()=>{
        if(await confirmAction("保留时间将提前结束，新建的测试环境会被清理。已有沙箱继续运行。","确认结束"))await decide(t,"release");
      }));
    }
    for(const output of t.outputs){
      const f=files.get(output);
      if(f)controls.append(button("下载 "+leaf(f.path),()=>api.download(f)));
      else controls.append(element("small","输出已移除"));
    }
    const env=index.get(t.environment||t.target.environment);
    const name=env?names(ctx,env):t.name;
    const elapsed=t.started_at?Math.max(0,Math.floor(((t.finished_at||Date.now())-t.started_at)/1000))+" 秒":"—";
    const waited=t.waiting&&t.changed_at?Math.max(0,Math.floor((Date.now()-t.changed_at)/1000)):0;
    const why=[t.waiting?reason(t.waiting):null,waited?"当前阶段已用 "+Math.floor(waited/60)+" 分 "+waited%60+" 秒":null,
      t.waiting&&t.sandbox_expires_at?"实例到期 "+date(t.sandbox_expires_at):null,reason(t.reason),t.note,t.exit_code!=null?"退出码 "+t.exit_code:null,t.release_at&&!terminal(t.state)?"保留至 "+date(t.release_at):null,t.reclaimed?"已核实回收":null].filter(Boolean).join(" · ");
    if(t.delivered.length){
      controls.append(button("收件清单",()=>openPanel("实际送达文件",element("p",name),
        ...t.delivered.map(file=>group("box wb-title",element("strong",file.name),element("small",formatSize(file.bytes)),
          ctx.copyButton("复制实际文件名",leaf(file.name)),ctx.copyButton("复制 SHA-256",file.sha256))))));
    }
    return [group("wb-title",element("strong",name),element("small",t.sandbox_id?short(t.sandbox_id):"待分配")),
      group("wb-title",stateLabel(t.state),element("small",why)),elapsed,controls];
  });
  const tools=group("actions",button("下载报告",()=>downloadBlob(new Blob([JSON.stringify(report,null,2)],{type:"application/json"}),"test-"+run+".json")),ctx.copyButton("复制任务 ID",run));
  if(api.teams)tools.append(ctx.copyButton("复制任务链接",api.teams.linkTo(api.route(),id,run)));
  if((can||report.delegate)&&report.failed)tools.append(button("仅重试失败项",async()=>{
    if(!await confirmAction("重新提交 "+report.failed+" 个已失败的目标，已通过的环境保持不变。","提交重试"))return;
    await api.call(id,"test_retry_failed",{run});await api.finish("已提交失败项。",id,api.route());
  }));
  if(can&&!report.terminal)tools.append(button("取消未完成项",async()=>{
    if(await confirmAction("将取消未完成的任务并释放任务新建的临时环境。","取消任务"))await decide(null,"cancel");
  },"danger"));
  const prior=all.runs.filter(r=>r.id!==run&&(r.plan_id===report.plan_id||r.name===report.name));
  if(prior.length){
    const choose=select("对比任务",prior.map(r=>[r.id,r.name+" · "+date(r.created_at)]));
    tools.append(choose.label,button("对比结果",async()=>{
      const r=await api.call(id,"test_results",{run,compare:choose.input.value});
      openPanel("对比测试结果",table(["测试目标","上次状态","本次状态","变化"],r.diff.map(d=>{
        const target=d.target.environment;
        return [target?names(ctx,index.get(target)):short(d.target.sandbox_id),states[d.previous]||"未运行",states[d.current],d.changed?"有变化":"相同"];
      })));
    }));
  }
  const reload=button("刷新进度",async()=>{
    const data=await api.list(id);
    await panels.back();await reportDialog(ctx,api,id,run,data);
  });
  openPanel(report.name,group("section-title",status,reload),chips,table(["目标环境","状态","耗时","操作"],rows),tools);
}

export async function runIndex(ctx,api){
  const id=api.space(),d=await api.list(id),can=api.allowed(id)&&api.home.execute;
  const {button,openPanel}=ctx;
  const jobs=group("flow-runs");
  const controls=group("actions",link("管理文件","files"));
  if(can)controls.append(button("发送到沙箱",()=>api.choose(id,[])),button("创建测试任务",()=>api.choose(id,[],true),"primary"));
  const team=api.teams&&api.teamId()?await api.teams.load(id):null;
  const review=r=>!r.terminal&&(r.assignee===api.home.actor&&!r.accepted||(r.assignee?r.assignee===api.home.actor:r.mine)&&!!(r.counts.manual||r.counts.held));
  const owner=r=>team?.members?.find(m=>m.id===r.assignee)?.label;
  const running=r=>!r.terminal&&!review(r);
  const info=d.runs.length?d.runs.filter(review).length+" 项待处理 · "+d.runs.filter(running).length+" 项进行中":"选择项目中的文件，分发到已有沙箱或新建的测试环境。";
  const summaryBox=group("section-title flow-head",group("wb-title",element("h2","任务记录"),element("small",info)),controls);
  const view=api.viewState("runs");
  const object=location.hash.split("/");
  if(object[1]===id&&object[2]){
    ctx.check(d.runs.some(t=>t.id===object[2]),"找不到这个任务或没有项目权限。");
    view.query=object[2];view.tab="all";
  }
  const search=finder("搜索分发与测试","任务名称、类型或 ID",view.query);
  const options=[["all","全部",()=>true],["review","待处理",review],["active","进行中",running],
    ["failed","有失败",r=>!!r.counts.failed],["done","已完成",r=>r.terminal]];
  const tabs=filters(ctx,"按任务状态筛选",options.map(([id,label,test])=>[id,label,id==="all"?null:d.runs.filter(test).length]),
    view.tab,tab=>{view.tab=tab;draw()});
  const body=group("task-results");
  if(d.runs.some(r=>!r.terminal))jobs.dataset.pending="true";
  function task(r){
    const progress=element("progress");progress.max=r.total;
    progress.value=Object.entries(r.counts).filter(([s])=>terminal(s)).reduce((n,[,c])=>n+c,0);
    progress.setAttribute("aria-label",r.name+" 完成进度");
    const detail=()=>reportDialog(ctx,api,id,r.id,d);
    const pending=review(r);
    const [label,tone]=r.awaiting||(!r.terminal&&r.assignee&&!r.accepted)?["待领取","waiting"]:pending?[r.counts.manual?"待确认":"保留现场","waiting"]:!r.terminal?["进行中","working"]:
      r.counts.failed?["有失败","bad"]:r.counts.cancelled?["已取消",""]:r.counts.delivered?["已送达","good"]:["已通过","good"];
    progress.dataset.tone=tone;
    const action=r.awaiting?"查看任务":pending&&can?"处理任务":"查看报告";
    const state=r.counts.failed?button(label,detail,"badge "+tone):element("span",label,"badge "+tone);
    let cell=state;
    if(r.counts.failed){
      const msg=(r.counts.failed>1?r.counts.failed+" 项失败，其中一项 · ":"")+(reason(r.failure_reason)||"点开报告查看失败的目标和执行结果。");
      const tip=element("span",msg,"task-reason");
      tip.id="reason-"+crypto.randomUUID();tip.setAttribute("role","tooltip");
      state.setAttribute("aria-describedby",tip.id);
      cell=group("failure-badge",state,tip);
      state.onkeydown=e=>{if(e.key==="Escape")tip.hidden=true};
      cell.onmouseenter=state.onfocus=()=>{tip.hidden=false};
    }
    const ops=group("actions",button(action,detail,pending&&can?"terminal-action":""));
    if(team&&can){
      if(r.terminal&&team.abilities.share_files)ops.append(button("共享",()=>api.teams.offer("report",r.id,r.name,1,id),"team-share"));
      if(!r.terminal&&(team.manage||r.mine||r.assignee===api.home.actor))
        ops.append(button(r.assignee?"转交":"指派",()=>api.teams.assign(id,r),"team-share"));
      if(!r.terminal&&team.abilities.process_tests&&(r.awaiting||r.mode==="manual"||r.mode==="handoff")&&(!r.assignee||r.assignee===api.home.actor&&!r.accepted))
        ops.append(button("领取",()=>api.teams.claim(id,r),"terminal-action"));
    }
    return [group("wb-title",button(r.name,detail,"wb-link"),element("small",modes[r.mode]+" · "+short(r.id)),
      team?element("small",r.assignee?(r.accepted?"已领取 · ":"待领取 · ")+(owner(r)||short(r.assignee)):r.terminal?"已结束":"尚未指派"):null),
      cell,
      group("wb-title",group("run-progress",progress,element("span",progress.value+" / "+r.total)),element("small",summary(r.counts))),
      date(r.created_at),ops];
  }
  function draw(){
    const test=options.find(row=>row[0]===view.tab)?.[2]||options[0][2];
    const visible=d.runs.filter(r=>test(r)&&matchesEnvironment(view.query,r.name,modes[r.mode],r.id,owner(r)));
    // Surface human decisions first, preserving the server's chronological order within each group.
    const priority=r=>review(r)?0:r.terminal?2:1;
    visible.sort((a,b)=>priority(a)-priority(b));
    const tableNode=table(["任务","状态","目标进度","提交时间","操作"],visible.map(task),
      d.runs.length?"没有符合条件的任务。":"还没有分发或测试记录。");
    if(!visible.length&&d.runs.length)tableNode.append(button("清除筛选",()=>{
      search.input.value=view.query="";tabs.apply("all");view.tab="all";draw();
    },"wb-link"));
    body.replaceChildren(tableNode);
  }
  search.input.oninput=()=>{view.query=search.input.value;draw()};
  if(d.runs.length||view.query||view.tab!=="all")jobs.append(group("sandbox-toolbar",tabs.node,search.label));
  jobs.append(body);draw();
  const plans=group("flow-stack",element("h2","我的测试计划"));
  const ci=plan=>{
    const name=field("流水线名称","","text",{placeholder:"例如，每日构建"});
    const hours=field("有效期（小时）","168","number",{min:1,max:8760});
    const key=ctx.key();
    openPanel("授权 CI · "+plan.name,element("p","此令牌可以上传输入、运行这一份已审核计划和读取自己提交的结果。新环境只能离线运行，成功后自动回收。请核实命令和输入来源。"),
      element("pre",JSON.stringify(plan.plan,null,2)),ctx.form([name,hours],"签发专用令牌",async()=>{
        const receipt=await api.call(id,"integration_issue",{plan_id:plan.id,name:name.input.value.trim(),hours:hours.input.valueAsNumber},key);
        const secret=field("CI 令牌（仅显示一次）",receipt.token,"password",{readOnly:true});
        ctx.panels.replace("配置流水线",element("p","把令牌保存到流水线的 GOLDENHOOP_API_TOKEN 密钥中。请勿写入代码、命令参数或聊天。"),secret.label,
          group("actions",ctx.copyButton("复制 CI 令牌",receipt.token),ctx.copyButton("复制项目 ID",id),ctx.copyButton("复制计划 ID",plan.id)),
          element("code","GOLDENHOOP_ENDPOINT="+ctx.root.href),
          element("pre","goldenhoop workflow run "+id+" "+plan.id+' --key "$BUILD_ID" --wait-seconds 1800'),
          button("已保存，关闭",async()=>api.finish("已签发专用令牌，可随时撤销。",id,api.route())));
      }));
  };
  for(const p of d.plans){
    const go=()=>{
      const files=picker(d.items,p.plan.inputs);
      const inputs=group("flow-stack",element("p","保留原计划目标和执行方式。可在下方替换输入文件。"),files.node);
      const key=ctx.key();
      openPanel("运行计划 · "+p.name,
        element("small",modes[p.plan.mode]+" · "+p.plan.targets.length+" 个环境"),
        p.plan.argv.length?element("pre",JSON.stringify(p.plan.argv)):null,
        ctx.form([inputs],"运行测试",async()=>{
          await api.call(id,"test_run",{plan_id:p.id,inputs:files.selected().map(f=>f.id)},key);
          await api.finish("已提交测试。",id,api.route());
        }));
    };
    plans.append(group("box row",group("wb-title",element("strong",p.name),element("small",modes[p.plan.mode]+" · "+p.plan.targets.length+" 个环境 · "+date(p.created_at))),
      group("actions",ctx.copyButton("复制计划 ID",p.id),
      ctx.admin()&&!api.project.personal&&p.plan.release_success&&["command","verify"].includes(p.plan.mode)&&p.plan.targets.every(t=>t.kind==="template"&&t.network==="offline")?button("接入 CI",()=>ci(p)):null,
      can?button("运行计划",go):null)));
  }
  if(d.integrations?.length)plans.append(element("h2","流水线授权"),...d.integrations.map(g=>group("box row",element("strong",g.name),
    element("small","计划 "+short(g.plan_id)+" · 到期 "+date(g.expires_at)),button("撤销",async()=>{
      if(!await ctx.confirmAction("撤销后该流水线将无法继续提交或读取任务，未完成项将停止。","撤销授权"))return;
      await api.call(id,"integration_revoke",{integration:g.id});await api.finish("已撤销流水线授权。",id,api.route());
    },"danger"))));
  return [summaryBox,jobs,...(d.plans.length?[plans]:[])];
}
