// The workbench joins durable sandbox identities with currently allocated runs.
import {element,group,badge,short,bytes,date,table,field,select,labels} from "./ui.js";
import {icon,tabControl} from "./navigation.js";
import {savedTemplates,publishPreset,connectionPage,connectionFields,networkPage} from "./configs.js";
import {agentConnect,agentStatus,agentInstaller} from "./agent.js";
import {fold,variableFields} from "./launch.js";
import {explorer} from "./explorer.js";
import {catalog as recipes,finder,filters,matchesEnvironment,windowsGroups} from "./choices.js";
import {imageCaption,versionText} from "./versions.js";
import {sandboxDesk,vmSignals} from "./desk.js";
import {loadTasks,pendingCopy,capture as saveDisk,taskList,inspectDisk} from "./disks.js";

const netNames={offline:"离线",allowlist:"默认白名单",public:"开放公网"};
const storageNames={machine:"保留整机磁盘",shared:"仅限本次运行",temporary:"临时使用",files:"保留项目",memory:"保留运行状态",volume:"持久卷"};
const transient=new Set(["resuming","hibernating","preparing","pending","starting","stopping","pausing","discarding"]);
const retired=new Set(["discarded","collected","terminated"]);
const cleanState=w=>w.phase==="active"?"running":w.phase;
function links(title,hash,style="wb-link"){const a=element("a",title,style);a.href="#"+hash;return a}
function labelFor(env){
  const glyph={base:"terminal",python:"code",nodejs:"code",browser:"globe",office:"file",desktop:"desktop",windows:"windows",rust:"box",vscode:"code","ai-coding":"code","data-analysis":"layers"};
  return group("app-mark env-"+(Object.hasOwn(glyph,env)?env:"base"),icon(glyph[env]||"box"));
}
const optional=handler=>handler.catch(e=>{if([403,404,422].includes(e.status))return null;throw e});
export function workspaceUI(source){
  const ctx=Object.create(source);
  const {request,button,post,notice,panels,openPanel,login,check,confirmAction,until,operations,environmentNames,uuid}=ctx;
  let active=null,requested=null,filter="current",query="",generation=0;
  const templateFilter={query:"",kind:"all",family:""},starterFilter={query:"",kind:"dev",family:""};
  let lastCatalog=null,catalogAt=0,memberFilter="",catalogScope="";
  const can=(permission)=>ctx.access?.administrator || ctx.access?.permissions?.includes(permission);
  const admin=()=>ctx.access?.administrator===true;
  const grant=()=>ctx.access?.personal||ctx.access?.global_access!==false;
  const eligible=()=>grant()&&can("write")&&can("execute")&&!ctx.flow?.inspecting;
  const hasViewer=r=>r.desktop?.phase==="active"&&r.state==="running";
  const launch=(preset,initial)=>ctx.launchForm(ctx,preset,initial);
  const go=(id,tab="terminal")=>{
    login.throwIfAborted();
    const hash="#sandbox/"+uuid(id)+"/"+tab;
    if(location.hash===hash)return ctx.refresh();
    location.hash=hash;
  };
  const toList=()=>{location.hash="sandboxes"};
  const connected=()=>!login.aborted;
  const isHome=()=>["","#sandboxes","#projects","#workspaces"].includes(location.hash);
  const refreshIfHome=async()=>{if(connected()&&isHome())await ctx.refresh()};
  const exec=async(id,argv,seconds=80,overrides={})=>{
    const made=await post("v1/sandboxes/"+uuid(id)+"/commands",{argv,timeout_seconds:seconds,max_output_bytes:1048576,...overrides});
    check(made.sandbox_id===id,"执行目标已变化。");
    return until(async()=>{
      const op=await request("v1/executions/"+uuid(made.id));
      check(op.sandbox_id===id,"执行记录与沙箱不匹配。");
      if(op.state==="succeeded"&&op.exit_code===0&&op.cleanup==="complete")return op;
      check(!["failed","cancelled","timed_out","unknown"].includes(op.state),"命令未成功，请在执行记录中查看输出。");
      return null;
    },(seconds+30)*1000);
  };
  function inferEnv(box){
    for(const member of ctx.health.instances||[]){
      const chosen=Object.entries(member.catalog||{}).find(([,image])=>image===box?.image);
      if(chosen)return chosen[0];
    }
    return "base";
  }
  async function inventory({history=false,includeMembers=false}={}){
    const personal=ctx.access?.personal;
    const global=grant()&&!personal;
    const current=ctx.health.shared_control&&ctx.health.current_inventory===1&&global&&admin()&&!history;
    const [logical,allBoxes,allDesktops,quota,projects,diskTasks]=await Promise.all([
      ctx.health.shared_control?request("v1/sandbox-inventory"+(current?"?view=current":"")):null,
      global&&!current?optional(ctx.collection("v1/sandboxes")):[],global&&!current?optional(ctx.collection("v1/workspaces")):[],
      global?optional(request("v1/quota")):null,
      global&&ctx.profiles.some(p=>p.capabilities?.includes("managed_volumes"))?optional(ctx.collection("v1/projects")):null,loadTasks(ctx)
    ]);
    if(current)check(Array.isArray(logical?.current?.sandboxes)&&Array.isArray(logical.current.desktops),"当前实例列表不完整，请刷新。");
    const boxes=current?logical.current.sandboxes:allBoxes,desktops=current?logical.current.desktops:allDesktops;
    if(personal){
      const mine=logical?.items||[];
      for(let i=0;i<mine.length;i+=6){
        await Promise.all(mine.slice(i,i+6).map(async({binding:b})=>{
          if(b.sandbox_id){
            const box=await optional(request("v1/sandboxes/"+uuid(b.sandbox_id)));
            if(box&&box.id===b.sandbox_id)boxes.push(box);
          }
          if(b.desktop_workspace_id&&b.sandbox_id&&b.state==="running"&&can("execute")){
            // A concurrent stop can invalidate the viewer between the two reads.
            // Keep the workspace row and never attach a stale desktop.
            const d=await optional(request("v1/workspaces/"+uuid(b.desktop_workspace_id)+"/desktop"))
              .catch(e=>{if(e.status===409)return null;throw e});
            // The scoped endpoint returns a live WorkspaceDesktop, while
            // the administrator list returns lifecycle rows with a phase.
            // Never attach a stale or mismatched physical generation.
            if(d&&d.workspace_id===b.desktop_workspace_id&&d.sandbox_id===b.sandbox_id&&
                Number.isSafeInteger(d.generation)&&d.generation>0&&b.state==="running"){
              desktops.push({...d,phase:d.phase??"active"});
            }
          }
        }));
      }
    }else if(!grant()){
      const permitted=logical?.permitted_sandbox_ids||[];
      for(let i=0;i<permitted.length;i+=6){
        const subset=await Promise.all(permitted.slice(i,i+6).map(async id=>{
          const box=await optional(request("v1/sandboxes/"+uuid(id)));
          if(box)check(box.id===id,"授权实例的身份不符。");
          return box;
        }));
        boxes.push(...subset.filter(Boolean));
      }
    }
    const rows=[],represented=new Set(),accounts=new Set();
    const byId=new Map((boxes||[]).map(b=>[b.id,b]));
    const attached=new Map((desktops||[]).map(d=>[d.sandbox_id,d]));
    const anchor=new Map((desktops||[]).map(d=>[d.workspace_id,d]));
    for(const info of logical?.items||[]){
      const b=info.binding;
      if(info.vm?.title)environmentNames[b.environment]=imageCaption(info.vm);
      if(b.sandbox_id)represented.add(b.sandbox_id);
      if(b.desktop_workspace_id)accounts.add(b.desktop_workspace_id);
      const box=byId.get(b.sandbox_id);
      const desktop=attached.get(b.sandbox_id)||anchor.get(b.desktop_workspace_id);
      const state=box?.cleanup==="complete"&&["unavailable","running"].includes(b.state)?"terminated":b.state;
      const w={...info,id:b.id,sandbox:b.sandbox_id,ready:state==="running"};
      const job=diskTasks.find(t=>t.project===b.id&&pendingCopy(t));
      const brokenDisk=b.generation===0&&b.persistence==="machine"&&diskTasks.some(t=>t.project===b.id&&t.phase==="failed");
      const name=info.vm?.title&&b.name==="qemu-"+(info.vm.version_id||"").replaceAll("-","")+"-"+short(b.id)?info.vm.title+" · "+short(b.id):b.name;
      rows.push({id:b.id,name,environment:b.environment,mode:b.persistence,job,brokenDisk,unassigned:info.vm?.can_use===false||b.persistence==="memory"&&info.vm?.restricted&&!info.vm.can_snapshot,
        state,desktop,box,work:w,binding:b,graphical:b.desktop,
        clockOffset:logical.server_now?Date.parse(logical.server_now)-Date.now():0,vm:!!info.vm,viewer:info.vm?.managed===false,
        expires:box?.expires_at||info.expires_at,resources:box?.resources,network:info.settings.network});
    }
    if(current&&includeMembers)for(const info of logical.current.members||[]){
      const b=info.binding;
      const desktop=anchor.get(b.desktop_workspace_id)||attached.get(b.sandbox_id);
      const box=byId.get(desktop?.sandbox_id||b.sandbox_id);
      if(b.sandbox_id)represented.add(b.sandbox_id);
      if(box)represented.add(box.id);
      if(b.desktop_workspace_id)accounts.add(b.desktop_workspace_id);
      const state=info.preparing||box?.state==="running"&&!info.ready?"preparing":desktop?cleanState(desktop):box?.state||b.state;
      rows.push({id:b.id,space:info.space,binding:b,ownerId:info.owner,member:info.label||"账号 "+short(info.owner),name:b.name,
        environment:b.environment,mode:b.persistence,state,desktop,box,graphical:b.desktop,
        work:{vm:info.vm},vm:!!info.vm,viewer:info.vm?.managed===false,network:info.network,
        resources:box?.resources,expires:box?.expires_at||info.expires_at});
    }
    for(const proj of projects||[]){
      const box=byId.get(proj.active_sandbox);
      if(box)represented.add(box.id);
      rows.push({id:proj.id||proj.volume_id,project:proj,name:proj.spec.name,mode:"volume",
        state:box?.state||"stopped",environment:inferEnv(box),resources:box?.resources,expires:box?.expires_at,box});
    }
    for(const d of desktops||[]){
      if(accounts.has(d.workspace_id)||represented.has(d.sandbox_id))continue;
      const box=byId.get(d.sandbox_id);
      represented.add(d.sandbox_id);
      const name=box?.metadata?.display_name||"桌面 "+short(d.workspace_id);
      rows.push({id:d.workspace_id,name,environment:inferEnv(box),state:d.phase==="unavailable"&&box?.cleanup==="complete"?"terminated":cleanState(d),
        mode:box?.profile==="local-firecracker"?"memory":"temporary",desktop:d,graphical:true,box,expires:box?.expires_at,resources:box?.resources});
    }
    for(const box of boxes||[]){
      if(represented.has(box.id)||accounts.has(box.id)||anchor.has(box.id))continue;
      const environment=inferEnv(box);
      rows.push({id:box.id,name:box.metadata?.display_name||box.metadata?.name||
        (environmentNames[environment]||"沙箱")+" "+short(box.id),state:box.cleanup==="complete"?"terminated":box.state,environment,
        box,mode:grant()?"temporary":"shared",resources:box.resources,expires:box.expires_at});
    }
    const order=r=>r.state==="running"?0:retired.has(r.state)?3:transient.has(r.state)?1:2;
    rows.sort((a,b)=>order(a)-order(b)||(Date.parse(b.box?.created_at||b.work?.saved_at)||0)-(Date.parse(a.box?.created_at||a.work?.saved_at)||0));
    return {rows,quota,diskTasks,current,limited:!boxes||!grant(),used:logical?.archive_bytes,archiveLimit:logical?.archive_limit_bytes,archiveRemaining:logical?.archive_remaining_bytes,archiveMax:logical?.max_archive_bytes,history:logical?.history};
  }
  // Recovery points belong to the same sandbox as its terminal and desktop.
  // Only native memory sessions can hibernate, even when other rows have a viewer.
  async function recovery(){
    const {rows:all,diskTasks}=await inventory({history:true});
    const rows=ctx.flow?ctx.flow.filter(all):all;
    const targets=new Map(rows.filter(r=>r.mode==="memory"&&r.desktop&&!r.vm).map(r=>[r.desktop.workspace_id,r]));
    const workspaces=[...targets.values()].map(r=>({...r.desktop,name:r.name,logical:r.id}));
    async function action(workspace,verb){
      const row=targets.get(workspace.workspace_id);
      check(row?.desktop?.generation===workspace.generation&&row.desktop.sandbox_id===workspace.sandbox_id,
        "桌面已更新，请刷新恢复点。");
      if(verb==="connect")return go(row.id,"desktop");
      if(!row.binding)return ctx.desktopAction(row.desktop,verb);
      check(row.binding.generation===workspace.generation&&row.binding.sandbox_id===workspace.sandbox_id,
        "运行实例有变化，请刷新后重试。");
      return act(row,verb);
    }
    return {rows,diskTasks,workspaces,boxes:rows.map(r=>r.box).filter(Boolean),action,
      rights:{write:grant()&&can("write"),launch:eligible(),view:can("execute"),fork:admin()}};
  }
  const taskName={restart:"请求重启",open:"启动",save:"保存版本",close:"保存并停止",abandon:"放弃修改",terminate:"终止",hibernate:"休眠",resume:"唤醒",discard:"删除休眠快照",delete:"永久删除",display:"启用桌面"};
  async function act(r,action){
    const before=location.hash;
    const label=action==="close"&&r.work?.vm?.project_mib?"停止并保留项目盘":action==="close"&&r.mode==="machine"?"停止并保留磁盘":taskName[action]||action;
    if(action==="close"&&r.work?.vm?.project_mib&&!await confirmAction("只保留 GH-Projects 盘里的文件。请先把桌面和系统盘中需要保留的文件放到项目盘，并保存正在编辑的文件。","停止并保留项目盘"))return;
    if(action==="close"&&r.mode==="machine"&&!await confirmAction("请先保存文件，尽量在 Windows 中正常关机。控制台停止会断开桌面连接，未保存的内容可能丢失。","停止并保留磁盘"))return;
    if(action==="restart"&&!await confirmAction("重启会中断桌面和正在运行的程序，请先保存文件。","重启虚拟机"))return;
    const destructive=["abandon","terminate","discard","delete"].includes(action);
    if(destructive){
      const desc={abandon:"将丢弃最近一次保存后的所有修改。",terminate:"当前程序和临时文件会被清除。",discard:"已保存的程序状态和窗口无法恢复。",delete:r.work?.vm?.project_mib?"项目盘和盘中所有文件将被永久删除。已另存到项目空间的版本仍会保留。":r.mode==="machine"?"此桌面和当前工作盘将被永久删除。已保存的模板版本和个人快照继续保留。":"此沙箱和全部保存版本将被永久删除。"}[action];
      const retained=!r.vm&&r.mode==="memory"&&["terminate","delete"].includes(action)&&r.desktop?.generation>1?
        " 已用过的快照会单独保留，可在「存储 → 快照管理」清理。":"";
      const points=r.mode==="temporary"&&r.work?.vm?.desktop_tools?" 此实例的原生快照和上传的文件也会一起删除。":"";
      if(!await confirmAction(r.name+" · "+desc+retained+points,label))return;
    }
    if(panels.current())await panels.close();
    if(active?.id===r.id && action!=="save" && !await active.prepareLeave())return;
    if(!r.binding){
      if(r.project&&action==="open")return ctx.center().openProject(r.project);
      if(r.desktop&&["hibernate","resume","discard"].includes(action))return ctx.desktopAction(r.desktop,action);
      return ctx.changeBox(r.box,action);
    }
    const data={action,sandbox_id:r.binding.sandbox_id,generation:r.binding.generation,discard_unsaved:destructive};
    const id=uuid(r.id),url="v1/sandboxes/"+id;
    const run=async()=>{
      const result=await operations.run(label+"「"+r.name+"」",async()=>{
        let state=await request(url+"/lifecycle",{method:"POST",body:data,key:ctx.key(),signal:AbortSignal.timeout(r.vm?735000:410000)});
        if(r.vm&&action==="discard")return null;
        if(["resume","hibernate","discard"].includes(action)){
          const goal={resume:"running",hibernate:"hibernated",discard:"discarded"}[action];
          state=await until(async()=>{
            const s=await request(url+"/binding");
            check(s.id===r.id&&!["failed","unavailable"].includes(s.state),"操作未能完成，请检查沙箱和恢复点。");
            if(action==="resume"&&s.state===goal)check(s.generation===r.binding.generation+1,"唤醒后的实例代数不匹配。");
            return s.state===goal?s:null;
          },420000);
        }
        return state;
      },{open:v=>v?.state==="running"?go(r.id,v.desktop?"desktop":"terminal"):toList()});
      if(before!==location.hash||!connected())return;
      if(result?.state==="running"&&["resume","open","display"].includes(action))return go(id,result.desktop?"desktop":"terminal");
      if(action==="restart"){notice("重启请求已接受。请在桌面中确认系统重新就绪。");toList();return}
      if(action!=="save"&&!isHome())toList();
      else if(isHome())await ctx.refresh();
    };
    await run();
  }
  function connect(r){
    openPanel("连接 Agent · "+r.name,agentConnect(ctx,r));
  }
  async function devTools(){
    const catalog=await request("v1/dev-workspaces");
    return ctx.developmentCenter({...ctx,request,remove:ctx.remove,button,form:ctx.form,panels,complete:ctx.complete,
      notice,confirmAction,terminal:ctx.terminal,files:ctx.files,preview:ctx.previewServices,copyButton:ctx.copyButton,check,refresh:ctx.refresh},catalog,false);
  }
  async function vars(r){
    const still=panels.guard();
    const refs=await connectionFields(ctx,r.work.settings.connections,r.network!=="offline"&&can("network"));
    if(!still())return;
    const inherited=Object.entries(r.work.settings.template_variables||{});
    const editor=variableFields(ctx,r.work.settings.variables);
    const hint=element("small","保存后，新命令和新终端使用新配置。已启动的进程和已提交的任务保持原值。");
    const inheritedInfo=inherited.length?[fold("模板变量 · 沙箱同名变量优先",element("pre",inherited.map(([k,v])=>k+"="+v).join("\n")))]:[];
    const form=ctx.form([hint,...inheritedInfo,editor.node,...(refs.node?[refs.node]:[])],"保存变量",async()=>{
      const origin=panels.current();
      const change={expected_revision:r.work.settings_revision,sandbox_id:r.binding.sandbox_id,
        generation:r.binding.generation,variables:editor.value(),connections:refs.value()};
      const saved=await operations.run("保存环境变量",()=>request("v1/sandboxes/"+uuid(r.id)+"/variables",{method:"PUT",body:change}));
      check(saved.id===r.id&&change.generation===saved.generation&&saved.sandbox_id===change.sandbox_id,"沙箱已变化，请刷新后核对。");
      r.work.settings_revision=saved.settings_revision;
      r.work.settings.variables=saved.variables;
      r.work.settings.connections=saved.connections;
      if(panels.current()===origin)await panels.back();
      notice("变量已保存，下次执行生效");
    });
    openPanel("环境变量 · "+r.name,form);
  }
  async function config(r){
    const live=r.state==="running";
    const options=group("sandbox-options");
    const add=(label,fn,kind)=>options.append(button(label,fn,kind));
    if(r.box){
      add("执行记录",()=>ctx.executionLog(r.box));
      add("操作时间线",()=>ctx.timeline(r.box.id,r.box.profile));
      if(live&&!r.viewer&&can("execute"))add("新建任务",()=>ctx.jobs.submit(r.box));
      if(live&&admin()&&!r.work?.vm?.restricted)add("邀请成员",()=>ctx.center().share(r.box,r.network));
      if(live&&admin())add("人工接管",()=>ctx.handoff(r.box));
      if(live&&can("write")&&ctx.capable(r.box,"rootfs_snapshot"))add("创建磁盘快照",()=>ctx.capture(r.box));
      if(live&&can("write")&&ctx.capable(r.box,"pause")&&!r.desktop)add("暂停",()=>ctx.changeBox(r.box,"pause"));
    }
    if(r.work) {
      if(eligible()&&!r.viewer)add("环境变量",()=>vars(r));
      if(eligible()&&!r.viewer)add("保存为模板",()=>publishPreset(ctx,r));
      if(eligible()&&r.mode==="machine"&&!r.unassigned&&!r.job&&r.work.vm?.can_snapshot&&r.state==="stopped"&&r.binding.generation>0){
        if(r.work.vm.can_maintain??admin())add("保存为新版本",()=>saveDisk(ctx,r,"save_version"),"primary");
        add("创建个人快照",()=>saveDisk(ctx,r,"snapshot"));
      }
      if(eligible()&&(r.mode!=="memory"||r.vm)){
        if(!r.unassigned&&r.vm&&live)add("重启虚拟机",()=>act(r,"restart"));
        if(r.mode==="machine"&&live)add("停止并保留磁盘",()=>act(r,"close"));
        if(!live&&!r.viewer&&!r.work.sandbox&&r.mode==="files")add("资源与启动设置",async()=>(await devTools()).settings(r.work));
        if(!r.viewer&&r.mode==="files")add("保存记录",()=>versions(r.work));
        if(live&&r.viewer&&r.mode==="files")add("停止并保留项目盘",()=>act(r,"close"));
        if(live&&!r.viewer&&r.mode==="files")add("保存版本",()=>act(r,"save"));
        if(live&&!r.vm&&r.environment!=="base")add("扩大工作目录",async()=>(await devTools()).expand(r.work));
        if(!r.unassigned&&can("network")&&(r.network==="allowlist"||r.work.vm?.desktop_web&&(live||r.mode==="machine"||r.work.vm.project_mib)&&!r.job))
          add("联网管理",async()=>(await devTools()).manageNetwork(r.work));
        if(live&&!r.graphical&&ctx.health.shared_control)add("启用桌面",async()=>{
          const catalog=await request("v1/sandboxes/catalog");
          check(catalog.environments.find(x=>x.name===r.environment)?.desktop,"当前镜像没有桌面服务。请选择带桌面的模板。");
          return act(r,"display");
        });
      }
    }
    if(!r.viewer&&can("execute")&&["running","stopped","hibernated"].includes(r.state))add("连接 Agent",()=>connect(r));
    if(can("write")&&grant()&&!r.job){
    if(r.state==="hibernated")add("删除休眠快照",()=>act(r,"discard"),"danger");
    else if(r.binding&&(!r.work.sandbox||retired.has(r.state)))add("永久删除",()=>act(r,"delete"),"danger");
    else if(r.mode==="files"&&r.work?.sandbox&&!r.viewer)add("放弃未保存更改",()=>act(r,"abandon"),"danger");
    else if(r.mode!=="machine"&&!r.work?.vm?.project_mib&&r.box?.cleanup!=="complete"&&(r.box||r.unassigned&&r.binding?.sandbox_id)&&!r.project&&!transient.has(r.state))add("终止并删除",()=>act(r,"terminate"),"danger");
    }
    const info=group("wb-stack",
      group("row",element("strong",environmentNames[r.environment]||r.environment),vmSignals(r,true)||badge(r.state)),
      element("small",storageNames[r.mode]+(r.expires?" · 到期 "+date(r.expires):"")),
      r.viewer?element("small",r.unassigned?"此版本已停止授权，可以清理自己的桌面。":r.mode==="files"?"GH-Projects 盘单独保留，停止时会重置 Windows。":r.mode==="memory"?"休眠会保存内存和系统盘，唤醒后继续工作。":r.mode==="machine"?"使用独立工作盘。先进入桌面完成设置，关机后即可保存。":"临时桌面在释放时丢弃改动。"):
      r.work?element("small","默认目录 "+r.work.settings.working_directory+" · "+(netNames[r.network]||"离线")):null);
    const ids=fold("标识与调度",element("code","沙箱 ID "+r.id),ctx.copyButton("复制沙箱 ID",r.id),
      ...(r.box?[element("code","运行实例 "+r.box.id),ctx.copyButton("复制运行 ID",r.box.id),
        element("small","配置 "+r.box.profile+" · "+r.box.image)]:[]));
    openPanel("沙箱设置 · "+r.name,info,options,ids);
  }
  function inspectMember(r){
    const vm=r.work.vm;
    openPanel("用户沙箱 · "+r.name,group("wb-stack",group("row",element("strong",r.member),badge(r.state)),
      element("span",vm?.title?[vm.title,vm.image_version].filter(Boolean).join(" · "):environmentNames[r.environment]||r.environment),
      element("span",[vm?.project_mib?"项目盘 "+bytes(vm.project_mib*2**20):storageNames[r.mode],netNames[r.network],r.box?.profile].filter(Boolean).join(" · ")),
      element("code","沙箱 ID "+r.id),r.box?element("code","运行实例 "+r.box.id):null,
      r.expires&&r.box?element("small","到期 "+date(r.expires)):null));
  }
  function quick(r) {
    if(r.member)return group("actions wb-quick",button("查看详情",()=>inspectMember(r)));
    const actions=group("actions wb-quick");
    const add=(label,fn,kind)=>{
      const b=button(label,fn,kind);
      const shape=({"终端":"terminal","桌面":"desktop","文件":"folder"})[label];
      if(shape)b.prepend(icon(shape));
      actions.append(b);
    };
    if(r.job||r.unassigned||r.brokenDisk){
      actions.append(element("small",r.job?r.job.phase==="attention"?"磁盘任务需要处理":"正在处理磁盘":r.brokenDisk?"可在任务页重试":"已停止授权"));
    }else if(r.state==="running"){
      if(can("execute")&&(!r.viewer||hasViewer(r)))add(hasViewer(r)?"桌面":"终端",()=>hasViewer(r)?ctx.desktopAction(r.desktop,"connect",!!r.work?.vm?.desktop_tools):go(r.id),"terminal-action");
      if(r.viewer&&ctx.flow&&r.work?.vm?.desktop_tools&&eligible())add("文件",()=>ctx.flow.filesFor(r));
      else if(!r.viewer)add("文件",()=>go(r.id,"editor"));
      if(r.viewer&&r.binding&&r.work&&ctx.flow?.teams&&eligible())add("共享",()=>ctx.flow.teams.offer("desktop",r.id,r.name,r.binding.generation,r.work.space||ctx.flow.home.personal),"team-share");
      else if(!r.viewer&&ctx.flow?.teams&&eligible()&&r.work&&r.mode!=="machine")add("共享",async()=>{const mod=await import("./configs.js");return mod.publishPreset(ctx,r)},"team-share");
    }else if(eligible()&&r.state==="hibernated")add("唤醒",()=>act(r,"resume"),"terminal-action");
    else if(eligible()&&r.state==="stopped"){
      add("启动",()=>act(r,"open"),"terminal-action");
      if(r.mode==="machine"&&r.work?.vm?.can_snapshot&&r.binding.generation>0)
        add((r.work.vm.can_maintain??admin())?"保存为新版本":"打快照",()=>saveDisk(ctx,r,(r.work.vm.can_maintain??admin())?"save_version":"snapshot"));
    }
    else if(can("write")&&r.state==="paused")add("继续",()=>ctx.changeBox(r.box,"resume"),"terminal-action");
    else if(eligible()&&r.state==="preparing")add("继续准备",()=>act(r,"open"));
    const more=button("",()=>config(r),"wb-more");
    more.append(icon("more"));more.title="更多";more.setAttribute("aria-label","更多 · "+r.name);
    actions.append(more);
    return actions;
  }
  function sandboxRow(r){
    const name=button(ctx.flow?.name(r)||r.name,()=>{
      if(r.member)return inspectMember(r);
      if(r.job||r.unassigned||r.brokenDisk)return config(r);
      if(r.state==="running")return go(r.id,r.desktop?"desktop":can("execute")?"terminal":"editor");
      if(eligible()&&r.binding&&r.state==="stopped")return act(r,"open");
      if(eligible()&&r.binding&&r.state==="hibernated")return act(r,"resume");
      return config(r);
    },"wb-link sandbox-name");
    name.title=r.name;
    const vm=r.work?.vm;
    const subtitle=vm?.title?[vm.title,vm.image_version||"版本未标注"].join(" · "):
      (environmentNames[r.environment]||r.environment)+(r.graphical?" · 含桌面":"")+(r.work?.warm_pool?" · 预热":"");
    const sub=element("small",subtitle);
    sub.title=[environmentNames[r.environment]||r.environment,r.id].join(" · ");
    const identity=group("wb-identity",labelFor(vm?.os==="windows"?"windows":r.viewer?"desktop":r.environment),
      group("wb-title",name,sub));
    const state=r.job?group("wb-title",r.job.phase==="attention"?element("span","需要处理","badge bad"):element("span",r.job.phase==="cancelling"?"正在取消":r.job.phase==="queued"?"排队中":"磁盘处理中","badge waiting in-progress")):r.brokenDisk?group("wb-title",element("span","准备失败","badge bad")):vmSignals(r,true)||group("wb-title",badge(r.state));
    if(r.box?.reason&&!retired.has(r.state))state.append(element("small",r.box.reason,"error"));
    if(r.member)identity.lastElementChild.append(element("small","使用人 · "+r.member,"sandbox-owner"));
    if(ctx.flow){
      const scope=ctx.flow.linkFor(r);
      if(scope&&!ctx.flow.filtered&&scope.space!==ctx.flow.home.personal)identity.lastElementChild.append(element("small","项目 · "+ctx.flow.title(scope.space)));
      if(r.work?.vm?.native_count)state.append(links("快照管理 · "+r.work.vm.native_count,"snapshots"));
    }
    const alive=r.box&&r.box.cleanup!=="complete";
    const allocation=alive&&r.resources?r.resources.cpu_millis/1000+" 核 · "+bytes(r.resources.memory_bytes):
      r.state==="hibernated"?"已保存运行状态":r.work?.version?"项目版本 "+r.work.version:"未占用计算资源";
    const time=element("small",alive&&r.expires?"到期 "+date(r.expires):r.work?.saved_at?"保存于 "+date(r.work.saved_at):"—");
    const left=Date.parse(r.expires)-Date.now();
    if(alive&&left>0&&left<=30*60*1000){
      time.className="expires-soon";time.title="到期 "+date(r.expires);
      time.textContent="即将到期 · "+new Date(r.expires).toLocaleTimeString("zh-CN",{hour:"2-digit",minute:"2-digit",hour12:false});
    }
    return [identity,state,group("wb-title",element("span",vm?.project_mib?"项目盘 "+bytes(vm.project_mib*2**20):storageNames[r.mode]),element("small",allocation)),
      group("wb-title",element("span",r.network?netNames[r.network]:"按环境策略"),time),quick(r)];
  }

  function commonActions(catalog,starter){
    const actions=group(starter?"quick-start":"quick-links");
    const windows=catalog?.environments?.some(e=>e.qemu&&e.os==="windows"&&e.ready);
    const brief=(label,hint,shape,fn)=>{
      const control=button("",fn,"quick-entry");
      control.append(group("app-mark",icon(shape)),group("wb-title",element("strong",label),starter?element("small",hint):null));
      if(starter)control.append(icon("next"));
      control.dataset.choice=shape;
      actions.append(control);
    };
    if(starter)brief("开发环境","选择语言和工具链","code",()=>launch("develop"));
    if(windows)brief("Windows 桌面","选择系统和软件版本","windows",()=>launch("windows"));
    brief("导入项目","从本地文件夹或 Git 开始","import",()=>launch("import"));
    if(ctx.flow&&ctx.flow.allowed(ctx.flow.space())&&ctx.flow.home.execute){
      brief("分发与测试","选择文件并验证多个环境","test",()=>{location.hash=ctx.flow.route()});
    }else if(starter)brief("临时任务","仅在运行期间保留文件","terminal",()=>launch("temporary"));
    return actions;
  }
  async function readCatalog(){
    const path=ctx.flow?.catalog()||"v1/sandboxes/catalog";
    const data=await request(path);
    login.throwIfAborted();
    if(!Array.isArray(data.environments))throw new Error("模板列表暂不可用，请重新加载。");
    if(path===(ctx.flow?.catalog()||"v1/sandboxes/catalog")){lastCatalog=data;catalogAt=Date.now();catalogScope=path}
    return data;
  }
  function usage(quota){
    const summary=group("wb-usage usage-strip",group("usage-title",icon("activity"),element("strong","共享配额")));
    const quantities=[
      ["实例",quota.used.sandboxes,quota.limits.max_sandboxes,""],
      ["CPU",quota.used.cpu_millis/1000,quota.limits.cpu_cores," 核"],
      ["内存",quota.used.memory_bytes/2**30,quota.limits.memory_gib," GiB"]
    ];
    for(const [text,used,max,unit] of quantities){
      if(!Number.isFinite(max)||!Number.isFinite(used))continue;
      const fmt=v=>Number(v.toFixed(2)).toLocaleString("zh-CN");
      const item=group("usage-item",group("usage-label",element("span",text),element("strong",fmt(used)+" / "+fmt(max)+unit)));
      if(max>0){
        const meter=element("meter");meter.min=0;meter.max=max;meter.value=used;
        meter.setAttribute("aria-label","已用"+text);
        meter.setAttribute("aria-valuetext",fmt(used)+" / "+fmt(max)+unit);
        item.append(meter);
      }
      summary.append(item);
    }
    if(admin())summary.append(links("查看用量","overview"));
    return summary;
  }
  async function list(scope){
    if(!ctx.health.shared_control)return ctx.legacySandboxes();
    if(scope)filter=scope;
    const {rows:all,quota,limited,diskTasks,current}=await inventory({history:filter==="history",includeMembers:true});
    const population=ctx.flow?ctx.flow.filter(all):all;
    const owners=new Map(population.filter(r=>r.ownerId).map(r=>[r.ownerId,r.member]));
    const user=select("使用人",[["","全部用户"],["self","我的沙箱"],...owners]);
    user.input.required=false;
    user.label.className="member-select";
    if(!owners.size||memberFilter!=="self"&&!owners.has(memberFilter))memberFilter="";
    user.input.value=memberFilter;
    user.input.onchange=()=>{memberFilter=user.input.value;return ctx.refresh()};
    const rows=population.filter(r=>!memberFilter||(memberFilter==="self"?!r.member:r.ownerId===memberFilter));
    login.throwIfAborted();
    const interim=rows.filter(r=>!retired.has(r.state));
    // A slow image registry must not delay terminal or desktop access.
    // A listing hint never grants access. The dialog rechecks the catalog.
    const showStarter=!memberFilter&&!interim.length&&eligible()&&filter==="current"&&!query;
    if(catalogScope!==(ctx.flow?.catalog()||"v1/sandboxes/catalog")){lastCatalog=null;catalogAt=0;memberFilter=""}
    let catalog=lastCatalog;
    const pending=eligible()&&(showStarter||Date.now()-catalogAt>60000)?readCatalog().catch(()=>null):null;
    const controls=group("sandbox-toolbar");
    const render=group("wb-stack sandbox-results");
    const tabs=[
      ["current","当前",r=>!retired.has(r.state)],["running","运行中",r=>r.state==="running"],
      ["asleep","已停止 / 休眠",r=>["hibernated","stopped","paused"].includes(r.state)],
      ["desktop","含桌面",r=>r.graphical&&!retired.has(r.state)],["history","已回收",r=>retired.has(r.state)]
    ];
    const input=finder("查找沙箱",owners.size?"使用人、名称、环境或 ID":"名称、环境或 ID",query);
    const choose=value=>{
      const needHistory=current&&value==="history";
      if(value==="history")memberFilter="";
      const returning=filter==="history"&&value!=="history";
      filter=value;
      if(needHistory||returning||(!interim.length&&filter==="current"&&!query))return ctx.refresh();
      display();
    };
    const choices=filters(ctx,"沙箱筛选",tabs.map(([id,label,match])=>[id,label,id==="history"&&current?null:rows.filter(match).length]),filter,choose);
    const display=()=>{
      const selected=tabs.find(t=>t[0]===filter)||tabs[0];
      choices.apply(filter);
      const found=rows.filter(r=>selected[2](r)&&matchesEnvironment(query,r.name,r.member,r.id,r.binding?.sandbox_id,r.environment,environmentNames[r.environment],r.work?.vm?.title,
        r.work?.vm?.image_version,...Object.entries(r.work?.settings?.labels||{}).flat()));
      let result;
      if(found.length){
        result=table(["沙箱 / 环境","运行状态","保存方式 / 资源","网络 / 时间","快捷操作"],found.map(sandboxRow));
        result.classList.add("wb-list");
        result.querySelector("table").setAttribute("aria-label","沙箱列表");
      }else{
        const first=!memberFilter&&!interim.length&&!query&&filter==="current";
        if(first&&eligible()){
          const title=group("section-title",element("h2","快速开始"),element("small","选择环境，核对配置后再启动。"));
          if(current||rows.length)title.append(button("查看已回收",()=>choose("history"),"wb-link"));
          result=group("start-area",title,commonActions(catalog,true));
          if(catalog?.environments?.length)result.append(templatePicker(catalog,{starter:true}));
          else if(pending){
            const wait=element("progress");wait.setAttribute("aria-label","正在加载模板");
            result.append(group("catalog-loading",wait,element("small","正在加载可用模板…")));
          }else result.append(links("浏览模板库","templates"));
        }else if(first&&ctx.flow?.inspecting){
          result=group("box wb-empty",icon("box"),element("h2","这个项目暂无运行中的沙箱"),
            button("查看项目概览",()=>ctx.flow.switchSpace(ctx.flow.teamId(),"team-home"),"wb-link"));
        }else if(first&&ctx.access?.personal){
          result=group("box wb-empty",icon("box"),element("h2","当前账号为只读"),
            element("p","这里只显示属于你的项目。需要创建沙箱或运行代码，请联系管理员授予开发权限。"));
        }else if(first){
          result=group("box wb-empty",icon("box"),element("h2","暂无可查看的沙箱"),element("p","请检查项目筛选和当前访问权限。"));
        }else{
          result=group("box wb-empty",icon("search"),element("h2","没有匹配的沙箱"),
            button("查看全部",()=>{query=input.input.value="";if(memberFilter){memberFilter="";filter="current";return ctx.refresh()}return choose("current")}));
        }
      }
      render.replaceChildren(result);
      render.dataset.pending=String(rows.some(r=>transient.has(r.state)));
      render.dataset.live=String(!!interim.length);
    };
    input.input.oninput=()=>{query=input.input.value.trim();display()};
    controls.append(choices.node);
    if(owners.size)controls.append(user.label);
    controls.append(input.label);
    const out=[];
    if(limited)out.push(element("p",can("write")?"仅显示此次授权的运行实例。实例更换后需重新授权。":"仅显示已授权的运行实例，文件按只读方式打开。","inline-note"));
    const disks=memberFilter&&memberFilter!=="self"?null:taskList(ctx,ctx.flow?.filtered?diskTasks.filter(t=>(t.space||ctx.flow.home.personal)===ctx.flow.space()):diskTasks,"list",rows);
    if(disks)out.push(disks);
    display();
    if(!showStarter&&(interim.length||rows.length||current||query||filter!=="current")){
      if(eligible()&&interim.length&&filter!=="history"){
        const quick=commonActions(catalog,false);
        out.push(quick);
        pending?.then(latest=>{
          if(latest&&!login.aborted&&!quick.contains(document.activeElement))
            quick.replaceChildren(...commonActions(latest,false).childNodes);
        });
      }
      out.push(group("sandbox-board",controls,render));
    }else out.push(render);
    if(quota&&!ctx.flow?.inspecting)out.push(usage(quota));
    if(showStarter&&pending)pending.then(latest=>{
      if(login.aborted||!isHome()||filter!=="current"||query)return;
      const area=render.querySelector(".start-area");
      if(!area)return;
      if(!latest){
        area.querySelector(".catalog-loading")?.replaceWith(button("重新加载模板",()=>ctx.refresh()));
        return;
      }
      catalog=latest;
      const quick=area.querySelector(".quick-start");
      if(!quick.contains(document.activeElement))quick.replaceChildren(...commonActions(latest,true).childNodes);
      const prior=area.querySelector(".catalog-loading,.template-browser");
      if(prior&&!prior.contains(document.activeElement))prior.replaceWith(templatePicker(latest,{starter:true}));
    });
    return out;
  }
  async function versions(w){
    const path="v1/sandboxes/"+uuid(w.id);
    const still=panels.guard();
    const records=await request(path+"/versions");
    if(!still())return;
    check(records.id===w.id&&Array.isArray(records.items),"项目版本与当前沙箱不匹配。");
    const download=async v=>operations.run("下载项目版本 "+v.version,async()=>{
      const res=await request(path+"/versions/"+v.version,{stream:true,signal:AbortSignal.timeout(300000)});
      const blob=await res.blob();
      const sum=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",await blob.arrayBuffer())),b=>b.toString(16).padStart(2,"0")).join("");
      check(blob.size===v.bytes&&sum===v.sha256,"归档校验失败，已取消下载。");
      const a=element("a");a.download="sandbox-"+short(w.id)+"-v"+v.version+".tar.gz";a.href=URL.createObjectURL(blob);a.click();
      setTimeout(()=>URL.revokeObjectURL(a.href),30000);
    });
    const clone=async v=>{
      const name=field("副本名称",w.settings.name.slice(0,50)+"-副本","text",{maxLength:60});
      let key=ctx.key(),previous="";
      const form=ctx.form([element("p","复制版本 "+v.version+" 的文件、缓存与普通变量。副本默认离线，不会复制凭据引用或执行原启动命令。启动前不占计算配额。"),name],"创建副本",async()=>{
        const title=name.input.value.trim();
        check(title&&title!==w.settings.name,"请为副本指定新名称。");
        if(previous&&previous!==title)key=ctx.key();
        previous=title;
        const next=await operations.run("创建副本「"+title+"」",()=>request(path+"/clone",{method:"POST",key,
          body:{version:v.version,sha256:v.sha256,name:title},signal:AbortSignal.timeout(90000)}));
        check(next.id!==w.id&&next.name===title,"未确认副本身份，请刷新列表。");
        await panels.close();go(next.id);
      });
      openPanel("从保存版本创建副本",form);
    };
    const restore=async v=>{
      if(!await confirmAction("下次启动将使用版本 "+v.version+" 中的文件和缓存。","恢复版本"))return;
      const value=await operations.run("恢复文件版本 "+v.version,()=>request("v1/dev-workspaces/"+uuid(w.id)+"/restore",{
        method:"POST",body:{version:v.version,expected_version:records.version}}));
      check(value.id===w.id&&value.version===v.version,"未确认恢复结果。");
      await panels.close();await ctx.refresh();
    };
    const rows=records.items.map(v=>{
      check(Number.isSafeInteger(v.version)&&v.version>0&&/^[a-f0-9]{64}$/.test(v.sha256),"无效的归档记录。");
      return ["第 "+v.version+" 版"+(v.version===records.version?" · 当前":""),date(v.created_at),bytes(v.bytes),
        group("actions",button("下载",()=>download(v)),eligible()?button("创建副本",()=>clone(v)):null,
          eligible()&&!w.sandbox&&v.version!==records.version?button("恢复",()=>restore(v)):null)];
    });
    openPanel("保存记录 · "+w.settings.name,
      element("p",(records.history===0?"策略已暂停保存新版本。":records.history?"保留最近 "+records.history+" 个版本，含项目和缓存。":"包含项目和缓存。")+(w.sandbox?"停止后可以切换历史版本。":"恢复会保留原记录，并在下次打开时生成一个新版本。")),
      table(["版本","保存时间","大小","操作"],rows,"还没有保存版本。启动后点击「保存版本」即可创建。"));
  }
  async function archives(){
    const {rows:all,used,archiveLimit,archiveRemaining,archiveMax,history,diskTasks}=await inventory();
    const rows=ctx.flow?ctx.flow.filter(all):all;
    const managed=rows.filter(r=>r.mode==="files"&&!r.viewer);
    const items=managed.map(r=>[r.name,r.work.version?"版本 "+r.work.version:"未保存",date(r.work.saved_at),badge(r.state),
      group("actions",button("历史版本",()=>versions(r.work)),
        button(r.state==="running"?"打开项目":"启动沙箱",()=>r.state==="running"?go(r.id):act(r,"open")))]);
    return [group("wb-usage",icon("folder"),element("strong","项目归档用量"),element("span","我的归档 "+bytes(used)),element("span","有效上限 "+bytes(archiveLimit)),archiveRemaining!=null?element("span","共享余量 "+bytes(archiveRemaining)):null),group("section-title",element("h2","项目归档"),element("small",(history===0?"暂停保存新版本。":history?"默认保留最近 "+history+" 版，具体以模板策略为准。":"")+(archiveMax?"单个压缩包最多 "+bytes(archiveMax)+"。":"")+"包含项目和依赖缓存。")),
      table(["沙箱","选中版本","保存时间","状态","操作"],items,"保存项目文件后，可在这里切换历史版本。"),ctx.health.workflow?links("前往快照管理","snapshots"):taskList(ctx,diskTasks,"points",rows)].filter(Boolean);
  }
  async function volumes(){
    const center=ctx.center();
    return center.volumeView();
  }
  async function storage(){
    if(!ctx.health.shared_control)return ctx.center().fileCenter();
    if(ctx.flow)return ctx.flow.storage();
    const [items,data]=await Promise.all([ctx.access?.personal?[]:optional(ctx.collection("v1/artifacts")),inventory()]);
    if(ctx.access?.personal){
      for(const r of data.rows)if(r.box){
        const own=await optional(ctx.collection("v1/artifacts?sandbox_id="+uuid(r.box.id)));
        items.push(...(own||[]));
      }
    }
    const outputs=(items||[]).filter(a=>a.state==="available");
    const active=data.rows.filter(r=>r.state==="running"&&r.box&&!r.viewer);
    const summary=group("wb-usage",icon("folder"),element("strong","已保存制品"),
      element("span",outputs.length+" 个"),element("span",bytes(outputs.reduce((n,a)=>n+a.size_bytes,0))),
      element("small","源沙箱删除后仍可取回，直至单独删除。"));
    const download=async a=>{
      const res=await request("v1/artifacts/"+uuid(a.id)+"/content",{stream:true});
      const blob=await res.blob(),hash=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",await blob.arrayBuffer())),b=>b.toString(16).padStart(2,"0")).join("");
      check(hash===a.sha256&&blob.size===a.size_bytes,"结果校验失败。");
      const link=element("a");link.download=a.name||a.id;link.href=URL.createObjectURL(blob);link.click();
      setTimeout(()=>URL.revokeObjectURL(link.href),30000);notice("已校验并下载");
    };
    return [summary,table(["制品","来源","大小","保存时间","操作"],outputs.map(a=>[a.name||short(a.id),
      data.rows.find(r=>r.box?.id===a.sandbox_id)?.name||short(a.sandbox_id),bytes(a.size_bytes),date(a.created_at),
      group("actions",button("下载",()=>download(a)),can("write")?button("删除",async()=>{
        if(!await confirmAction("将删除制品 "+a.name+"，此操作无法撤销。","删除制品"))return;
        const op=await ctx.remove("v1/artifacts/"+uuid(a.id));
        if(op?.id)await ctx.operation(op);
        await ctx.refresh();notice("制品已删除");
      },"danger"):null)]),items?"从沙箱的文件面板选择「存为制品」，即可在这里下载。":"当前令牌不能列出制品。"),
      element("h2","运行中的文件目录"),table(["沙箱","保存方式","文件"],active.map(r=>[r.name,storageNames[r.mode],
        group("actions",button("打开文件",()=>go(r.id,"editor")),button("跨沙箱复制",()=>ctx.files(r.box,r.work&&r.mode!=="memory"?"project":".")))]),
        "打开沙箱后可浏览、复制和下载文件。")];
  }
  function templatePicker(catalog,{starter=false}={}){
    const holder=group(starter?"template-browser template-preview":"template-browser");
    const order=["base","python","nodejs","rust","vscode","ai-coding","browser","data-analysis","office"];
    const categories=[
      ["dev","开发环境"],["windows","Windows 桌面"],["desktop","Linux 桌面"],["other","其他环境"]
    ];
    const entries=catalog.environments.map(opt=>{
      const kind=opt.qemu?opt.os==="windows"?"windows":"other":"dev";
      const title=opt.title||environmentNames[opt.name]||opt.name;
      return {opt,kind,title,priority:order.indexOf(opt.name)};
    });
    const linux=catalog.environments.find(opt=>!opt.qemu&&opt.name==="base"&&opt.hibernate);
    if(linux)entries.push({opt:linux,kind:"desktop",title:"Linux 图形桌面",priority:-1});
    const filter=starter?starterFilter:templateFilter;
    const search=finder("搜索模板","搜索名称、系统、版本或 ID",filter.query);
    const families=windowsGroups(catalog.environments);
    const family=select("Windows 系统",families.choices);
    family.label.className="family-select";
    family.input.required=false;
    if(!families.choices.some(([v])=>v===filter.family))filter.family="";
    family.input.value=filter.family;
    family.input.onchange=()=>{filter.family=family.input.value;render()};
    const tabs=[["all","全部"],...categories.filter(([id])=>entries.some(e=>e.kind===id))];
    if(!tabs.some(([id])=>filter.kind===id))filter.kind=tabs[1]?.[0]||"all";
    const content=group("catalog-results");
    const result=element("small");result.setAttribute("role","status");
    const choices=filters(ctx,"模板类型",tabs.map(([k,label])=>[k,label,k==="all"?null:entries.filter(t=>t.kind===k).length]),
      filter.kind,value=>{filter.kind=value;render()});
    const toolbar=group("catalog-toolbar",choices.node,family.label,search.label);
    const heading=group("section-title",element("h2",starter?"按模板新建":"环境模板"),result);
    if(starter)heading.append(links("打开模板库","templates"));
    else if(admin())heading.append(links("管理系统镜像","images"));
    holder.append(heading,toolbar,content);
    function tile({opt,kind,title}){
      const native=kind==="desktop";
      const use=button("使用模板",()=>native?launch("desktop"):
        launch(kind==="windows"?"windows":"develop",{environment:opt.name,desktop:!!opt.qemu}),"template-use");
      use.disabled=!catalog.can_create||!opt.ready;
      const info=group("wb-title",element("h3",title));
      const identity=group("wb-identity",labelFor(kind==="windows"?"windows":native||opt.qemu?"desktop":opt.name),info);
      const meta=group("template-meta");
      if(opt.qemu){
        const version=element("span",versionText(opt),"template-version");
        const id=opt.version_id||opt.name.slice(5);
        version.title=id;
        meta.append(version,element("small","ID "+short(id)));
        info.append(meta);
      }else{
        info.append(element("small",native?"XFCE · 可休眠":recipes.find(([key])=>key===opt.name)?.[1]||"Shell · 常用命令"));
      }
      const capabilities=[];
      if(!opt.ready)capabilities.push("暂不可用");
      else if(!catalog.can_create)capabilities.push("仅可查看");
      else if(native)capabilities.push("图形桌面");
      else if(opt.qemu){
        capabilities.push(opt.managed?"终端 · 桌面":"仅桌面");
        if(!opt.managed&&(!opt.desktop_web||!catalog.can_network))capabilities.push("仅离线");
        if(opt.hibernate)capabilities.push("可休眠");
        if(opt.project_disk)capabilities.push("项目盘");
        if(opt.assigned&&opt.can_snapshot)capabilities.push("可打快照");
      }else capabilities.push(opt.desktop?"终端 · 桌面":"终端");
      if(use.disabled)use.title=opt.ready?"当前账号无创建权限":"当前模板不可用";
      if(starter){
        use.replaceChildren(identity,icon("next"));
        use.className="template-shortcut";
        use.dataset.kind=kind;
        if(use.disabled)info.append(element("small",capabilities[0]));
        return use;
      }
      const entry=group("box wb-template template-entry",identity,group("row",element("small",capabilities.join(" · ")),use));
      entry.dataset.kind=kind;
      use.setAttribute("aria-description",title+(opt.qemu?" · "+versionText(opt):""));
      if(!use.disabled)entry.classList.add("selectable");
      return entry;
    }
    function render(){
      family.label.hidden=filter.kind!=="windows"||!families.choices.length;
      const found=entries.filter(({opt,title,kind})=>(filter.kind==="all"||filter.kind===kind)&&
        (family.label.hidden||families.match(opt,filter.family))&&matchesEnvironment(filter.query,
        title,opt.name,opt.image_version,opt.version_id,kind==="windows"?"Windows 桌面":kind==="desktop"?"Linux XFCE 桌面":"",
        opt.project_disk?"项目盘":"",opt.hibernate?"休眠":"",recipes.find(([k])=>k===opt.name)?.[1]));
      choices.apply(filter.kind);
      result.textContent=filter.query?"找到 "+found.length+" 个模板":"";
      content.replaceChildren();
      if(!found.length){
        content.append(group("box catalog-empty",icon("search"),element("strong",entries.length?"没有匹配的模板":"暂无授权模板"),
          entries.length?button("清除筛选",()=>{filter.query=search.input.value=filter.family=family.input.value="";filter.kind="all";render();search.input.focus()}):element("small","请联系管理员确认模板授权。")));
        return;
      }
      for(const [kind,label] of categories){
        const items=found.filter(t=>t.kind===kind).sort((a,b)=>
          Number(b.opt.ready)-Number(a.opt.ready)||a.priority-b.priority||
          a.title.localeCompare(b.title,"zh-CN",{numeric:true})||String(b.opt.image_version||"").localeCompare(String(a.opt.image_version||""),"zh-CN",{numeric:true}));
        if(!items.length)continue;
        const grid=group("template-catalog");
        if(filter.kind==="all")content.append(group("catalog-subtitle",element("h3",label),element("small",String(items.length))));
        for(const entry of items)grid.append(tile(entry));
        content.append(grid);
      }
    }
    search.input.oninput=()=>{
      if(starter&&!filter.query&&filter.kind==="dev"&&search.input.value)filter.kind="all";
      filter.query=search.input.value;
      render();
    };
    render();
    return holder;
  }
  async function templates(){
    if(!ctx.health.shared_control)return ctx.legacyTemplates();
    if(!grant())return [group("box wb-stack",element("h2","此密钥只允许访问指定实例"),links("打开已授权的沙箱","sandboxes"))];
    const catalog=await readCatalog();
    const saved=await optional(savedTemplates(ctx,catalog));
    login.throwIfAborted();
    const picker=templatePicker(catalog);
    if(ctx.flow?.teams)return ctx.flow.teams.environment(catalog,picker,saved);
    if(!saved?.length)return [picker];
    const custom=group("saved-template-groups",...saved);
    custom.id="saved-templates";
    const jump=button("我的与团队模板",()=>{
      custom.querySelector("h2")?.focus();custom.scrollIntoView({block:"start"});
    },"wb-link");
    for(const title of custom.querySelectorAll("h2"))title.tabIndex=-1;
    picker.firstChild.append(jump);
    return [picker,custom];
  }
  async function images(){
    const records=ctx.health.instances.flatMap(m=>[...Object.entries(m.images||{}),...Object.entries(m.catalog||{})]);
    const {imageManager}=await import("./qemu.js");
    return [await imageManager(ctx),element("h2","已安装的运行环境"),element("p","以下版本由安装清单锁定。申请沙箱时只需要选择环境。"),
      table(["环境","镜像摘要","操作"],records.map(([name,v])=>[environmentNames[name]||({"kubernetes-gvisor":"基础命令","local-firecracker":"可休眠桌面"})[name]||name,
        element("code",v),ctx.copyButton("复制引用",v)])),ctx.runtimeTable()];
  }
  function preferences(){
    const interval=select("列表自动刷新",[[0,"仅手动刷新"],[15,"每 15 秒"],[30,"每 30 秒"],[60,"每分钟"]]);
    interval.input.value=String(ctx.interval);
    interval.input.onchange=()=>{ctx.setIntervalSeconds(Number(interval.input.value));notice("刷新间隔已更新")};
    return [group("box wb-stack",element("strong","当前连接"),element("code",ctx.root.href),interval.label,
      element("small","进行中的任务会单独更新，切换页面不会取消操作。"))];
  }
  function account(){
    openPanel("帮助与偏好设置",...preferences(),group("actions",ctx.access?.personal?button("修改密码",()=>document.getElementById("userIdentity").click()):links("Agent 接入","skill"),links("模板库","templates"),
      admin()?links("系统管理","overview"):null),element("small","关闭页面不等于停止沙箱。有效期结束前请保存项目或休眠。"));
  }
  async function integrations(nodes){
    if(nodes[1]?.tagName==="DETAILS")nodes[1].lastElementChild.prepend(agentConnect(ctx));
    if(ctx.health.agent_pairing===1&&admin())nodes.splice(1,0,await agentStatus(ctx).catch(()=>group("box","授权状态暂不可用，请刷新重试。")));
    return nodes;
  }
  let unload;
  function dispose(){
    generation++;active?.dispose();active=null;requested=null;
    if(unload)window.removeEventListener("beforeunload",unload);
  }
  async function approveNavigation(route){
    if(!active||route===active.route||!active.dirty())return true;
    const before=active;
    if(await before.guardDirty())return active===before;
    if(active===before)history.replaceState(null,"","#"+before.route);
    return false;
  }
  function leaveUnless(route){
    if(!active||active.route===route)return;
    active.dispose();active=null;generation++;
  }
  async function detail(){
    const [_,id,preferred]=location.hash.slice(1).split("/");
    const stamp=++generation;
    const {rows}=await inventory();
    if(stamp!==generation||!connected())return [];
    const record=rows.find(r=>r.id===uuid(id)||r.box?.id===id);
    if(!record)return [group("box wb-stack",element("p","找不到此沙箱，可能已经移除或无权访问。"),links("返回沙箱","sandboxes"))];
    if(record.job||record.unassigned||record.brokenDisk)return [group("box wb-stack",element("p",record.job?"正在处理磁盘，完成后才能启动。":record.unassigned?"此版本已停止授权，请联系管理员。":"工作盘未准备成功，请到任务页重试。"),links("返回沙箱","sandboxes"))];
    requested=record;
    if(active?.id===record.id&&active.dirty()&&(active.sid!==record.box?.id||active.state!==record.state)){
      notice("运行实例已变化。请先复制尚未保存的修改，然后重新打开沙箱。",true);
      return [active.node];
    }
    if(active&&active.id===record.id&&active.sid===record.box?.id&&active.state===record.state){
      active.update(record);
      return [active.node];
    }
    active?.dispose();
    active=sandboxDesk(ctx,record,preferred);
    active.route=location.hash.slice(1);
    return [active.node];
  }
  function mounted(route){
    if(active?.route===route&&requested){
      document.getElementById("heading").textContent=requested.name;
      active.mount();
    }
  }
  unload=e=>{if(active?.dirty()){e.preventDefault();e.returnValue=true}};
  window.addEventListener("beforeunload",unload);
  Object.assign(ctx,{go,toList,approveNavigation,can,admin,exec,refreshIfHome,config,act,connect,devTools,versions,vars,hasViewer,inventory,launch,optional});
  return {context:ctx,inspectDisk:job=>inspectDisk(ctx,job),list,inventory,recovery,storage,archives,volumes,templates,images,network:()=>networkPage(ctx),connections:()=>connectionPage(ctx),preferences,account,integrations,installer:()=>agentInstaller(ctx),detail,create:launch,approveNavigation,leaveUnless,mounted,dispose};
}
