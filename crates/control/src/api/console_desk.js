// Interactive sandbox detail. Each running terminal owns an independent session.
import {element,group,badge,short,date,bytes,table,select} from "./ui.js";
import {icon,tabControl} from "./navigation.js";
import {projectTools} from "./source.js";
import {explorer} from "./explorer.js";
import {desktopConnection} from "./reconnect.js";

// The operational state controls permitted actions. The three observation
// labels explain what the worker has actually seen during the current boot.
export function vmSignals(row,compact=false){
  if(!row.vm||!["running","starting","pending","preparing","unknown","restarting"].includes(row.state))return null;
  const node=group(compact?"wb-title vm-state":"vm-signals");
  if(!compact)node.setAttribute("role","status");
  let previous="";
  node.update=(binding)=>{
    const v=binding?.vm_status;
    const machine={running:"虚拟机运行中",starting:"虚拟机启动中",stopped:"虚拟机已停止"}[v?.machine]||"虚拟机状态未确认";
    const display={disabled:"未启用桌面",verified:"显示已验证",waiting:"等待显示",unknown:"显示未确认"}[v?.display]||"显示未确认";
    const guest={waiting:"等待客体服务",agent_ready:"系统就绪 · 可执行命令",guest_agent_connected:"系统服务已响应",unverified:"系统未确认"}[v?.guest]||"系统未确认";
    const message=v?.guest==="agent_ready"?"客体服务已响应，登录状态请在桌面确认。":
      v?.guest==="guest_agent_connected"?"QEMU 客体代理已连接，登录状态请在桌面确认。":
      v?.guest==="waiting"?"正在等待客体服务响应，暂时不能执行命令。":
      v?.display==="verified"?"可以连接桌面查看启动进度，系统是否已登录需在桌面确认。":"等待最新的虚拟机和系统状态。";
    const key=[machine,display,guest,message].join("/");
    node.title=(v?.observed_at?"最近检查 "+date(v.observed_at)+" · ":"")+message;
    if(previous===key)return;
    previous=key;
    const tag=(label,confirmed,busy)=>element("span",label,"badge "+(confirmed?"good":busy?"waiting in-progress":"waiting"));
    const vm=tag(machine,v?.machine==="running",v?.machine==="starting");
    if(compact){
      node.replaceChildren(vm,element("small",[display,guest].join(" · ")));
    }else{
      node.replaceChildren(vm,tag(display,v?.display==="verified",v?.display==="waiting"),
        tag(guest,["agent_ready","guest_agent_connected"].includes(v?.guest),v?.guest==="waiting"),element("small",message));
    }
  };
  node.update(row.binding);
  return node;
}

function linkedButton(ctx,title,glyph,fn,cls=""){
  const button=ctx.button(title,fn,"wb-icon "+cls);
  button.prepend(icon(glyph));
  return button;
}

function terminals(ctx,r,pane){
  const {button,notice,login,userMessage}=ctx;
  const list=group("session-tabs"),display=group("session-display");
  let stopped=false,number=0,live=null;
  const slots=new Set();
  const plus=linkedButton(ctx,"添加终端","plus",spawn,"wb-link");
  pane.append(group("session-toolbar",list,plus),display);
  function switchTo(slot){
    live=slot;
    for(const s of slots){
      s.container.hidden=s!==slot;
      s.title.setAttribute("aria-pressed",String(s===slot));
    }
    slot.focus?.();
  }
  async function close(slot,selectNext=true){
    if(!slots.has(slot))return;
    slots.delete(slot);
    slot.closed=true;slot.pill.remove();slot.container.remove();
    if(live===slot)live=null;
    if(selectNext&&!live){
      if(slots.size)switchTo([...slots].at(-1));
      else display.replaceChildren(group("idle-terminal",element("p","终端已关闭，沙箱仍在运行。"),
        button("打开终端",spawn)));
    }
    plus.disabled=false;
    await slot.cleanup?.();
  }
  async function spawn(){
    if(stopped)return;
    const max=r.graphical&&r.box.profile==="kubernetes-gvisor"?3:4;
    if(slots.size>=max){notice("当前沙箱可同时打开 "+max+" 个终端。请先关闭空闲终端。",true);return}
    if(!slots.size)display.replaceChildren();
    const slot={container:group("term-embedded"),closed:false};
    const title="终端 "+(++number);
    slot.title=button(title,()=>switchTo(slot));
    const closeButton=button("",()=>close(slot),"wb-close");
    closeButton.append(icon("close"));closeButton.setAttribute("aria-label","关闭"+title);
    slot.pill=group("session-pill",slot.title,closeButton);
    list.append(slot.pill);display.append(slot.container);
    slots.add(slot);switchTo(slot);
    try{
      await ctx.terminal(r.box,r.environment,{
        container:slot.container,onClose(fn){slot.cleanup=fn;if(slot.closed||stopped)fn().catch(()=>{});},
        focus(fn){slot.focus=fn},isClosed:()=>slot.closed||stopped,isVisible:()=>live===slot&&!pane.hidden
      });
    }catch(error){
      if(slot.closed||login.aborted)return;
      slot.container.replaceChildren(group("box wb-stack",element("p",userMessage(error),"error"),
        button("重新连接",async()=>{await close(slot);await spawn()})));
    }
  }
  return {show(){if(!slots.size&&!number)spawn();else live?.focus?.()},
    async closeAll(){await Promise.all([...slots].map(s=>close(s,false)))},
    dispose(){stopped=true;for(const slot of slots)close(slot,false).catch(()=>{})}};
}

