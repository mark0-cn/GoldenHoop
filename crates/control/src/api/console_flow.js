// The page selector is a filter only. Writes always carry an explicit
// project UUID and are independently authorized by the shared API.
import {element,group,field,select,short,date,table} from "./ui.js";
import {fileHash} from "./launch.js";

export const formatSize=n=>n==null?"—":n<1024?n+" B":n<1048576?(n/1024).toFixed(1)+" KiB":n<1073741824?(n/1048576).toFixed(1)+" MiB":(n/1073741824).toFixed(2)+" GiB";
export const leaf=s=>s.split("/").at(-1);
export function checkField(text,initial=false){
  const input=element("input");input.type="checkbox";input.checked=initial;
  const label=element("label",null,"flow-check");label.append(input,element("span",text));
  return {input,label};
}
export function help(f,text){
  const tip=element("small",text);tip.id="help-"+crypto.randomUUID();
  f.input.setAttribute("aria-describedby",tip.id);f.label.append(tip);return f;
}
export function many(text,hint){
  const label=element("label",text),input=element("textarea");input.rows=3;input.placeholder=hint;label.append(input);
  return {input,label,values(){return input.value.split(/\r?\n/).map(v=>v.trim()).filter(Boolean)}};
}
export function link(text,hash){
  const a=element("a",text,"wb-link");a.href="#"+hash;return a;
}
export function picker(items,preselect=[]){
  const host=group("flow-items");
  const list=items.filter(f=>f.kind!=="folder").map(f=>{
    const item=checkField(f.path,preselect.includes(f.id));
    item.label.append(element("small",[f.kind==="build"?f.version:"",formatSize(f.size),date(f.created_at)].filter(Boolean).join(" · ")));
    host.append(item.label);return {item,f};
  });
  if(!list.length)host.append(element("small","当前空间还没有文件。先到「存储」上传或从沙箱保存文件。"));
  return {node:host,selected:()=>list.filter(i=>i.item.input.checked).map(i=>i.f)};
}
export function downloadBlob(blob,name){
  const a=document.createElement("a");a.download=name;a.href=URL.createObjectURL(blob);
  a.click();setTimeout(()=>URL.revokeObjectURL(a.href),30000);
}

