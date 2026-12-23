// A viewer can request exactly these operations on its original run. Never
// send login tokens, caller-selected URLs, request headers or guest paths.
const verbs=["status","snapshots","files"];
const uuid=/^[a-f0-9-]{36}$/;
const labels={save:"创建",restore:"恢复",delete:"删除"};
const size=n=>n<1024?n+" B":n<1048576?(n/1024).toFixed(1)+" KiB":n<1073741824?(n/1048576).toFixed(1)+" MiB":(n/1073741824).toFixed(2)+" GiB";
const message=error=>{
  const matches=[
    ["Desktop operation in progress","另一项操作正在进行或记录已更新，请刷新后重试。"],
    ["Desktop instance changed","桌面已停止或已更换，请返回沙箱列表。"],
    ["not permitted","未获得此操作的授权，请联系管理员。"],
    ["Guest file verification failed","未能确认桌面文件的内容，请检查桌面后重试。"],
    ["Desktop file already exists","桌面有同名文件，原文件已保留。请先重命名或移走其中一个文件。"],
    ["Windows cannot preserve this file name","该系统无法保留原文件名，请在本机改名后重试。"],
    ["Windows guest file service unavailable","请等待 Windows 启动并启用 QEMU Guest Agent 的文件服务。"],
    ["Desktop file size limit","文件超过这台桌面的单文件上限。"],
    ["Native snapshot storage","原生快照预留空间不足，请清理不再使用的快照。"],
    ["Insufficient desktop node space","节点剩余空间不足，请联系管理员。"],
    ["Disk snapshot limit","已达到快照配额，请删除不再使用的快照。"],
    ["Disk storage budget","已达到磁盘配额，请清理快照或联系管理员。"],
    ["HTTP 400","请检查名称、文件大小或操作参数。"],
    ["HTTP 401","登录已失效，请从控制台重新登录。"],
    ["HTTP 403","权限不足或授权已变更，请联系管理员。"],
    ["HTTP 404","此桌面已停止或不再可用，请返回沙箱列表。"],
    ["HTTP 409","桌面状态已变化，请刷新后重试。"],
    ["HTTP 422","当前桌面不支持此操作。"],
    ["HTTP 429","本次操作超出资源配额，请检查用量。"]
  ];
  return matches.find(([part])=>error?.message?.includes(part))?.[1] ||
    "暂时无法确认结果。请检查控制台连接，刷新状态后再操作。";
};

export function desktopClient(request,id){
  if(!uuid.test(id))throw new Error("桌面编号无效。");
  const path="v1/desktop-tools/"+id;
  return async (verb,value)=>{
    if(!verbs.includes(verb))throw new Error("无效操作。");
    try{
      if(verb==="status"){
        const info=await request(path,{signal:AbortSignal.timeout(50000)});
        if(info?.sandbox_id!==id||!Array.isArray(info.view?.points))throw new Error();
        return info;
      }
      if(verb==="files"){
        const receipt=await request(path+"/files",{method:"PUT",body:value,desktopFile:true,signal:AbortSignal.timeout(1800000)});
        if(receipt.result!=="uploaded"||receipt.name!==value.name||receipt.bytes!==value.size||!/^[a-f0-9]{64}$/.test(receipt.sha256))throw new Error();
        return receipt;
      }
      const job=await request(path+"/snapshots",{method:"POST",body:value,key:value.id,signal:AbortSignal.timeout(65000)});
      if(job.id!==value.id||job.operation!==value.operation||job.target!==(value.target||value.id))throw new Error();
      return job;
    }catch(error){throw new Error(message(error))}
  };
}

// The random channel name comes from the one-time viewer fragment, stripped
// before loading any assets. The original login and run are never replaced.
export function serveTools(reply,request,id,signal){
  const channel=new BroadcastChannel("goldenhoop-tools-"+reply);
  const client=desktopClient(request,id);
  let timer,busy=false;
  function close(){clearTimeout(timer);channel.close();signal.removeEventListener("abort",close)}
  function reset(){clearTimeout(timer);timer=setTimeout(close,30*60*1000)}
  signal.addEventListener("abort",close,{once:true});
  reset();
  channel.onmessage=async ({data})=>{
    if(signal.aborted||!uuid.test(data?.key)||!verbs.includes(data.verb))return;
    const key=data.key;
    if(busy){channel.postMessage({key,error:"上一项操作尚未结束，请稍后再试。"});return}
    busy=true;clearTimeout(timer);
    try{
      channel.postMessage({key,accepted:true});
      const result=await client(data.verb,data.value);
      if(!signal.aborted)channel.postMessage({key,result});
    }catch(error){
      if(!signal.aborted)channel.postMessage({key,error:error.message});
    }finally{busy=false;if(!signal.aborted)reset()}
  };
}