function displayPanel(ctx,r,pane){
  const {button,request}=ctx;
  const host=group("rfb-screen");
  const status=element("span","尚未连接","term-state");
  status.setAttribute("role","status");
  const retry=element("button","立即重连");
  retry.type="button";retry.hidden=true;
  const input=element("button","切换为只读");
  input.type="button";input.disabled=true;
  const enabled=!!r.work?.vm?.desktop_tools&&ctx.can("write")&&ctx.can("execute");
  const external=button("新窗口与录像",()=>ctx.desktopAction(r.desktop,"connect",enabled));
  const full=button("全屏",async()=>{if(document.fullscreenElement)await document.exitFullscreen();else await pane.requestFullscreen()});
  pane.append(group("row desktop-toolbar",status,group("actions",input,retry,external,document.fullscreenEnabled?full:null)),host);
  const wid=ctx.uuid(r.desktop.workspace_id),base="v1/workspaces/"+wid+"/desktop",path=base+"/"+r.desktop.generation+"/";
  const socket=new URL(path+"socket",ctx.root);
  socket.protocol=ctx.root.protocol==="https:"?"wss:":"ws:";
  const connection=desktopConnection({host,status,input,retry,viewer:new URL(path+"viewer",ctx.root),socket,
    exchange:new URL(path+"exchange",ctx.root),assets:new URL("desktop-assets/novnc/core/rfb.js",ctx.root),signal:ctx.login,vm:r.vm,
    connected(){if(!r.vm)status.textContent="已连接"},
    async issue(signal){
      let current;
      try{current=await request(base,{signal})}
      catch(error){
        if(error.status===409){
          const observed=await request(base+"-state",{signal});
          if(observed.phase!=="active"||observed.sandbox_id!==r.box.id||observed.generation!==r.desktop.generation)
            throw Object.assign(new Error(),{inactive:true});
        }
        throw error;
      }
      signal.throwIfAborted();
      if(current.workspace_id!==wid||current.sandbox_id!==r.box.id||current.generation!==r.desktop.generation||
        (current.transport&&current.transport!=="novnc"))throw Object.assign(new Error(),{inactive:true});
      return (await request(path+"tickets",{method:"POST",signal})).ticket;
    }});
  let tools,closed=false;
  if(enabled)import("./desktop_tools.js").then(({mountTools,desktopClient})=>{
    if(!closed&&!ctx.login.aborted)tools=mountTools(host,input,desktopClient(request,ctx.uuid(r.box.id)),connection.writable);
  }).catch(()=>{if(!closed)pane.append(element("p","桌面工具加载失败，请刷新后重试。","error"))});
  return {show:connection.show,dispose(){closed=true;tools?.dispose();connection.dispose()}};
}

