import {diskRow} from "./disks.js";
import { element, field, group, select, table, identifier, short, date } from "./ui.js";

const phases = {attention:"需要处理",scheduled:"等待执行",running:"执行中",awaiting_approval:"等待审批",succeeded:"已完成",
  failed:"执行失败",cancelling:"正在取消",cancelled:"已取消",expired:"工作区已关闭",revoked:"授权已失效"};
const reasons = {preempted:"为同一提交者的高优先级任务让出资源。请确认之前的操作再重试。",dispatch_rejected:"执行环境拒绝了任务，请检查状态和剩余配额。",sandbox_closed:"原沙箱已到期或被回收。",
  grant_revoked:"创建任务的密钥已撤销或到期。",execution_failed:"请查看本次执行的输出和退出码。"};
const time = ms => ms < 1000 ? ms+" ms" : (ms/1000).toFixed(1)+" 秒";
const path = j => "v1/sandboxes/"+j.sandbox_id+"/jobs/"+j.id;
function status(j) {
  return element("span",phases[j.phase] || "状态未知","badge "+(["running","cancelling"].includes(j.phase)?"waiting in-progress":j.phase==="scheduled"?"waiting":
    ["expired","failed","revoked","attention"].includes(j.phase)?"bad":j.phase==="succeeded"?"good":""));
}

