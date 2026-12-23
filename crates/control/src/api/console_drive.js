// A data disk belongs to one running sandbox. Every operation is scoped
// to that run, and only selected files may be published to project storage.
import {element as el,group,table,field,select} from "./ui.js";
import {formatSize,downloadBlob,checkField} from "./flow.js";
import {sharePicker} from "./storage.js";
import {icon} from "./navigation.js";

const join=(folder,name)=>folder?folder+"/"+name:name;
function another(name,occupied){
  const dot=name.lastIndexOf("."),base=dot>0?name.slice(0,dot):name,suffix=dot>0?name.slice(dot):"";
  for(let n=2;n<=occupied.size+2;n++){
    const proposal=base+" ("+n+")"+suffix;
    if(!occupied.has(proposal.toUpperCase()))return proposal;
  }
}
export async function openDrive(ctx,api,row){
  const {openPanel,panels,request,check,uuid,login,button,form,notice,confirmAction}=ctx;
  const sid=uuid(row.box?.id),endpoint="v1/desktop-tools/"+sid+"/drive";
  const actor=api.home.actor,project=row.work.space,places=api.writable().filter(([id])=>!project||id===project);
  const name=api.name(row);
  const session=new AbortController();
  const signal=()=>AbortSignal.any([login,session.signal,AbortSignal.timeout(1800000)]);
  const current=()=>!login.aborted&&!session.signal.aborted&&api.home.actor===actor;
  const saved=new Map();
  const post=(body,stream=false)=>request(endpoint,{method:"POST",body,stream,signal:signal()});
  const main=group("drive-files wb-stack");
  const owner=openPanel("数据盘 · "+name,main);
  let checkTimer,elapsedTimer,checkSignal;
  const stopChecks=()=>{clearTimeout(checkTimer);clearInterval(elapsedTimer);checkSignal?.abort()};
  owner.cleanup=()=>{stopChecks();session.abort()};
  const active=()=>current()&&panels.current()===owner;
  let epoch=0,writing=false;
  const progress=el("small","","term-state");progress.setAttribute("role","status");
  async function lock(fn){
    check(!writing,"请等待当前文件操作完成。");
    writing=true;
    try{return await fn()}finally{writing=false}
  }
  async function show(folder=""){
    if(!active())return;
    stopChecks();
    const revision=++epoch,start=performance.now();
    checkSignal=new AbortController();
    const abort=checkSignal.signal;
    const visible=()=>active()&&epoch===revision&&!abort.aborted;
    const desktop=button("进入桌面",async()=>{await panels.close();ctx.go(row.id,"desktop")});
    const elapsed=el("span","已等候 0 秒");
    const heading=el("strong","正在核对数据盘和文件服务…","drive-spinner");
    heading.setAttribute("role","status");
    const end=(title,reason)=>{
      stopChecks();
      main.replaceChildren(el("strong",title),el("p",reason),group("actions",
        button("重新检查",()=>show(folder),"primary"),desktop));
    };
    const cancel=button("取消检查",()=>end("已停止检查","沙箱仍在运行。可稍后重新打开这个目录。"));
    const help=el("small","Windows 启动时，文件服务可能要等几分钟才可使用。就绪后会自动打开目录。");
    main.replaceChildren(heading,help,elapsed,group("actions",desktop,cancel));
    elapsedTimer=setInterval(()=>{elapsed.textContent="已等候 "+Math.floor((performance.now()-start)/1000)+" 秒"},1000);
    let delay=3000;
    const inspect=async()=>{
      if(!visible())return;
      try{
        const data=await request(endpoint,{method:"POST",body:{action:"list",folder},signal:AbortSignal.any([signal(),abort,AbortSignal.timeout(60000)])});
        if(!visible())return;
        check(data.sandbox_id===sid&&data.volume?.drive&&Array.isArray(data.volume.entries),"未能确认数据盘归属。");
        progress.textContent="";
        draw(folder,data.volume,data.upload_limit);
        stopChecks();
      }catch(e){
        if(!visible())return;
        // Never replay uploads or mutations. A revoked grant, a new
        // generation or a changed directory requires a new user decision.
        if(performance.now()-start<600000&&(e.status===503||e.status===504||e.name==="TimeoutError"||
            (e.status===409&&/operation in progress/i.test(e.message)))){
          heading.textContent="正在等待 Windows 文件服务…";
          help.textContent="系统会自动检查当前实例的 GH-Projects 盘。也可以进入桌面查看启动进度。";
          checkTimer=setTimeout(inspect,delay);delay=Math.min(15000,delay+2000);return;
        }
        end("暂时无法打开 GH-Projects",ctx.userMessage(e)+" 请确认当前实例仍在运行，数据盘已挂载。");
      }
    };
    await inspect();
  }
  async function change(body,folder,text){
    const result=await post(body);
    check(result.sandbox_id===sid&&result.changed===true,"文件操作结果待确认，请刷新。");
    if(!current())return;
    if(!active())await panels.back();
    if(active()){await show(folder);notice(text)}
  }
  function draw(folder,volume,limit){
    const head=group("wb-title",el("strong","GH-Projects ("+volume.drive+")"),el("small","剩余 "+formatSize(volume.free)+" / "+formatSize(volume.capacity)+" · 仅本人，随沙箱删除"));
    const crumb=group("actions drive-location",button("根目录",()=>show(),"wb-link"));
    let path="";
    if(folder)for(const part of folder.split("/")){
      path=join(path,part);
      const sub=path;
      crumb.append(el("span","/"),button(part,()=>show(sub),"wb-link"));
    }
    const refresh=button("刷新",()=>show(folder));
    const address=f=>join(folder,f.name);
    const item=f=>({path:address(f),stamp:f.stamp});
    function edit(f){
      const prompt=field(f?"新名称":"文件夹名称",f?.name||"","text",{maxLength:176});
      const name=f?"重命名":"新建文件夹";
      openPanel(name,form([prompt],f?"确认改名":"创建文件夹",()=>lock(()=>{
        const next=prompt.input.value;
        check(next===next.trim()&&next&&!/[\\/:*?"<>|]/.test(next)&&!/[.]$/.test(next),"请填写 Windows 允许的名称，不能包含路径。");
        return change(f?{action:"rename",...item(f),name:next}:{action:"create_folder",path:join(folder,next)},folder,f?"已重命名。":"已创建文件夹。");
      })));
    }
    async function remove(f){
      if(await confirmAction("从数据盘永久删除「"+f.name+"」？"+(f.directory?"只允许删除空文件夹。":"已另存到项目的版本仍保留。"),"确认删除"))
        await lock(()=>change({action:"delete",...item(f)},folder,"已从数据盘删除。"));
    }
    async function download(f){
      check(f.bytes<=limit,"此文件超过传输上限。");
      const response=await post({action:"download",...item(f)},true),blob=await response.blob();
      check(blob.size===f.bytes&&response.headers.get("content-type")==="application/octet-stream","文件在读取期间发生变化，请刷新后重试。");
      if(active())downloadBlob(blob,f.name);
    }
    const input=el("input");input.type="file";input.multiple=true;input.hidden=true;
    const pick=button("上传文件",()=>{input.value="";input.click()},"primary");
    const drop=group("flow-drop",icon("import"),el("span","拖入文件上传到当前目录"),el("small","单文件上限 "+formatSize(limit)+"，不覆盖同名文件"));
    const upload=files=>lock(async()=>{
      const occupied=new Set(volume.entries.map(f=>f.name.toUpperCase()));
      let count=0;
      try{
        for(const file of files){
          if(!active())return;
          check(file.size<=limit,file.name+" 已超过单文件上限。");
          let actual=file;
          if(occupied.has(file.name.toUpperCase())){
            const next=another(file.name,occupied);
            if(!await confirmAction("当前目录已有「"+file.name+"」。保留原件并将新文件保存为「"+next+"」？","保留两份"))break;
            actual=new File([file],next,{type:file.type});
          }
          progress.textContent="正在上传 "+(count+1)+" / "+files.length+" · "+actual.name;
          const res=await request(endpoint,{method:"PUT",body:actual,desktopFile:true,driveFolder:folder,signal:signal()});
          check(res.name===actual.name&&res.bytes===actual.size&&/^[a-f0-9]{64}$/.test(res.sha256),"文件写入结果未确认。");
          occupied.add(actual.name.toUpperCase());count++;
        }
        if(active())notice("已上传并校验 "+count+" / "+files.length+" 个文件。");
      }catch(error){throw new Error("已完成 "+count+" / "+files.length+"。"+ctx.userMessage(error))}
      finally{if(active())await show(folder)}
    });
    const accept=files=>{if(files.length&&!writing)return ctx.perform(pick,()=>upload(files))};
    input.onchange=()=>accept([...input.files]);
    for(const type of ["dragenter","dragover","drop"])drop.addEventListener(type,e=>{
      e.preventDefault();e.stopPropagation();drop.classList.toggle("flow-over",type!=="drop");
      if(type==="drop")accept([...e.dataTransfer.files]);
    });
    drop.ondragleave=()=>drop.classList.remove("flow-over");
    const dest=select("另存或共享到",places);
    if(places.some(([i])=>i===api.space()))dest.input.value=api.space();
    const choices=new Set(),rows=[];
    async function publish(files,share){
      const space=dest.input.value;
      check(current()&&space&&api.allowed(space),"请先选择可写项目。");
      const records=files.map(f=>({path:f.name,size:f.bytes,version:"数据盘文件"}));
      const collect=async()=>{
        const items=[];
        for(const f of files){
          check(current()&&api.allowed(space),"项目已变更，请重新选择。");
          const body={sandbox_id:sid,...item(f),save_as:f.name};
          const key=JSON.stringify([space,body]);
          let result=saved.get(key);
          if(!result){
            result=await api.call(space,"drive_import",body);
            check(result.id&&result.size===f.bytes&&/^[a-f0-9]{64}$/.test(result.sha256),"未核实项目文件版本，请查看保存记录。");
            saved.set(key,result);
          }
          items.push(result);
        }
        return items;
      };
      if(share){
        const info=space!==api.home.personal?await api.teams.load(space):null;
        if(!active())return;
        if(!info||info.abilities.share_files)return sharePicker(ctx,api,space,records,()=>lock(collect));
        if(!await confirmAction("你尚无直接共享权限。将文件保存到「"+api.title(space)+"」并申请共享？","保存并申请"))return;
        for(const f of await lock(collect)){
          const latest=await api.teams.load(space);
          if(!latest.requests.some(r=>r.actor===actor&&r.object===f.id&&r.phase==="pending"))await api.teams.change(latest,{action:"request",purpose:"share",object:f.id},{quiet:true});
        }
        notice("已提交共享申请，待项目负责人审核。");
      }else{
        if(!await confirmAction("将所选 "+files.length+" 个文件版本另存到「"+api.title(space)+"」？原盘文件不变。","保存版本"))return;
        const versions=await lock(collect);
        notice("已在「"+api.title(space)+"」保存 "+versions.length+" 个版本。");
      }
    }
    const batch=group("actions");
    const update=()=>{
      batch.hidden=!choices.size;
      batch.replaceChildren(el("strong","已选 "+choices.size+" 项"),button("另存所选",()=>publish([...choices],false)),button("共享所选",()=>publish([...choices],true),"team-share"));
    };
    update();
    for(const f of volume.entries){
      const mark=checkField("");mark.input.setAttribute("aria-label","选择 "+f.name);
      mark.input.onchange=()=>{if(mark.input.checked)choices.add(f);else choices.delete(f);update()};
      const leaf=f.directory?button(f.name,()=>show(address(f)),"wb-link"):el("strong",f.name);
      const possible=!f.directory&&f.bytes<=limit,canSave=possible&&!!places.length&&f.name.length<=96;
      const caption=group("team-image-name",canSave?mark.label:null,icon(f.directory?"folder":"file"),leaf);
      const tools=group("actions",possible?button("下载",()=>download(f)):null,
        canSave?button("另存",()=>publish([f],false)):null,canSave?button("共享",()=>publish([f],true),"team-share"):null,
        button("改名",()=>edit(f)),button("删除",()=>remove(f),"danger"));
      rows.push([caption,f.directory?"文件夹":formatSize(f.bytes)+(possible?"":" · 超过传输上限"),tools]);
    }
    const list=table(["名称","大小","操作"],rows,"此目录为空。拖入文件或新建文件夹开始使用。");
    list.classList.add("drive-table");
    main.replaceChildren(group("team-row",head,group("actions",refresh,button("新建文件夹",()=>edit()),pick)),crumb,input,drop,progress);
    if(places.length)main.append(dest.label);
    if(volume.omitted)main.append(el("small",volume.omitted+" 个名称不适用网页文件服务，请进入桌面查看。"));
    main.append(batch,list);
  }
  await show();
}