export function projectFlow(ctx){
  const {button,form,request,check,panels,openPanel,notice,login,uuid}=ctx;
  const chooser=document.getElementById("workflowScope");
  let home,selected="",lastPage="",epoch=0;
  const get=id=>home?.spaces.find(p=>p.id===id);
  const space=()=>selected||home.personal;
  const title=id=>get(id)?.personal?"我的文件":get(id)?.name||"未关联";
  const linkFor=r=>home?.links.find(l=>l.workspace===r.id);
  const allowed=id=>!!home.write&&!!get(id)&&get(id).role!=="reader";
  const name=r=>r.work?.vm&&r.name.startsWith("qemu-")?r.work.vm.title+" · "+short(r.box?.id||r.id):r.name;
  const route=()=>ctx.access?.personal?"jobs":"test-runs";
  const writable=()=>home.spaces.filter(p=>allowed(p.id)).map(p=>[p.id,title(p.id)]);
  const filter=rows=>selected?rows.filter(r=>(linkFor(r)?.space||home.personal)===selected):rows;
  async function sync(page){
    const seq=++epoch;
    const meta=await request("v1/workflow");
    if(login.aborted||seq!==epoch)return;
    check(Array.isArray(meta.spaces)&&meta.spaces.some(s=>s.id===meta.personal)&&meta.chunk_bytes>0,"项目清单不完整。");
    home=meta;
    if(selected&&!get(selected))selected="";
    const all=["sandboxes","templates","snapshots","archives","sandbox","workspaces"].includes(page);
    chooser.parentElement.hidden=!all&&!["files","test-runs","jobs"].includes(page);
    chooser.disabled=page==="sandbox";
    const choices=home.spaces.map(p=>[p.id,title(p.id)]);
    if(all)choices.unshift(["","全部项目"]);
    chooser.replaceChildren(...choices.map(([id,text])=>new Option(text,id)));
    chooser.value=all?selected:space();
    chooser.onchange=async()=>{
      if(login.aborted)return;
      selected=chooser.value;lastPage="";
      if(page==="templates"&&selected)notice("新建沙箱将默认关联「"+title(selected)+"」。");
      await ctx.refresh();
    };
  }
  login.addEventListener("abort",()=>{chooser.onchange=null;chooser.replaceChildren();chooser.parentElement.hidden=true},{once:true});
  async function call(id,action,body={},key){
    const read=["storage_list","test_results","history"].includes(action);
    login.throwIfAborted();
    return request("v1/workflow/"+uuid(id),{method:"POST",key:read?undefined:key||ctx.key(),body:{...body,action},signal:AbortSignal.timeout(480000)});
  }
  async function list(id=space()){
    let data=await call(id,"storage_list"),after=data.next;
    check(data.space===id&&Array.isArray(data.items),"文件清单身份不一致。");
    while(after){
      const more=await call(id,"storage_list",{after:uuid(after)});
      check(more.space===id&&(!more.next||more.next>after),"文件清单已变化，请刷新。");
      data.items.push(...more.items);after=more.next;
    }
    data.items.sort((a,b)=>b.created_at-a.created_at);
    return data;
  }
  async function finish(text,id=space(),page){
    login.throwIfAborted();
    selected=id;lastPage="";
    if(panels.current())await panels.close();
    if(page&&location.hash!=="#"+page)location.hash=page;
    else await ctx.refresh();
    notice(text);
  }
  async function saveFrom(r,initial="",send=false){
    const win=!!r.viewer,run=uuid(r.box.id),names=writable();
    check(names.length>0,"当前账号没有可写的项目空间。");
    const dest=select("保存到",names);
    const linked=linkFor(r)?.space||space();
    if(allowed(linked))dest.input.value=linked;
    const path=help(field(win?"Windows 公共桌面的文件名":"沙箱文件路径",initial,"text",{placeholder:win?"例如，report.log":"project/dist/client.exe"}),
      win?"只读取 C:\\Users\\Public\\Desktop 下的单个文件，请填写含扩展名的完整文件名。":"使用相对于 /workspace 的路径。");
    const out=field("项目内名称",initial?leaf(initial):"","text",{placeholder:"例如，build/client.exe"});
    let edited=false;
    out.input.oninput=()=>edited=true;
    path.input.oninput=()=>{if(!edited)out.input.value=leaf(path.input.value)};
    const version=field("构建版本","","text",{required:false,placeholder:"选填，例如 v1.2.0"});
    const commit=field("代码提交号","","text",{required:false,placeholder:"选填"});
    const submit=ctx.key();
    openPanel(send?"保存并分发":"保存到项目空间",element("p",name(r)),form([dest,path,out,group("flow-pair",version.label,commit.label)],
      send?"保存并选择目标":"保存并校验",async()=>{
        const target=dest.input.value;
        const f=await call(target,"storage_import",{sandbox_id:run,path:path.input.value.trim(),save_as:out.input.value.trim(),version:version.input.value.trim(),commit:commit.input.value.trim()},submit);
        check(f.id&&f.space===target&&f.sha256?.length===64,"文件保存结果未核实。");
        if(send)return choose(target,[f],false,null,r.box.id);
        await finish("已保存并校验 "+f.path,target,"files");
      }));
  }
  async function filesFor(r){
    const attached=linkFor(r);
    const preferred=attached?.space||space();
    const options=writable();
    check(options.length,"请选择可写入的项目空间。");
    const pick=select("关联项目",options);
    if(allowed(preferred))pick.input.value=preferred;
    const outputs=many("停止前自动收集",r.viewer?"每行一个公共桌面文件名，例如 result.log":"每行一个路径，例如 project/output.txt");
    outputs.input.value=(attached?.collect||[]).join("\n");
    const bind=async detach=>{
      const id=detach?attached.space:pick.input.value;
      await call(id,"project_link",{workspace:r.id,sandbox_id:r.box?.id||null,collect:detach?[]:outputs.values(),detach});
      await finish(detach?"已解除关联，已保存的文件继续保留。":"已关联 "+title(id),detach?home.personal:id);
    };
    const buttons=group("flow-choices",
      button("从存储发送文件",async()=>choose(pick.input.value,[],false,r)),
      button("保存到平台存储",()=>saveFrom(r)),
      button("查看收件记录",async()=>{await finish("可在「查看报告 → 收件清单」复制实际文件名。",pick.input.value,route())}));
    if(!r.viewer)buttons.append(button("打开沙箱文件",async()=>{await panels.close();ctx.go(r.id,"editor")}));
    if(r.work?.vm?.can_snapshot)buttons.append(button("管理快照",async()=>{await panels.close();location.hash="snapshots"}));
    const identity=element("small",r.viewer?"收发位置为 Windows 公共桌面。无需虚拟机联网。":"项目空间独立于沙箱磁盘。文件按版本保存。");
    const settings=form([pick,outputs,element("small","在控制台停止时收集。文件缺失会暂停停止操作。到期自动回收前请主动保存重要数据。")],"保存关联",()=>bind(false));
    openPanel("文件与存储 · "+name(r),identity,buttons,r.binding&&!home.bound?settings:null,
      attached?button("解除关联",()=>bind(true)):null);
  }
  async function choose(id,files,test=false,r=null,skip=null){
    const module=await import("./testing.js");return module.planDialog(ctx,api,id,files,test,r,skip);
  }

  function launchFiles(){
    const node=element("details",null,"flow-attachments");
    const headline=element("summary","项目文件与快照");
    const dest=select("关联项目",[["","不关联"],...writable()]);
    dest.input.required=false;
    if(selected&&allowed(selected))dest.input.value=selected;
    const items=group("flow-items");
    const init=checkField("文件分发后创建初始原生快照");
    const collect=many("停止前自动收集","每行一个文件名或相对路径");
    const tip=element("small","停止前收集指定文件。临时实例到期会自动回收，请及时保存。");
    const content=group("flow-stack",items,init.label,collect.label,tip);
    node.append(headline,dest.label,content);
    if(ctx.access?.actions?.some(x=>x.id==="volume"&&x.authorized&&x.ready)&&ctx.profiles.some(p=>p.availability==="available"&&p.capabilities?.includes("managed_volumes"))){
      node.append(button("用新建或已有数据盘创建持久项目",()=>ctx.center().attachDisk()),
        element("small","在支持持久卷的环境中单独选择项目镜像和数据盘，返回可继续编辑本次配置。"));
    }
    let active=0,checked=null,busy=false;
    async function load(){
      const id=dest.input.value,job=++active;
      checked=null;content.hidden=!id;
      if(!id){busy=false;headline.textContent="项目文件与快照";return}
      busy=true;
      headline.textContent="项目文件与快照 · "+title(id);
      items.replaceChildren(element("small","正在加载文件…"));
      try{
        const data=await list(id);
        if(job!==active)return;
        checked=picker(data.items);items.replaceChildren(checked.node);
      }catch(e){if(job===active)items.replaceChildren(element("small",ctx.userMessage(e),"error"),button("重试",load))}
      finally{if(job===active)busy=false}
    }
    dest.input.onchange=load;load();
    function update(item,mode){
      const win=item?.qemu&&!item.managed;
      node.hidden=mode==="machine";
      init.label.hidden=!win||mode!=="temporary"||!item?.can_snapshot;
      if(init.label.hidden)init.input.checked=false;
      collect.input.placeholder=win?"公共桌面文件名，每行一个":"相对 /workspace，每行一个，例如 project/result.txt";
    }
    function value(item,mode){
      update(item,mode);
      if(node.hidden||!dest.input.value)return null;
      check(!busy&&checked,"请等待文件列表加载完成，或选择不关联。");
      return {space:dest.input.value,inputs:checked.selected().map(f=>f.id),collect:collect.values(),snapshot:init.input.checked};
    }
    return {node,update,value,hasFiles:()=>!node.hidden&&!!dest.input.value&&(!!checked?.selected().length||init.input.checked)};
  }
  async function storage(){
    const {storageView}=await import("./storage.js");return storageView(ctx,api);
  }
  async function tests(){
    const {runIndex}=await import("./testing.js");return runIndex(ctx,api);
  }
  async function upload(id,file,path,progress){
    check(file.size<=home.max_file_bytes,"文件超过当前项目上限 "+formatSize(home.max_file_bytes)+"。");
    const unit=home.chunk_bytes,chunks=[];
    for(let offset=0;offset<file.size;offset+=unit){
      login.throwIfAborted();chunks.push(await fileHash(await file.slice(offset,offset+unit).arrayBuffer()));
      progress("正在核对文件",Math.min(offset+unit,file.size),file.size);
    }
    const spec={path,size:file.size,chunks};
    const upload=await call(id,"upload_start",{spec});
    const key=uuid(upload.upload);
    let done=file.size-upload.missing.reduce((n,index)=>n+Math.min(unit,file.size-index*unit),0);
    for(const index of upload.missing){
      check(Number.isSafeInteger(index)&&index>=0&&index<chunks.length,"分片编号无效。");
      const body=file.slice(index*unit,(index+1)*unit);
      progress("上传中",done,file.size);
      await request("v1/workflow/"+uuid(id)+"/uploads/"+key+"/"+index,{method:"PUT",projectChunk:true,body,signal:AbortSignal.timeout(240000)});
      done+=body.size;progress("上传中",done,file.size);
    }
    progress("正在校验",null,file.size);
    const result=await call(id,"upload_finish",{upload:key},key);
    check(result.size===file.size&&result.id===key&&result.space===id&&result.sha256?.length===64,"上传结果不完整。");
    return result;
  }
  async function download(file){
    const res=await request("v1/workflow/"+uuid(file.space)+"/files/"+uuid(file.id),{stream:true,signal:AbortSignal.timeout(480000)});
    const blob=await res.blob();
    check(blob.size===file.size&&await fileHash(await blob.arrayBuffer())===file.sha256,"下载校验失败。");
    downloadBlob(blob,leaf(file.path));notice("校验通过，已开始下载。");
  }
  const api={sync,space,title,name,linkFor,filter,route,allowed,writable,call,list,finish,saveFrom,filesFor,choose,storage,tests,launchFiles,upload,download,
     get home(){return home},get filtered(){return !!selected},get project(){return get(space())},get folder(){return lastPage},set folder(path){lastPage=path}};
  return api;
}