export function jobBoard({request,post,button,form,panels,complete,confirmAction,streamEvents,notice,refresh,createSandbox,key,variableFields,capabilities,targets,shared,background,feed,inspectDisk}) {
  let filter="all", term="", pageCursor="",section="all";
  const global=()=>capabilities()?.global_access!==false;
  const execute=()=>{
    const grant=capabilities();
    if(!grant||grant.administrator)return true;
    if(Array.isArray(grant.permissions))return grant.permissions.includes("execute");
    // Older discovery responses include actions only. Respect an explicit
    // job decision before considering their general execution capability.
    const action=id=>grant.actions?.find(a=>a.id===id);
    return (action("job_submit")||action("sandbox_exec"))?.authorized===true;
  };
  const manage=()=>capabilities()?.administrator!==false;
  const initial=()=>{filter="all";term="";pageCursor="";section="all"};
  const eligible=async()=>shared()?(await targets()).filter(r=>r.state==="running"&&r.box).map(r=>({...r.box,display:r.name})):
    (await request("v1/sandbox-overview")).items.filter(b=>b.state==="running");
  async function control(j,action){
    const title={approve:"批准执行",cancel:"取消任务",retry:"重试任务"}[action];
    const parent=panels.current();
    if(!await confirmAction(title+"「"+j.title+"」？",title))return;
    const result=await post(path(j),{action,expected_revision:j.revision});
    await complete(j.title+" · "+phases[result.phase],parent);
  }
  function inspect(j){
    const output=async a=>{
      const pre=element("pre","","terminal");
      const controller=new AbortController();
      const download=button("导出日志",()=>{
        const link=element("a");
        link.href=URL.createObjectURL(new Blob([pre.textContent],{type:"text/plain;charset=utf-8"}));
        link.download="execution-"+a.execution_id+".log";
        link.click();setTimeout(()=>URL.revokeObjectURL(link.href),15000);
        notice("已导出当前日志");
      });
      panels.open("执行输出 · "+short(a.execution_id),group("actions",download),pre);
      panels.onClose(()=>controller.abort());
      const execution=await request("v1/executions/"+a.execution_id);
      if(execution.sandbox_id!==j.sandbox_id)throw new Error("执行与工作区不匹配。");
      await streamEvents(a.execution_id,pre,controller.signal);
    };
    const operations=group("actions",button("导出时间轴",()=>{
      const link=element("a");
      link.href=URL.createObjectURL(new Blob([JSON.stringify(j,null,2)],{type:"application/json"}));
      link.download="job-"+j.id+".json";
      link.click();
      setTimeout(()=>URL.revokeObjectURL(link.href),10000);
      notice("已导出执行记录");
    }),button("查看命令",async()=>{
      const active=panels.guard();
      const spec=await request(path(j));
      if(!active())return;
      panels.open("核对命令",element("small","以下内容由提交者提供。请核对目标、命令和频率后再批准。"),
        element("p","目标 "+j.sandbox_id+" · 共 "+j.runs+" 次"),element("pre",JSON.stringify(spec,null,2)),
        ...(j.phase==="awaiting_approval"&&manage()?[button("批准执行",()=>control(j,"approve"),"primary")]:[]));
    }));
    if(execute()&&["scheduled","running","awaiting_approval"].includes(j.phase))
      operations.append(button("取消任务",()=>control(j,"cancel"),"danger"));
    if(execute()&&["failed","cancelled"].includes(j.phase))operations.append(button("重试任务",()=>control(j,"retry"),"primary"));
    panels.open("任务 · "+j.title,group("row",status(j),element("span",j.project+" · "+j.agent)),
      element("p","运行实例 "+j.sandbox_id+(j.batch_id?" · 批次 "+j.batch_id:"")),element("small","创建于 "+date(j.created_at)+" · "+(j.interval_seconds?"每次完成后间隔 "+j.interval_seconds+" 秒":"单次执行")),
      ...(j.reason?[element("p",reasons[j.reason]||"任务未完成。","failure-reason")]:[]),
      operations,element("h3","执行记录"),table(["执行","排队 / 运行","状态","退出码","操作"],[...j.attempts].reverse().map(a=>[
        group("box-name",identifier(a.execution_id),element("small",date(a.submitted_at))),group("box-name",
        element("span",a.started_at?time(Math.max(0,Date.parse(a.started_at)-Date.parse(a.submitted_at))):"—"),
        element("small",a.started_at && a.finished_at?time(Math.max(0,Date.parse(a.finished_at)-Date.parse(a.started_at))):"—")),({pending:"排队中",running:"执行中",succeeded:"已完成",failed:"执行失败",cancelled:"已取消",timed_out:"超时"})[a.state]||"待确认",
        String(a.exit_code??"—"),button("查看输出",()=>output(a))]),"尚未开始执行。"));
  }

  async function submit(selected,batch=false){
    const active=panels.guard();
    const boxes=selected?[selected]:await eligible();
    if(!active())return;
    if(!boxes.length){
      panels.open("新建任务",element("p","先创建一个沙箱。任务会在所选沙箱中运行，沿用它的文件和网络权限。"),
        button("创建沙箱",createSandbox,"primary"));return;
    }
    const describe=b=>(b.display||b.metadata?.display_name||short(b.id))+" · "+(b.display?short(b.id):b.desktop?"图形桌面":b.profile)+" · 到期 "+date(b.expires_at);
    const target=select("运行位置",boxes.map(b=>[b.id,describe(b)]));
    const checks=boxes.map(b=>{
      const pick=field("","","checkbox",{required:false,name:"job_target",value:b.id});
      pick.label.className="wb-switch";pick.label.append(element("span",describe(b)));
      return pick;
    });
    const batchList=group("job-targets",element("strong","选择运行实例"),element("small","在每个选中的沙箱上独立提交一次计划。每个目标都会检查可用资源。"),...checks.map(c=>c.label));
    const chosen=()=>batch?checks.filter(v=>v.input.checked).map(v=>v.input.value):[target.input.value];
    const title=field("任务名称","","text",{placeholder:"例如：运行单元测试",maxLength:50});
    const project=field("项目","默认项目","text",{maxLength:48});
    const agent=field("执行者标签","控制台","text",{maxLength:48});
    const command=field("执行命令","","text",{placeholder:"例如：python -m pytest",maxLength:4096});
    const when=field("开始时间（本地时间，留空立即执行）","","datetime-local",{required:false});
    const frequency=select("重复间隔",[["0","只执行一次"],["60","1 分钟"],["300","5 分钟"],["3600","1 小时"],["86400","1 天"]]);
    const runs=field("总次数","2","number",{min:2,max:100});
    const priority=select("优先级",[["3","普通"],["8","优先"],["0","后台"]]);
    const preempt=select("高优先级任务到达时",[["keep","让本任务继续执行"],["yield","允许同一提交者取消本任务"]]);
    const gate=select("开始条件",[["direct","按计划执行"],["review","等待管理员批准"]]);
    runs.label.hidden=true;
    frequency.input.onchange=()=>{runs.label.hidden=frequency.input.value==="0";};
    const hint=element("small","命令由所选沙箱内的 /bin/sh 执行。重复任务在上一次成功后计时。请勿输入密码或令牌。");
    const variables=variableFields(null,{},"仅本任务的变量");
    const cwd=field("工作目录","","text",{required:false,placeholder:"默认使用沙箱工作目录"});
    const seconds=field("命令超时（秒）","600","number",{min:1,max:86400});
    const output=field("输出上限（KiB）","1024","number",{min:1,max:65536});
    const context=element("details",null,"wb-fold");
    context.append(element("summary","工作目录、环境变量与执行限制"),group("wb-stack",
      cwd.label,variables.node,group("resource-fields",seconds.label,output.label),
      element("small","变量会随待审批的命令一起保存，仅用于本任务，不影响已经运行的终端。")));
    let submission=key(), last="";
    const sheet=form([batch?batchList:target,title,group("resource-fields",project.label,agent.label),command,hint,when,
      group("resource-fields",frequency.label,runs.label),group("resource-fields",priority.label,gate.label),preempt,context],"提交任务",async()=>{
        const origin=panels.current();
        const ids=chosen();
        if(!ids.length)throw new Error("请至少选择一个运行实例。");
        const interval=Number(frequency.input.value);
        const spec={title:title.input.value.trim(),project:project.input.value.trim(),agent:agent.input.value.trim(),
          start_at:when.input.value?new Date(when.input.value).toISOString():null,interval_seconds:interval||null,runs:interval?Number(runs.input.value):1,
          command:{argv:["/bin/sh","-lc",command.input.value],cwd:cwd.input.value.trim()||"/workspace",env:variables.value(),timeout_seconds:seconds.input.valueAsNumber,max_output_bytes:output.input.valueAsNumber*1024},approval:gate.input.value==="review",priority:Number(priority.input.value),preemptible:preempt.input.value==="yield"};
        const finish=(spec.start_at?Date.parse(spec.start_at):Date.now())+(spec.runs-1)*interval*1000;
        if(ids.some(id=>finish>=Date.parse(boxes.find(b=>b.id===id).expires_at)))throw new Error("计划超过沙箱有效期，请减少执行次数或使用更长有效期的沙箱。");
        const fingerprint=JSON.stringify([spec,ids]);
        if(last && last!==fingerprint)submission=key();
        last=fingerprint;
        const issue=(id,requestKey)=>{
          const item=boxes.find(b=>b.id===id);
          const cwdForTarget=!cwd.input.value.trim()&&item.metadata?.["goldenhoop.project"]?"/workspace/volumes/project":spec.command.cwd;
          return post("v1/sandboxes/"+id+"/jobs",{...spec,command:{...spec.command,cwd:cwdForTarget}},requestKey);
        };
        if(batch){
          if(!await confirmAction("将在 "+ids.length+" 个沙箱分别提交「"+spec.title+"」。成功项独立执行，失败项可单独重试。","提交批量任务"))return;
          const batchId=submission;
          spec.batch_id=batchId;
          await panels.close();
          const queue=ids.slice();
          let success=0;
          const submitOne=id=>background().run("提交任务 · "+short(id),()=>issue(id,batchId+"-"+id),{retry:()=>submitOne(id),open:inspect});
          const worker=async()=>{while(queue.length){
            try{await submitOne(queue.shift());success++}catch{ /* Failures remain in the operation center. */ }
          }};
          await Promise.all([worker(),worker()]);
          initial();term=batchId;section="batch";
          if(location.hash!=="#jobs")location.hash="jobs";else await refresh();
          notice("批量任务已提交 "+success+" / "+ids.length+" 项。"+(success<ids.length?"请在后台操作中检查失败项。":""),success<ids.length);
          return;
        }
        const result=await issue(target.input.value,submission);
        if(panels.current()!==origin){notice("任务已提交 · "+short(result.id));return;}
        await panels.close();
        initial();
        if(location.hash!=="#jobs")location.hash="jobs";else await refresh();
        notice(result.title+" · "+phases[result.phase]);
      });
    panels.open(batch?"批量执行":"新建任务",sheet);
  }

  async function view(){
    let page;
    if(feed?.()){
      const response=await request("v1/workbench/tasks?limit=50"+(pageCursor?"&after="+encodeURIComponent(pageCursor):""));
      page={items:response.items.map(t=>t.kind==="disk"?diskRow(t):t.job),next_cursor:response.next_cursor};
    }else if(!global()&&shared()){
      const items=[];
      for(const r of await targets()){
        if(!r.box)continue;
        const row=await request("v1/sandboxes/"+r.box.id+"/jobs?limit=50");
        items.push(...row.items.filter(j=>j.sandbox_id===r.box.id));
      }
      page={items};
    }else page=await request("v1/jobs?limit=50"+(pageCursor?"&after="+pageCursor:""));
    const items=page.items.sort((a,b)=>Date.parse(b.updated_at)-Date.parse(a.updated_at));
    const list=group("job-results");
    const input=field("搜索本页",term,"search",{required:false,placeholder:"名称、项目、执行者、沙箱 ID"});
    const state=select("任务状态",[["all","全部状态"],...Object.entries(phases)]);
    state.input.value=filter;
    const sections=group("filter-strip");
    const choose={all:j=>!!j,disk:j=>j.kind==="disk",scheduled:j=>j.kind!=="disk"&&(!!j.interval_seconds||j.phase==="scheduled"),batch:j=>!!j.batch_id,review:j=>j.phase==="awaiting_approval"};
    let found=[];
    function render(){
      for(const option of sections.children)option.setAttribute("aria-pressed",String(option.dataset.mode===section));
      found=items.filter(j=>choose[section](j)&&(filter==="all"||j.phase===filter) && [j.title,j.project,j.agent,j.sandbox_id,j.id,j.batch_id||""].join(" ").toLowerCase().includes(term.toLowerCase()));
      list.replaceChildren(table(["任务 / 项目","执行者或节点","状态","进度","下次执行","累计运行","操作"],found.map(j=>[
        group("box-name",element("strong",j.title),element("small",j.project+" · "+short(j.sandbox_id)+(j.batch_id?" · 批次 "+short(j.batch_id):""))),
        j.agent,status(j),j.kind==="disk"?j.stage:j.completed+" / "+j.runs,j.next_at && j.phase==="scheduled"?date(j.next_at):"—",j.kind==="disk"&&!j.disk.completed_at?"—":time(j.elapsed_ms),
        button("查看任务",()=>j.kind==="disk"?inspectDisk(j):inspect(j))
      ]),items.length?"没有匹配的任务。":execute()?"还没有任务。新建任务后，即使关闭网页，服务端也会按计划运行。":"当前授权范围内还没有任务。"));
    }
    for(const [mode,title] of [["all","全部"],["scheduled","定时与重复"],["batch","批量"],["review","待审批"],...(feed?.()?[["disk","系统盘"]]:[])]){
      const item=button(title+" "+items.filter(choose[mode]).length,()=>{section=mode;filter=state.input.value="all";input.input.value=term="";render()},"filter-item");
      item.dataset.mode=mode;sections.append(item);
    }
    input.input.oninput=()=>{term=input.input.value;render();};
    state.input.onchange=()=>{filter=state.input.value;render();};
    render();
    const totals=group("box job-summary",...[["等待审批",items.filter(j=>j.phase==="awaiting_approval").length],
      ["执行中",items.filter(j=>j.phase==="running").length],["已完成",items.filter(j=>j.phase==="succeeded").length],
      ["累计执行时间",time(items.reduce((sum,j)=>sum+j.elapsed_ms,0))]].map(([name,value])=>group("fact",element("small",name),element("strong",String(value)))));
    totals.dataset.live="true";
    const exportResults=button("导出本页结果",()=>{
      const records=found.map(({id,kind,sandbox_id,batch_id,title,phase,completed,runs,attempts,disk})=>({id,kind:kind||"command",sandbox_id:disk?undefined:sandbox_id,workspace_id:disk?.project,stage:disk?.phase,batch_id,title,phase,completed,runs,attempts}));
      const link=element("a");
      link.href=URL.createObjectURL(new Blob([JSON.stringify(records,null,2)],{type:"application/json"}));
      link.download="goldenhoop-jobs.json";link.click();setTimeout(()=>URL.revokeObjectURL(link.href),10000);
      notice("已导出 "+records.length+" 个任务的状态和执行结果。");
    });
    const actions=group("section-title",element("small","按页统计。关闭页面后，已提交的任务仍会执行。"),group("actions",exportResults,
      execute()?button("批量执行",()=>submit(null,true)):null,execute()?button("＋ 新建任务",()=>submit(),"primary"):null));
    const pages=group("actions");
    if(pageCursor)pages.append(button("返回首页",()=>{pageCursor="";return refresh();}));
    if(page.next_cursor)pages.append(button("下一页",()=>{pageCursor=page.next_cursor;return refresh();}));
    return [actions,totals,sections,group("box job-filter",input.label,state.label),list,pages];
  }
  return {submit,view,inspect,reset:initial};
}