export function viewerTools(reply,host,before,active){
  const channel=new BroadcastChannel("goldenhoop-tools-"+reply);
  function send(verb,value){
    return new Promise((resolve,reject)=>{
      const key=crypto.randomUUID();
      const expire=()=>finish(null,"控制台连接已中断，请从已登录的控制台重新打开桌面。");
      let timer=setTimeout(expire,9000);
      function finish(result,error){
        clearTimeout(timer);channel.removeEventListener("message",receive);
        if(error)reject(new Error(error));else resolve(result);
      }
      function receive({data}){
        if(data?.key!==key)return;
        if(data.accepted){clearTimeout(timer);timer=setTimeout(expire,verb==="files"?1810000:75000);return}
        finish(data.result,data.error);
      }
      channel.addEventListener("message",receive);
      channel.postMessage({key,verb,value});
    });
  }
  const tools=mountTools(host,before,send,active);
  window.addEventListener("pagehide",()=>{tools.dispose();channel.close()},{once:true});
}

function node(tag,text,css){
  const n=document.createElement(tag);
  if(text)n.textContent=text;
  if(css)n.className=css;
  return n;
}
function button(label,press,css){
  const b=node("button",label,css);
  b.type="button";b.onclick=press;
  return b;
}
function time(seconds){return new Date(seconds*1000).toLocaleString("zh-CN",{hour12:false})}
function allowedName(text){return text&&text.length<=60&&new TextEncoder().encode(text).length<=144&&!/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069/\\]/.test(text)}
function allowedFile(name){
  if(/^(?:con|nul|aux|prn|conin\$|conout\$|clock\$|(?:com|lpt)[0-9¹²³])\s*(\.|$)|^desktop\.ini$/i.test(name))return false;
  return name&&name.trim()===name&&name.length<=176&&new TextEncoder().encode(name).length<=440&&!/[. ]$|[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069/\\:*?"<>|]/.test(name);
}
export function mountTools(host,before,client,active,storage=null){
  let info,busy=false,disposed=false,expected=null,start=0,timer,retry=0;
  let dragDepth=0;
  const life=new AbortController();
  const listen=(target,event,handler)=>target.addEventListener(event,handler,{signal:life.signal,capture:true});
  const controls=node("div",null,"gh-tools");
  const picker=node("input");
  picker.type="file";picker.multiple=true;picker.hidden=true;
  const upload=button("上传文件",()=>{picker.value="";picker.click()});
  upload.title="选择文件，也可以直接拖入桌面";
  const points=button("原生快照",openPanel);
  controls.append(upload,points,picker);
  before?.before(controls);
  const notice=node("div",null,"gh-notice"),progress=node("progress");
  progress.setAttribute("aria-label","正在处理桌面操作");
  const status=node("span"),dismiss=button("关闭",()=>notice.hidden=true);
  status.setAttribute("role","status");
  const refresh=button("重新检查",()=>checkStatus());
  notice.append(progress,status,refresh,dismiss);
  notice.hidden=true;
  host?.before(notice);
  const dialog=node(storage?"section":"dialog",null,"gh-points");
  const id="gh-"+crypto.randomUUID();
  dialog.setAttribute("aria-labelledby",id);
  const head=node("div",null,"gh-point-head");
  const title=node("h2","原生快照");title.id=id;
  head.append(title,button("关闭",()=>dialog.close()));
  const hint=node("p","保存当前磁盘、内存和设备状态。创建和恢复时画面会短暂停顿。此实例到期或被删除后，快照也会删除。","gh-help");
  const form=node("form",null,"gh-point-form");
  const name=node("input");name.id=id+"-name";name.maxLength=60;
  name.placeholder="例如，安装 Office 前";
  const label=node("label","快照名称");label.htmlFor=name.id;
  const help=node("small","可留空，默认使用创建时间。");help.id=id+"-help";
  name.setAttribute("aria-describedby",help.id);
  const create=button("创建快照",null,"gh-strong");create.type="submit";
  form.append(label,name,create,help);
  const state=node("div",null,"gh-point-status");state.setAttribute("role","status");
  const list=node("div",null,"gh-point-list");
  const bar=node("div",null,"gh-point-head");bar.append(node("h3","当前实例"),button("刷新",()=>checkStatus()));
  dialog.append(head,hint,form,state,bar,list);
  if(storage){
    head.remove();hint.remove();dialog.removeAttribute("aria-labelledby");
    dialog.setAttribute("aria-label","管理当前实例的原生快照");
    storage.append(dialog);
  }else host.after(dialog);
  function show(text,kind="",again=false){
    if(disposed)return;
    notice.hidden=false;notice.dataset.state=kind;status.textContent=text;
    const wait=kind==="wait";
    progress.hidden=!wait;dismiss.hidden=wait;refresh.hidden=!again;
    if(wait)progress.removeAttribute("value");
    state.textContent=text;state.dataset.state=kind;
  }
  function lock(value){
    busy=value;
    for(const item of [create,name,upload,refresh,...list.querySelectorAll("button"),...bar.querySelectorAll("button")])item.disabled=value;
    points.disabled=value&&!expected;
    controls.setAttribute("aria-busy",String(value));
    dialog.setAttribute("aria-busy",String(value));
  }
  function writable(){
    if(active())return true;
    show("请先连接桌面并点击「接管操作」。","error");
    return false;
  }
  function openPanel(){
    if(!dialog.open)dialog.showModal();
    if(!busy)checkStatus();
  }
  function render(){
    const view=info.view;
    upload.hidden=!info.windows||!info.upload_limit;
    const reasons={
      project_disk:"你有快照权限。当前桌面挂载了独立项目盘，原生快照无法同时回滚两块盘。需要运行中打快照，请新建桌面，选择「删除临时数据」。",
      working_disk:"你有快照权限。当前是独立工作盘，请先停止并保留磁盘，再从沙箱设置中创建个人磁盘快照。",
      retained:"你有快照权限。当前桌面使用保留模式，请新建临时桌面使用原生快照。",
      permission:"此镜像尚未授予你快照权限，请联系管理员。",
      disabled:"当前节点未启用原生快照。"
    };
    points.hidden=false;
    points.title=reasons[info.snapshot_reason]||"原生快照";
    form.hidden=!view.native;
    name.placeholder="例如，安装 Office 前";
    hint.textContent=info.can_snapshot?
      "保存当前磁盘、内存和设备状态，画面会短暂停顿。此实例到期或被删除后，快照也会删除。":
      reasons[info.snapshot_reason]||"当前环境不支持原生快照，请核实保存方式和镜像授权。";
    bar.firstChild.textContent="当前实例 · "+view.points.length+" 个快照";
    list.replaceChildren();
    if(!view.native){
      if(info.can_snapshot)list.append(node("p","当前磁盘或运行状态不支持原生快照，请稍后刷新。","gh-empty"));
      return;
    }
    if(!view.points.length)list.append(node("p","还没有快照。可在安装软件或修改设置前创建一个。","gh-empty"));
    for(const p of view.points){
      const item=node("div",null,"gh-point");
      const desc=node("div");
      desc.append(node("strong",p.name),node("small",time(p.created_at)+" · 运行状态 "+size(p.bytes)));
      const actions=node("div",null,"gh-point-buttons");
      function confirm(op){
        if(busy||!writable())return;
        const danger=op==="restore"?"将原地回到该时刻。之后的文件、窗口和未保存的修改会丢失。":"删除后无法再恢复到这个时刻。";
        const ok=button("确认"+labels[op],()=>mutate(op,p.id), "gh-danger");
        const cancel=button("取消",()=>render());
        actions.replaceChildren(node("span",danger),cancel,ok);
        cancel.focus();
      }
      actions.append(button("恢复",()=>confirm("restore")),button("删除",()=>confirm("delete")));
      item.append(desc,actions);list.append(item);
    }
  }

  function nextCheck(){
    clearTimeout(timer);
    timer=setTimeout(()=>checkStatus(true),Math.min(3500,1000+retry*500));
  }
  async function checkStatus(continuing=false){
    if(disposed||(storage&&continuing&&!storage.isConnected)||(busy&&!continuing))return;
    clearTimeout(timer);
    lock(true);
    if(!continuing)show("正在读取快照…","wait");
    try{
      info=await client("status");
      if(disposed)return;
      const {job,points:items}=info.view;
      if(job?.phase==="pending"){
        if(!expected){expected=job;start=Date.now()}
        if(Date.now()-start<600000){
          show("正在"+labels[job.operation]+"快照… 画面短暂停顿时无需重连。","wait");
          points.disabled=false;nextCheck();return;
        }
        lock(false);show("快照任务仍在运行，请稍后重新检查。","error",true);
        create.disabled=true;upload.disabled=true;return;
      }
      render();lock(false);retry=0;
      const last=expected;expected=null;
      if(last){
        if(last.id!==job?.id||last.operation!==job.operation||last.target!==job.target){
          show("未找到本次操作的完成记录。请核对列表后再操作。","error",true);return;
        }
        const exists=items.some(p=>p.id===job.target);
        if(job.phase!=="ready"||!info.view.native||exists===(job.operation==="delete")){
          show(labels[last.operation]+"快照未成功，请检查实例状态和可用空间。","error",true);return;
        }
        if(last.operation==="save")name.value="";
        if(storage)storage.dispatchEvent(new CustomEvent("snapshot-change",{detail:{count:items.length}}));
        show(({save:"已创建原生快照。",restore:"已原地恢复，磁盘和运行状态已回到所选时刻。",delete:"已删除原生快照。"})[last.operation],"ok");
      }else{
        notice.hidden=true;
        state.textContent=job?.phase==="failed"?"上次"+labels[job.operation]+"快照失败，请检查实例状态。":"";
      }
    }catch(error){
      if(expected&&++retry<=4&&!disposed){show("正在核对快照任务，请稍候…","wait");nextCheck();return}
      lock(false);show(error.message,"error",true);
      create.disabled=true;list.replaceChildren();info=null;
    }
  }
  async function mutate(operation,target=null){
    if(busy||!info?.view.native||!writable())return;
    const action={id:crypto.randomUUID(),operation,previous:info.view.job?.id||null,target};
    if(operation==="save"){
      action.name=name.value.trim()||"快照 "+new Date().toLocaleString("sv-SE",{hour12:false}).replaceAll("/","-");
      if(!allowedName(action.name)){show("请缩短快照名称，去掉斜杠和控制字符。","error");name.focus();return}
    }
    expected={id:action.id,operation,target:target||action.id};start=Date.now();retry=0;
    lock(true);show("正在"+labels[operation]+"快照…","wait");
    try{
      await client("snapshots",action);
    }catch(error){
      if(!error.message.includes("无法确认结果")){
        expected=null;lock(false);show(error.message,"error",true);return;
      }
    }
    await checkStatus(true);
  }
  form.onsubmit=event=>{event.preventDefault();mutate("save")};
  if(storage){
    return {checkStatus,dispose(){disposed=true;clearTimeout(timer);dialog.remove()}};
  }
  async function send(files){
    if(!files.length||busy||!writable())return;
    if(files.some(file=>!allowedFile(file.name))){
      show("请使用 Windows 支持的文件名，去掉特殊字符或缩短文件名。","error");return;
    }
    lock(true);show("正在检查 Windows 文件服务…","wait");
    let count=0;
    try{
      info=await client("status");
      if(disposed)return;
      if(info.view.job?.phase==="pending")throw new Error("快照操作尚未结束，请稍后上传。");
      if(!info.windows||!info.upload_limit)throw new Error("当前桌面未启用 Windows 文件上传。");
      if(!info.view.upload)throw new Error("Windows 文件服务尚未就绪。请等待系统启动，或检查 QEMU Guest Agent。");
      const large=files.find(f=>f.size>info.upload_limit);
      if(large)throw new Error(large.name+" 超过单文件上限 "+size(info.upload_limit)+"。");
      let latest;
      for(const file of files){
        if(disposed||!writable())return;
        show("正在上传并回读校验 "+(count+1)+"/"+files.length+" · "+file.name+" · "+size(file.size),"wait");
        if(files.length>1){progress.max=files.length;progress.value=count}
        latest=await client("files",file);
        count++;
      }
      show((files.length===1?latest.name:count+" 个文件")+" 已上传到 Windows 公共桌面，校验通过。","ok");
    }catch(error){show((count?"已完成 "+count+" 个文件。":"")+error.message,"error")}
    finally{lock(false)}
  }
  picker.onchange=()=>send(Array.from(picker.files));
  const fileDrag=e=>Array.from(e.dataTransfer?.types||[]).includes("Files");
  const clear=()=>{dragDepth=0;host.classList.remove("gh-dropping")};
  listen(host,"dragenter",e=>{
    if(fileDrag(e)){e.preventDefault();dragDepth++;if(!busy)host.classList.add("gh-dropping")}
  });
  listen(host,"dragover",e=>{
    if(fileDrag(e)){e.preventDefault();e.stopPropagation();e.dataTransfer.dropEffect=busy?"none":"copy"}
  });
  listen(host,"dragleave",()=>{if(--dragDepth<=0)clear()});
  listen(host,"drop",e=>{
    if(!fileDrag(e))return;
    e.preventDefault();e.stopPropagation();clear();
    if(busy)return;
    if(!e.dataTransfer.files.length||Array.from(e.dataTransfer.items).some(item=>item.webkitGetAsEntry?.()?.isDirectory)){
      show("请选择文件。上传文件夹前请先压缩。","error");return;
    }
    send(Array.from(e.dataTransfer.files));
  });
  listen(window,"dragend",clear);
  return {dispose(){disposed=true;life.abort();clearTimeout(timer);clear();dialog.close();dialog.remove();controls.remove();notice.remove()}};
}