function previews(ctx,r,pane){
  const box=r.box,path="v1/sandboxes/"+box.id;
  let running=false,ended=false,last="";
  const name={80:"HTTP",3000:"Web",5173:"Vite",8000:"HTTP",8080:"HTTP",8787:"VS Code",8888:"Jupyter"};
  const ports=group("wb-stack");
  const actions=group("actions",ctx.button("刷新端口",()=>poll(true)),ctx.button("链接与分享",()=>ctx.previewServices({...box,devWorkspace:!!r.work})));
  pane.append(group("row",element("h3","运行中的服务"),actions),ports);
  async function open(port){
    const tab=window.open("about:blank","_blank");
    ctx.check(tab,"浏览器拦截了新标签页，请允许弹窗。");tab.opener=null;
    try{
      const grant=await ctx.post(path+"/interactive-previews",{port,ttl_seconds:600});
      const u=new URL(grant.url);
      ctx.check(u.protocol===ctx.root.protocol&&(u.hostname===ctx.root.hostname||ctx.root.hostname==="localhost"&&u.hostname==="127.0.0.1")&&u.origin!==ctx.root.origin&&Number(u.port)>=1024&&
        !u.username&&!u.password&&u.pathname==="/_goldenhoop/open"&&/^#[a-f0-9]{64}$/.test(u.hash),"预览地址不可信。");
      if(ended||ctx.login.aborted||tab.closed){
        tab.close();if(!ctx.login.aborted)await ctx.remove(path+"/interactive-previews/"+ctx.uuid(grant.id));return;
      }
      tab.location.replace(u.href);
      ctx.notice("交互预览已打开，链接有效期为 10 分钟。");
    }catch(error){tab.close();throw error}
  }
  async function poll(force=false){
    if(ended||running||document.hidden||ctx.login.aborted)return;
    running=true;
    try{
      const data=await ctx.post(path+"/preview",{action:"ports"});
      if(ended)return;
      ctx.check(data.kind==="ports"&&Array.isArray(data.ports),"未返回端口列表。");
      const visible=data.ports.filter(v=>Number.isInteger(v)&&v>=1024&&v<=65535&&![31808,31809,5900].includes(v));
      const hash=visible.join();
      if(!force&&hash===last&&ports.childNodes.length)return;
      const rows=visible.map(port=>[String(port),name[port]||"应用服务",ctx.button("打开应用",()=>open(port),"terminal-action")]);
      ports.replaceChildren(table(["端口","服务","访问"],rows,"尚未发现服务。启动应用后，新端口会自动出现在这里。"));
      if(last!==hash&&visible.length&&pane.hidden)ctx.notice("发现运行中的端口 "+visible.slice(0,3).join("、")+"，可在「预览」中打开。");
      last=hash;
    }catch(error){
      if(!ended){ports.replaceChildren(element("p",ctx.userMessage(error),"error"));last="retry"}
    }finally{running=false}
  }
  return {poll,dispose(){ended=true}};
}

export function sandboxDesk(ctx,current,preferred){
  let r=current,alive=true,started=false,taskTimer=null,secondTimer=null;
  const {button,can,admin,openPanel,check,notice}=ctx;
  const node=group("wb-stack sandbox-desk");
  const back=linkedButton(ctx,"我的沙箱","arrow",async()=>{if(!files||await files.dirtyGuard())ctx.toList()},"wb-link");
  const signals=vmSignals(r);
  const head=group("desk-lead",back,signals?null:badge(r.state),
    element("small",(ctx.environmentNames[r.environment]||r.environment)+" · "+(r.graphical?"图形桌面 · ":"")+(r.mode==="memory"?"可休眠":r.mode==="files"?"保留项目":r.mode==="volume"?"持久卷":r.mode==="machine"?"保留整机磁盘":"临时使用")));
  const action=group("actions");
  const run=r.state==="running"&&r.box?.state==="running";
  if(run&&!r.viewer&&can("execute"))action.append(linkedButton(ctx,"连接 Agent","plug",()=>ctx.connect(r),"terminal-action"));
  action.append(linkedButton(ctx,"设置","settings",()=>ctx.config(r)));
  if(run&&r.viewer&&ctx.flow?.teams&&r.work&&!r.unassigned&&can("write")&&r.binding)action.append(linkedButton(ctx,"共享","share",()=>ctx.flow.teams.offer("desktop",r.id,r.name,r.binding.generation,r.work.space||ctx.flow.home.personal),"team-share"));
  if(run&&r.viewer&&r.work?.vm?.project_mib&&ctx.flow?.teams&&!r.unassigned&&can("execute"))action.append(linkedButton(ctx,"数据盘","folder",()=>ctx.flow.drive(r)));
  if(run&&!r.viewer&&r.work&&ctx.flow?.teams&&can("write"))action.append(button("保存配置模板",async()=>{const mod=await import("./configs.js");return mod.publishPreset(ctx,r)}));
  if(run&&ctx.flow&&can("write")&&r.work&&!r.unassigned)action.append(button("文件与存储",()=>ctx.flow.filesFor(r)));
  if(run&&can("write")){
    if(r.mode==="machine")action.append(button("停止并保留磁盘",()=>ctx.act(r,"close")));
    if(r.mode==="files")action.append(button(r.work?.vm?.project_mib?"停止并保留项目盘":"保存并停止",()=>ctx.act(r,"close")));
    if(r.mode==="memory")action.append(button("休眠",()=>ctx.act(r,"hibernate")));
    if(r.mode==="temporary")action.append(button("停止并删除",()=>ctx.act(r,"terminate"),"danger"));
  }
  const alert=group("desk-alerts");
  node.append(group("row desk-tools",head,action));
  if(signals)node.append(signals);
  const projectHint=r.work?.vm?.project_mib?element("small","项目盘 GH-Projects · "+bytes(r.work.vm.project_mib*2**20)+"。请将项目和依赖放在此盘，停止后系统盘和公共桌面会重置。","flow-info"):null;
  const clock=element("time",null,"remaining");
  clock.setAttribute("role","timer");
  const renew=button("续期",extendLease);
  renew.hidden=!(r.vm&&r.binding&&!r.unassigned&&!r.work?.warm_pool&&can("write")&&can("execute"));
  const endTime=element("span");
  const remaining=()=>Math.max(0,Math.ceil((Date.parse(r.expires)-Date.now()-(r.clockOffset||0))/1000));
  function tick(){
    if(!alive||!r.expires)return;
    const left=remaining(),pad=n=>String(n).padStart(2,"0");
    clock.textContent=left?"剩余 "+[Math.floor(left/3600),Math.floor(left%3600/60),left%60].map(pad).join(":"):"到期 · 等待核对";
    clock.classList.toggle("expiring",left<=1800);clock.dateTime=r.expires;clock.title="到期 "+date(r.expires);
    if(!renew.hasAttribute("aria-busy"))renew.disabled=left<=5;
    endTime.textContent=clock.title;
  }
  if(run&&r.expires){
    node.append(group("lease-strip",projectHint,group("lease-tools",clock,renew)));tick();
  }else if(projectHint)node.append(projectHint);
  async function extendLease(){
    const original=r,guard=ctx.panels.guard();
    const catalog=await ctx.request(ctx.flow?.catalog(r.work?.space||null)||"v1/sandboxes/catalog");
    if(!alive||!guard())return;
    const entry=catalog.environments.find(e=>e.name===original.environment);
    check(entry?.ready,"此模板当前不可用，请核对授权。");
    const max=Math.min(86400,entry.capacity?.limits?.ttl_seconds??86400,ctx.profile(original.box.profile)?.max_ttl_seconds??86400);
    const cap=Math.floor((Date.parse(original.box.created_at)-Date.parse(original.expires))/1000+max);
    check(Number.isFinite(cap),"未取得本次启动时间，请刷新后重试。");
    if(cap<60)return openPanel("续期",element("p","本次运行已达到当前策略的时长上限。请在到期前保存需要保留的内容。"));
    const fmt=n=>n%3600?Math.floor(n/60)+" 分钟":n/3600+" 小时";
    const periods=[...new Set([900,1800,3600,7200,14400,28800,Math.floor(cap/60)*60])].filter(n=>n<=cap).sort((a,b)=>a-b);
    const span=select("延长时间",periods.map(n=>[String(n),fmt(n)]));
    if(periods.includes(3600))span.input.value="3600";
    const preview=element("strong");
    preview.setAttribute("role","status");
    const until=()=>Date.parse(original.expires)+Number(span.input.value)*1000;
    span.input.onchange=()=>preview.textContent="续期后 "+date(until())+" 到期";
    span.input.onchange();
    const panel=ctx.form([element("p","当前到期时间 "+date(original.expires)),span,preview,
      element("small","从当前到期时间延长，不重启桌面。下次启动仍使用原设置。")],"确认续期",async()=>{
      const prior=ctx.panels.current(), seconds=Number(span.input.value), expected=until();
      check(alive&&original.box.id===r.box?.id&&r.binding.generation===original.binding.generation,"运行实例已变化，请重新核对。");
      let receipt;
      try{
        receipt=await ctx.request("v1/sandboxes/"+ctx.uuid(original.id)+"/renew",{method:"POST",body:{
          sandbox_id:original.box.id,generation:original.binding.generation,expires_at:original.expires,seconds}});
      }catch(e){
        if(e.status===409)throw new Error("实例或到期时间已变化，请刷新后核对。");
        if(e.status===429)throw new Error("已超过当前时长上限，请减少续期时间。");
        throw e;
      }
      check(receipt.id===original.id&&receipt.sandbox_id===original.box.id&&receipt.generation===original.binding.generation&&Date.parse(receipt.expires_at)===expected,"未核实新的到期时间，请刷新确认。");
      if(!alive)return;
      r.expires=r.box.expires_at=receipt.expires_at;tick();
      if(ctx.panels.current()===prior)await ctx.panels.close();
      notice("已续期，新的到期时间为 "+date(receipt.expires_at));
    });
    openPanel("续期 · "+r.name,panel);
  }
  node.append(alert);
  let files,terminal,desktop,preview;
  const view={id:r.id,sid:r.box?.id,state:r.state,node,update(next){r=next;signals?.update(next.binding);tick();},dirty:()=>!!files?.dirty(),guardDirty:()=>files?.dirtyGuard()??true,prepareLeave:async()=>{
    if(!files){desktop?.dispose();return true;}
    if(!await files.dirtyGuard())return false;
    desktop?.dispose();
    await terminal?.closeAll();
    return true;
  },dispose(){
    if(!alive)return;
    alive=false;clearInterval(taskTimer);clearInterval(secondTimer);files?.dispose();terminal?.dispose();desktop?.dispose();preview?.dispose();
  }};
  if(!run){
    const body=group("box wb-stack",element("h2",r.name),badge(r.state));
    if(r.state==="stopped"&&can("write"))body.append(element("p","启动后可继续使用已保存的文件。"),button("启动沙箱",()=>ctx.act(r,"open"),"primary"));
    else if(r.state==="hibernated"&&can("write"))body.append(element("p","程序和文件已保存，可从休眠处继续。"),button("唤醒沙箱",()=>ctx.act(r,"resume"),"primary"));
    else body.append(element("p",r.box?.reason||(signals?"正在核对虚拟机和显示状态。":"此实例暂不可操作，请查看运行记录。")),button("刷新状态",()=>ctx.refresh()));
    node.append(body);
    view.mount=()=>{
      if(!signals||started)return;
      started=true;
      taskTimer=setInterval(()=>{if(alive&&!document.hidden&&!ctx.login.aborted)ctx.refresh()},5000);
    };
    return view;
  }
  const ui=group("work-split");
  const right=group("workspace-area");
  const panes=new Map();
  const pages=[];
  const add=(key,name)=>{pages.push([key,name]);const p=group("desk-pane pane-"+key);panes.set(key,p);return p};
  const term=can("execute")&&ctx.capable(r.box,"commands")?add("terminal","终端"):null;
  const editor=r.viewer?null:add("editor","编辑器");
  const graph=ctx.hasViewer(r)&&can("execute")?add("desktop","桌面"):null;
  const port=can("execute")&&["kubernetes-qemu","kubernetes-gvisor","kubernetes-kata","local-gvisor","local-runc-dev"].includes(r.box.profile)?add("preview","预览"):null;
  if(!pages.length){node.append(group("box empty",element("p","桌面暂时无法连接。请检查执行权限及实例状态。"),button("刷新",()=>ctx.refresh())));view.mount=()=>{};return view}
  let activeTab=panes.has(preferred)?preferred:pages[0][0];
  const tabs=tabControl("沙箱工具",pages,activate);
  const toggle=linkedButton(ctx,"文件","folder",()=>{
    const hidden=ui.classList.toggle("no-files");
    toggle.setAttribute("aria-expanded",String(!hidden));
  });
  toggle.setAttribute("aria-expanded","true");
  function activate(id){
    activeTab=id;tabs.select(id);
    for(const [k,v] of panes)v.hidden=k!==id;
    if(id==="terminal")terminal?.show();
    if(id==="desktop")desktop?.show();
    if(id==="preview")preview?.poll(true);
  }
  if(editor)files=explorer(ctx,r,()=>activate("editor"));
  if(files&&r.binding&&r.mode==="files"&&can("write")&&can("execute"))files.side.append(projectTools(ctx,r,files));
  if(term)terminal=terminals(ctx,r,term);
  if(graph)desktop=displayPanel(ctx,r,graph);
  if(port)preview=previews(ctx,r,port);
  const extra=group("actions",editor?toggle:null);
  if(r.environment==="vscode"&&r.work)extra.append(button("打开 VS Code",async()=>(await ctx.devTools()).editor(r.work)));
  if(r.work&&!r.unassigned&&(r.network==="allowlist"||r.work.vm?.desktop_web)&&can("network"))
    extra.append(button("联网管理",async()=>(await ctx.devTools()).manageNetwork(r.work)));
  right.append(group("row desk-tabs",tabs.tabs,extra));
  for(const [k,v] of panes){tabs.bind(k,v);v.hidden=k!==activeTab;right.append(v)}
  if(editor){editor.append(files.editor);ui.append(files.side)}else ui.classList.add("no-files");
  ui.append(right);node.append(ui);
  const commands=group("actions");
  const cap=r.resources;
  const monitor=group("desk-status",element("span",cap?cap.cpu_millis/1000+" 核 · "+bytes(cap.memory_bytes):"资源待确认"),
    r.work?.workspace_mib?element("span","工作目录 "+bytes(r.work.workspace_mib*2**20)):null,
    r.expires?endTime:null,
    r.work?.saved_at?element("span","保存于 "+date(r.work.saved_at)):null);
  if(can("execute")&&!r.viewer)commands.append(button("新建任务",()=>ctx.jobs.submit(r.box)));
  commands.append(button("执行日志",()=>ctx.executionLog(r.box)),button("任务时间线",()=>ctx.timeline(r.box.id,r.box.profile)));
  if(port)commands.append(button("端口",()=>activate("preview")));
  if(can("write")&&r.work&&r.mode!=="memory"){
    if(!r.viewer&&r.mode==="files")commands.append(button("保存版本",()=>ctx.act(r,"save")),button("保存记录",()=>ctx.versions(r.work)));
    if(!r.vm&&r.environment!=="base")commands.append(button("扩容",async()=>(await ctx.devTools()).expand(r.work)));
  }
  if(!r.viewer&&r.work&&can("write")&&can("execute"))commands.append(button("环境变量",()=>ctx.vars(r)));
  if(admin())commands.append(button("人工接管",()=>ctx.handoff(r.box)));
  node.append(group("box desk-dock",commands,monitor));
  let pollCount=0,loading=false;
  async function poll(){
    if(!alive||loading||document.hidden||ctx.login.aborted)return;
    loading=true;
    try{
      const notices=[];
      if(signals&&r.binding){
        const observed=r.binding;
        try{
          const updated=await ctx.request("v1/sandboxes/"+ctx.uuid(r.id)+"/binding");
          if(!alive||observed!==r.binding)return;
          if(updated.id!==r.id||updated.sandbox_id!==observed.sandbox_id||updated.generation!==observed.generation||updated.state!==r.state){
            signals.update(null);
            await ctx.refresh();return;
          }
          signals.update(updated);
        }catch(err){
          if(!alive)return;
          if(observed===r.binding)signals.update(null);
          throw err;
        }
      }
      if(r.expires&&remaining()<=180){
        const remaining=Math.max(0,Math.ceil((Date.parse(r.expires)-Date.now())/60000));
        const prompt=remaining?"本次计算还剩约 "+remaining+" 分钟，请及时保存。":"实例已到期，请刷新核实回收情况。";
        notices.push(group("row",element("span",prompt),remaining&&!r.viewer&&r.mode==="files"?button("保存版本",()=>ctx.act(r,"save")):null,
          remaining&&r.mode==="memory"?button("休眠",()=>ctx.act(r,"hibernate")):null,button("刷新状态",()=>ctx.refresh())));
      }
      if(r.work&&r.network==="allowlist"&&can("network")){
        const policy=await ctx.request("v1/dev-workspaces/"+ctx.uuid(r.id)+"/allowlist");
        const hosts=policy.blocked.filter(h=>!policy.added.includes(h));
        if(hosts.length)notices.push(group("row",element("span","最近拦截了 "+hosts.slice(-2).join("、")),button("核对并放行",async()=>(await ctx.devTools()).manageNetwork(r.work))));
      }
      if(alive&&alert.textContent!==notices.map(x=>x.textContent).join(""))alert.replaceChildren(...notices);
      if(preview&&(activeTab==="preview"||pollCount++%3===0))await preview.poll();
    }catch(error){if(![403,404].includes(error.status)&&alive)alert.replaceChildren(element("p",ctx.userMessage(error),"error"))}
    finally{loading=false}
  }
  view.mount=()=>{
    if(started)return;
    started=true;
    activate(activeTab);files?.refresh();poll();
    if(r.expires)secondTimer=setInterval(tick,1000);
    taskTimer=setInterval(poll,6500);
    if(preferred==="agent"&&!r.viewer)ctx.connect(r);
  };
  return view;
}
