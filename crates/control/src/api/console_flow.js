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
  let home,selected="",lastPage="",epoch=0,teams=null;
  // Keep filters within a single login and project. Files and receipts
  // are always fetched again, never persisted in the browser.
  const views=new Map();
  function rememberScope(id){
    if(!home?.actor||!ctx.health?.installation_id)return;
    const key="goldenhoop.console.project."+ctx.health.installation_id+"."+home.actor;
    try{
      if(id===undefined)return sessionStorage.getItem(key);
      if(id)sessionStorage.setItem(key,id);else sessionStorage.removeItem(key);
    }catch{/* A disabled tab store must not block the project selector. */}
  }
  function viewState(page){
    const scope=space()+"-"+page;
    if(!views.has(scope))views.set(scope,{tab:"all",query:""});
    return views.get(scope);
  }
  const get=id=>home?.spaces.find(p=>p.id===id);
  const space=()=>selected||home.personal;
  const title=id=>get(id)?.personal?"我的文件":get(id)?.name||"未关联";
  const linkFor=r=>home?.links.find(l=>l.workspace===r.id);
  const platformOnly=id=>get(id)?.team_role==="platform";
  const allowed=id=>!!home.write&&["owner","editor"].includes(get(id)?.role)&&get(id).lifecycle!=="archived"&&!platformOnly(id);
  const name=r=>r.work?.vm&&r.name.startsWith("qemu-")?r.work.vm.title+" · "+short(r.box?.id||r.id):r.name;
  const route=()=>ctx.access?.personal?"jobs":"test-runs";
  const writable=()=>home.spaces.filter(p=>allowed(p.id)).map(p=>[p.id,title(p.id)]);
  const filter=rows=>selected?rows.filter(r=>(r.work?.space||r.space||linkFor(r)?.space||home.personal)===selected):rows;
  const teamId=()=>selected&&selected!==home.personal?selected:null;
  function catalog(id=teamId()){return "v1/sandboxes/catalog"+(home?.teams&&id&&id!==home.personal?"?space="+uuid(id):"")}
  async function switchSpace(id,page){
    check(!id||get(id),"项目已变化，请重新检查成员权限。");
    if(panels.current())await panels.close();
    const route=location.hash.slice(1).split("/")[0];
    const scoped=["team-home","sandboxes","templates","files","jobs","test-runs","team","archives","snapshots"];
    let next=page||(scoped.includes(route)?route:"sandboxes");
    if(!page&&(platformOnly(id)||platformOnly(selected)))next=id&&id!==home.personal?"team-home":"sandboxes";
    if(route==="sandbox"&&!await ctx.approveNavigation(next))return;
    selected=id;lastPage="";rememberScope(id);
    const toggle=document.getElementById("navToggle");
    if(toggle?.getAttribute("aria-expanded")==="true")toggle.click();
    if(location.hash==="#"+next)await ctx.refresh();
    else location.hash=next;
  }
  async function teamPage(start=false){
    return teams?(start&&teamId()?teams.overview():teams.page()):[group("box",element("p","此服务未启用团队项目。"))];
  }
  async function sync(page){
    const seq=++epoch;
    const meta=await request("v1/workflow");
    if(login.aborted||seq!==epoch)return;
    check(Array.isArray(meta.spaces)&&meta.spaces.some(s=>s.id===meta.personal)&&meta.chunk_bytes>0,"项目清单不完整。");
    const first=!home;
    home=meta;
    if(first)selected=rememberScope()||"";
    const [section,project,object,...more]=location.hash.slice(1).split("/");
    if(meta.teams===1&&project&&["team-home","files","test-runs","jobs"].includes(section)){
      check(get(project)&&!more.length&&(!object||uuid(object)===object),"项目不存在或没有访问权限。请从左侧重新选择。");
      if(selected!==project){selected=project;lastPage="";rememberScope(project)}
    }
    if(selected&&!get(selected)){
      selected="";rememberScope("");lastPage="";views.clear();
      if(home.teams)notice("原项目已移除或访问权已变化。请核对新的保存位置。",true);
    }
    if(meta.teams===1&&!home.bound&&!teams){
      const {teamUI}=await import("./team.js");
      if(seq!==epoch||login.aborted)return;
      teams=teamUI(ctx,api);
    }
    if(teams)teams.navigation(page);
    const all=["sandboxes","templates","snapshots","archives","workspaces"].includes(page);
    chooser.parentElement.hidden=!all&&!["files","test-runs"].includes(page)&&!(page==="jobs"&&ctx.access?.personal);
    if(teams)chooser.parentElement.hidden=true;
    chooser.disabled=false;
    const choices=home.spaces.map(p=>[p.id,title(p.id)]);
    if(all)choices.unshift(["","全部项目"]);
    const canCreate=home.write&&!home.bound;
    if(canCreate)choices.push(["new-project","＋ 新建项目"]);
    if(chooser.options.length!==choices.length||choices.some(([id,text],i)=>chooser.options[i].value!==id||chooser.options[i].text!==text))
      chooser.replaceChildren(...choices.map(([id,text])=>new Option(text,id)));
    chooser.value=all?selected:space();
    chooser.onchange=async()=>{
      if(login.aborted)return;
      if(canCreate&&chooser.value==="new-project"){
        chooser.value=all?selected:space();
        const current=panels.guard();
        try{
          const {createProject}=await import("./storage.js");
          if(current()&&!login.aborted&&seq===epoch)createProject(ctx,api);
        }catch{if(!login.aborted)notice("无法打开新建项目，请重试。",true)}
        return;
      }
      selected=chooser.value;lastPage="";
      rememberScope(selected);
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
    selected=id;lastPage="";rememberScope(id);
    if(page)views.delete(id+"-"+(page==="files"?"files":"runs"));
    if(panels.current())await panels.close();
    if(page&&location.hash!=="#"+page)location.hash=page;
    else await ctx.refresh();
    notice(text);
  }
  function disclosure(text,...children){
    const group=element("details",null,"flow-attachments");
    group.append(element("summary",text),...children);return group;
  }
  async function saveFrom(r,initial="",send=false){
    return filesFor(r,"save",initial,send);
  }
  // The current sandbox is already known. This small picker never asks for
  // a second target, concurrency, job name or an operating-system path.
  async function filesFor(r,mode="send",initial="",forward=false,project=null){
    const run=uuid(r.box.id),windows=!!r.viewer,attached=linkFor(r);
    const source=windows?"公共桌面":"沙箱",dest=select("项目空间",writable());
    check(dest.input.options.length,"当前账号没有可写的项目空间。");
    const preferred=project||attached?.space||space();
    if(allowed(preferred))dest.input.value=preferred;
    const bar=group("flow-switch");bar.setAttribute("role","group");bar.setAttribute("aria-label","文件操作");
    const area=group("flow-stack"),footer=group("flow-foot");
    const feedback=element("small");feedback.setAttribute("role","status");
    const choices=[["send","发到"+source],["save","存到项目"]];
    if(r.binding&&!home.bound)choices.push(["collect","停止前保存"]);
    const tabs=new Map();
    let dir=initial.includes("/")?initial.slice(0,initial.lastIndexOf("/")):".";
    let revision=0,reading=false,doing=false;
    const keys=new Map(),marked=new Map();
    function stable(payload){
      const id=JSON.stringify(payload);
      if(!keys.has(id))keys.set(id,ctx.key());return keys.get(id);
    }
    const mark=()=>mode==="send"?"send:"+dest.input.value:mode;
    const selection=()=>{
      if(!marked.has(mark()))marked.set(mark(),new Set(mode==="collect"?attached?.collect||[]:mode==="save"&&initial?[initial]:[]));
      return marked.get(mark());
    };
    const formats=field("项目内名称","","text",{required:false,placeholder:"默认沿用原文件名"});
    const version=field("构建版本","","text",{required:false,placeholder:"可选"});
    const commit=field("代码提交号","","text",{required:false,placeholder:"可选"});
    const extra=disclosure("更改名称或补充版本信息",group("flow-stack",formats.label,group("flow-pair",version.label,commit.label)));
    const later=many("尚未生成的文件",windows?"每行一个文件名，例如 result.log":"每行一个相对路径，例如 project/result.log");
    const custom=disclosure("添加还没生成的文件",later.label);
    const commands=group("flow-stack");
    const sendMore=checkField("发送后创建原生快照");
    const detach=button("解除关联",async()=>{
      if(!attached||!await ctx.confirmAction("停止前将不再保存文件。已保存的版本会保留。","解除关联"))return;
      await call(attached.space,"project_link",{workspace:r.id,sandbox_id:run,collect:[],detach:true});
      await finish("已解除项目关联。",home.personal);
    },"wb-link");
    function update(){
      const n=selection().size;
      formats.label.hidden=n!==1;
      if(n!==1)formats.input.value="";
      extra.hidden=mode!=="save";
      custom.hidden=mode!=="collect";
      detach.hidden=mode!=="collect"||!attached;
      sendMore.label.hidden=mode!=="send"||!windows||r.mode!=="temporary"||!r.work?.vm?.can_snapshot;
      submit.disabled=reading||doing||(mode!=="collect"&&!n);
      submit.textContent=mode==="collect"?"保存设置":(mode==="save"?forward?"保存并分发":"保存到项目":"发送到"+source)+(n?"（"+n+"）":"");
      for(const [key,b] of tabs){b.setAttribute("aria-pressed",String(key===mode));b.disabled=doing}
      dest.input.disabled=doing;
    }
    async function submitSelection(){
      const space=dest.input.value,selected=Array.from(selection());
      check(!reading&&!doing,"请等待列表加载完成。");
      doing=true;update();
      const owner=panels.current();
      try{
        if(mode==="collect"){
          const collect=[...new Set([...selected,...later.values()])];
          await call(space,"project_link",{workspace:r.id,sandbox_id:run,collect,detach:false});
          await finish("已关联 "+title(space)+"，停止前保存 "+collect.length+" 个文件。",space);
          return;
        }
        check(selected.length,"请选择文件。");
        if(mode==="send"){
          const plan={name:"发送到 "+short(run),mode:"deliver",targets:[{kind:"sandbox",sandbox_id:run}],
            inputs:selected,release_success:false,hold_failure_seconds:0,snapshot:!sendMore.label.hidden&&sendMore.input.checked};
          const result=await call(space,"storage_distribute",{plan},stable([space,plan]));
          check(result.run,"未确认分发任务，请查看任务中心。");
          await finish("已提交 "+selected.length+" 个文件，请在任务中心查看送达状态。",space,route());
          return;
        }
        const results=[];
        const paths=selected.map(path=>selected.length===1&&formats.input.value.trim()||leaf(path));
        check(new Set(paths).size===paths.length,"不同目录中有同名文件，请分开保存或指定项目内名称。");
        for(const [i,path] of selected.entries()){
          if(panels.current()!==owner||login.aborted)return;
          feedback.textContent="正在保存 "+(i+1)+"/"+selected.length+" · "+path;
          const body={sandbox_id:run,path,save_as:paths[i],version:version.input.value.trim(),commit:commit.input.value.trim()};
          const f=await call(space,"storage_import",body,stable([space,body]));
          check(f.id&&f.space===space&&f.sha256?.length===64,"文件保存结果未核实。");
          results.push(f);
          feedback.textContent="已校验 "+results.length+"/"+selected.length+" 个文件。";
        }
        if(panels.current()!==owner||login.aborted)return;
        if(forward)return choose(space,results,false,null,run);
        // Closing the picker must not tear down the active desktop or
        // change the current project filter. Refresh only a visible file list.
        views.delete(space+"-files");
        await panels.close();
        if(location.hash==="#files"&&space===api.space())await ctx.refresh();
        notice("已保存并校验 "+(results.length===1?results[0].path:results.length+" 个文件")+" · "+title(space));
      }finally{doing=false;update()}
    }
    const body=form([dest,bar,area,feedback,commands],"发送文件",submitSelection);
    const submit=body.querySelector("button.primary");
    commands.append(sendMore.label,extra,custom,detach);
    if(!forward)for(const [key,text] of choices){
      const b=element("button",text);b.type="button";tabs.set(key,b);bar.append(b);
      b.onclick=()=>{if(mode!==key&&!doing){mode=key;loadFiles()}};
    }else bar.hidden=true;
    function chooseFiles(entries,wrap,selected){
      const filter=field("查找文件","","search",{required:false,placeholder:"按文件名筛选"});
      const list=group("flow-items");
      const rows=entries.map(f=>{
        const check=checkField(f.label,selected.has(f.key));
        if(f.info)check.label.append(element("small",f.info));
        check.input.onchange=()=>{
          if(check.input.checked)selected.add(f.key);else selected.delete(f.key);
          if(mode==="save")formats.input.value="";
          update();
        };
        list.append(check.label);return check.label;
      });
      filter.input.oninput=()=>rows.forEach(row=>row.hidden=!row.textContent.toLowerCase().includes(filter.input.value.toLowerCase().trim()));
      if(entries.length>6)wrap.append(filter.label);
      if(entries.length)wrap.append(list);
    }
    async function localUpload(files){
      const id=dest.input.value,stamp=revision;
      if(doing||!files.length)return;
      doing=true;update();
      try{
        for(const file of files){
          if(stamp!==revision||!area.isConnected)return;
          const entry=await upload(id,file,file.name,(text,n,total)=>feedback.textContent=text+" · "+file.name+(n===null?"":" · "+formatSize(n)+" / "+formatSize(total)));
          selection().add(entry.id);
        }
        await loadFiles();
      }catch(e){feedback.textContent=ctx.userMessage(e)}
      finally{doing=false;update()}
    }
    function drawSend(data){
      const local=element("input");local.type="file";local.hidden=true;local.multiple=true;
      local.onchange=()=>localUpload(Array.from(local.files));
      const files=data.items.filter(f=>f.kind!=="folder");
      const valid=new Set(files.map(f=>f.id));
      for(const id of selection())if(!valid.has(id))selection().delete(id);
      const add=button("从本机上传",()=>local.click());
      area.append(group("flow-note",element("strong","选择项目文件"),add,local));
      if(!files.length)area.append(element("p","这里还没有文件。可直接上传到项目，上传后会自动选中。","flow-info"));
      chooseFiles(files.map(f=>({key:f.id,label:f.path,info:[f.version,formatSize(f.size),date(f.created_at)].filter(Boolean).join(" · ")})),area,selection());
      if(files.length)feedback.textContent=(windows?"发到 Windows 公共桌面。":"发到沙箱默认目录。")+"同名文件不会被覆盖。";
    }
    async function drawGuest(stamp){
      const info=windows?await request("v1/desktop-tools/"+run+"/files",{signal:AbortSignal.timeout(60000)}):
        await request("v1/sandboxes/"+run+"/directories?"+new URLSearchParams({path:dir}));
      if(stamp!==revision)return;
      if(windows)check(info.sandbox_id===run&&Array.isArray(info.names),"桌面文件清单已变化，请刷新。");
      const where=windows?"Windows 公共桌面":"/workspace"+(dir==="."?"":"/"+dir);
      const tools=group("actions");
      if(!windows&&dir!==".")tools.append(button("上一级",()=>{dir=dir.includes("/")?dir.slice(0,dir.lastIndexOf("/")):".";return loadFiles()}));
      tools.append(button("刷新列表",loadFiles));
      area.append(group("flow-note",element("strong",where),tools));
      const entries=[],selected=selection();
      const child=item=>dir==="."?leaf(item.path):dir+"/"+leaf(item.path);
      if(windows){
        for(const name of info.names)entries.push({label:name,key:name});
        if(mode==="save")for(const name of selected)if(!info.names.includes(name))selected.delete(name);
      }else for(const f of info){
        const path=child(f);
        if(!leaf(path)||[".",".."].includes(leaf(path)))continue;
        if(f.kind==="directory")area.append(button("文件夹 · "+leaf(path),()=>{dir=path;return loadFiles()},"tree-leaf"));
        else if(f.kind==="file")entries.push({label:leaf(path),key:path,info:formatSize(f.size)});
      }
      if(!entries.length&&(windows||!info.length))area.append(element("p","这里没有可选文件。生成文件后可刷新列表。","flow-info"));
      const hidden=[...selected].filter(v=>!entries.some(e=>e.key===v));
      if(hidden.length)for(const path of hidden)entries.unshift({key:path,label:path,info:"已选"});
      chooseFiles(entries,area,selected);
      feedback.textContent=mode==="collect"?"通过控制台停止时自动保存。文件缺失会暂停停止操作。到期前请主动保存重要文件。":"保留原文件名。在项目内同名保存会生成新版本。";
    }
    async function loadFiles(){
      const stamp=++revision;
      reading=true;update();feedback.textContent="";
      const progress=element("progress");progress.setAttribute("aria-label","正在加载文件");
      area.replaceChildren(group("flow-progress",progress,element("small","正在加载文件…")));
      try{
        if(mode==="send"){
          const data=await list(dest.input.value);
          if(stamp!==revision)return;
          area.replaceChildren();drawSend(data);
        }else{
          const pending=area.firstElementChild;
          await drawGuest(stamp);pending.remove();
        }
      }catch(e){
        if(stamp!==revision||login.aborted)return;
        const reason=windows&&mode!=="send"?"暂时无法读取桌面。请等待 Windows 文件服务启动后重试。":ctx.userMessage(e);
        area.replaceChildren(group("flow-note",element("small",reason),button("重试",loadFiles)));
        if(mode!=="collect")selection().clear();
        if(mode==="collect"&&selection().size){later.input.value=[...selection()].join("\n");selection().clear();custom.open=true}
      }finally{if(stamp===revision){reading=false;update()}}
    }
    dest.input.onchange=()=>{if(mode==="send")loadFiles()};
    if(windows&&r.work?.vm?.project_mib&&teams)footer.append(button("打开数据盘",()=>drive(r),"team-share"));
    footer.append(button("收发记录",()=>finish("",dest.input.value,route()),"wb-link"));
    if(r.work?.vm?.can_snapshot)footer.append(button("管理快照",async()=>{await panels.close();location.hash="snapshots"},"wb-link"));
    if(!windows)footer.append(button("打开文件编辑器",async()=>{await panels.close();ctx.go(r.id,"editor")},"wb-link"));
    openPanel("文件与存储",element("strong",name(r)),body,footer);
    await loadFiles();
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
    if(teams&&teamId()){
      dest.input.disabled=true;
      dest.input.required=false;
      dest.label.hidden=true;
      if(!allowed(selected))dest.input.value="";
    }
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
      if(teams&&teamId())check(allowed(selected)&&dest.input.value===teamId(),"当前项目不可写，请切换到有创建权限的项目。");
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
    const {runIndex}=await import("./testing.js");
    const rows=await runIndex(ctx,api);
    if(ctx.access?.personal&&ctx.health?.qemu===1){
      const {loadTasks,taskList}=await import("./disks.js");
      const jobs=await loadTasks(ctx);
      const pending=jobs.filter(t=>!["ready","cancelled"].includes(t.phase));
      if(pending.length)rows.unshift(taskList(ctx,pending,"jobs"));
      const done=jobs.filter(t=>["ready","cancelled"].includes(t.phase));
      if(done.length)rows.push(disclosure("系统盘历史 · "+done.length,taskList(ctx,done,"jobs")));
    }
    return rows;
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
    const res=await request("v1/workflow/"+uuid(file.space)+(file.shared?"/shares/":"/files/")+uuid(file.id),{stream:true,signal:AbortSignal.timeout(480000)});
    const blob=await res.blob();
    check(blob.size===file.size&&await fileHash(await blob.arrayBuffer())===file.sha256,"下载校验失败。");
    downloadBlob(blob,leaf(file.path));notice("校验通过，已开始下载。");
  }
  async function drive(r){
    const guard=panels.guard(),{openDrive}=await import("./drive.js");if(guard())return openDrive(ctx,api,r);
  }
  const api={drive,sync,space,title,name,linkFor,filter,route,allowed,writable,call,list,finish,saveFrom,filesFor,choose,storage,tests,launchFiles,upload,download,viewState,
    catalog,teamId,switchSpace,teamPage,get inspecting(){return !!teams&&platformOnly(selected)},get teams(){return teams},get selected(){return selected},
     get home(){return home},get filtered(){return !!selected},get project(){return get(space())},get folder(){return lastPage},set folder(path){lastPage=path}};
  return api;
}
