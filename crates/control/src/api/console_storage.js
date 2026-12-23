// Project files are immutable versions. A live sandbox directory is not a
// project folder and stopping a sandbox never deletes a published version.
import {element,group,field,select,table,short,date} from "./ui.js";
import {finder,filters} from "./choices.js";
import {icon} from "./navigation.js";
import {formatSize,checkField,help,leaf,link} from "./flow.js";

const kinds={file:"文件",folder:"文件夹",build:"构建制品",result:"测试结果"};
const verbs={project_create:"新建项目",project_share:"调整权限",membership:"成员权限",project_update:"更新存储策略",file_move:"移动",file_delete:"删除",
  storage_import:"从沙箱保存",upload_start:"准备上传",upload_finish:"完成上传",artifact_publish:"发布制品",artifact_import:"导入制品",project_link:"关联项目",before_stop:"停止前收集",
  folder_create:"新建文件夹",download:"下载",storage_distribute:"分发文件",test_run:"提交测试",test_plan_create:"创建计划",test_decide:"处理测试",
  test_retry_failed:"重试",collected:"保存文件",delivered:"已送达",result:"收集结果",execution:"执行命令",restore:"恢复",snapshot:"创建快照",failed:"失败",passed:"通过",
  queued:"排队",starting:"启动",transferring:"传输",manual:"人工测试",executing:"测试中",collecting:"回收结果",held:"保留现场",releasing:"释放资源",cancelled:"取消"};
const status={accepted:"已受理",requested:"已请求",rejected:"未完成",opened:"已打开",editor:"可编辑",reader:"只读",removed:"已移除"};
function join(dir,name){return dir?dir+"/"+name:name}
export function createProject(ctx,api){
  const name=field("项目名称","","text",{placeholder:"例如，客户端兼容性",maxLength:96});
  ctx.openPanel("新建项目空间",element("p","文件、构建版本和测试记录独立保存。只有你主动邀请的成员能访问。"),
    ctx.form([name],"创建项目",async()=>{
      const result=await api.call(api.home.personal,"project_create",{name:name.input.value.trim()});
      await api.finish("项目已创建。",result.space,api.teams?"team-home":"files");
    }));
}
function manage(ctx,api,d){
  const {button,form,confirmAction}=ctx,id=d.space;
  const p=api.project;
  const quota=help(field("空间上限（MiB）",p.quota_mib??"","number",{min:0,required:false}),"留空沿用资源策略，0 暂停新增文件。");
  const days=help(field("新文件保留天数",p.retention_days??"","number",{min:1,required:false}),"留空表示长期保留。修改只影响之后写入的版本。");
  const number=f=>f.input.value===""?null:f.input.valueAsNumber;
  const settings=form([group("flow-pair",quota.label,days.label)],"保存策略",async()=>{
    await api.call(id,"project_update",{quota_mib:number(quota),retention_days:number(days)});
    await api.finish("已更新项目存储策略。",id);
  });
  if(p.personal||api.teams){ctx.openPanel(api.title(id)+" · 存储策略",settings);return}
  const type=select("成员类型",[["email","团队账号"],...(ctx.admin()?[["key_id","已签发的 API 密钥 ID"]]:[])]);
  const address=field("账号邮箱或密钥 ID","","email",{placeholder:"已激活的账号邮箱"});
  type.input.onchange=()=>{address.input.type=type.input.value==="email"?"email":"text";address.input.value="";address.input.placeholder=type.input.value==="email"?"已激活的账号邮箱":"只填 ID，不要填写令牌"};
  const role=select("文件权限",[["reader","只读 · 查看和下载"],["editor","编辑 · 上传、分发和管理文件"]]);
  const members=table(["成员","权限","操作"],d.members.map(m=>[m.label,m.role==="editor"?"编辑":"只读",
    button("移除",async()=>{
      if(!await confirmAction("移除后将失去这个项目空间的访问权。","移除成员"))return;
      await api.call(id,"project_share",{member:m.id,role:null});await api.finish("已移除成员。",id);
    },"danger")]),"还没有共享给其他人。");
  const advanced=element("details");advanced.append(element("summary","空间上限和保留时间"),settings);
  ctx.openPanel("管理项目 · "+api.title(id),element("p","共享项目中的文件和测试结果。沙箱、镜像和执行权限需独立授权。"),
    members,form([type,address,role],"保存成员权限",async()=>{
      const key=type.input.value;
      const value=key==="email"?address.input.value.trim():ctx.uuid(address.input.value.trim());
      await api.call(id,"project_share",{[key]:value,role:role.input.value});await api.finish("成员权限已生效。",id);
    }),advanced);
}
async function history(ctx,api,id){
  const {items}=await api.call(id,"history");
  ctx.openPanel("使用记录 · "+api.title(id),table(["时间","操作","操作人","结果"],items.map(i=>[
    date(i.at),verbs[i.action]||i.action,i.actor===api.home.actor?"我":short(i.actor),status[i.detail]||i.detail||"—"])));
}
export async function sharePicker(ctx,api,space,files,collect=null){
  const active=ctx.panels.guard();
  const list=await ctx.request("v1/workflow/"+ctx.uuid(space)+"/share-recipients");
  if(!active())return;
  const members=list.items.sort((a,b)=>a.label.localeCompare(b.label));
  if(!members.length)return ctx.openPanel("共享文件",element("p","没有其他已激活的账号。"));
  const recipient=select("共享给",[["","请选择同事"],...members.map(m=>[m.id,m.label])]);
  const filter=finder("筛选同事","按邮箱筛选");
  filter.label.hidden=members.length<7;
  filter.input.oninput=()=>{
    const term=filter.input.value.trim().toLowerCase();
    for(const opt of recipient.input.options)opt.hidden=!!opt.value&&!opt.text.toLowerCase().includes(term);
    if(recipient.input.selectedOptions[0]?.hidden)recipient.input.value="";
  };
  filter.input.onkeydown=e=>{if(e.key==="Enter")e.preventDefault()};
  const picked=group("flow-items",...files.map(f=>group("row",element("strong",f.path),element("small",f.version+" · "+formatSize(f.size)))));
  const hint=element("p","对方将在「我的文件」收到这次选中的版本，可下载或另存。你可以随时撤销共享，已下载或另存的副本仍会保留。","flow-info");
  if(collect)hint.textContent="确认后先在「"+api.title(space)+"」保存所选文件的版本，再发送给选中的同事。不会共享整块数据盘。"+hint.textContent;
  let next="",key;
  const recent=api.teams?.quickRecipients(members,recipient);
  const hours=select("有效期",[["24","1 天"],["168","7 天"],["720","30 天"],["8760","1 年"]]);
  hours.input.value="168";
  const extra=api.teams?group("flow-items",...members.map(m=>{
    const c=checkField(m.label);c.input.value=m.id;return c.label;
  })):null;
  const multi=element("details",null,"flow-attachments");
  if(extra)multi.append(element("summary","同时共享给其他成员"),extra);
  const form=ctx.form([picked,...(recent?[recent]:[]),filter.label,recipient.label,...(api.teams?[multi,hours]:[]),hint],"确认共享",async()=>{
    const users=new Set([ctx.uuid(recipient.input.value),...Array.from(extra?.querySelectorAll("input:checked")||[],b=>ctx.uuid(b.value))]);
    if(collect){
      files=await collect();
      collect=null;
      ctx.check(files.length&&files.every(f=>f.id),"尚未保存可共享的版本。");
    }
    const targets=Array.from(users);
    const fingerprint=JSON.stringify([targets,hours.input.value]);
    if(next!==fingerprint){next=fingerprint;key=targets.map(()=>ctx.key())}
    let count=0;
    for(const [i,to] of targets.entries()){
      try{
        const result=await api.call(space,api.teams?"share_versions":"file_share",{recipient:to,files:files.map(f=>f.id),...(api.teams?{hours:Number(hours.input.value)}:{})},key[i]);
        ctx.check(result.recipient===to&&result.shares?.length===files.length,"请刷新核对共享结果。");
        api.teams?.remember(to);count++;
      }catch(e){throw new Error("已完成 "+count+"/"+targets.length+" 人。"+ctx.userMessage(e))}
    }
    await ctx.panels.close();await ctx.refresh();ctx.notice("已将 "+files.length+" 个文件版本共享给 "+count+" 人，可在「我共享的」中撤销。");
  });
  ctx.openPanel("共享文件",form);
}

function sharedTable(ctx,api,space,items,sent){
  const {button,panels,openPanel,check,refresh,notice}=ctx;
  const rows=items.map(f=>{
    const actions=group("actions");
    if(sent)actions.append(button("撤销共享",async()=>{
      if(!await ctx.confirmAction("将从 "+f.peer+" 的「我的文件」中移除「"+f.path+"」。已下载和另存的副本会保留。","撤销共享"))return;
      const receipt=await api.call(space,"share_revoke",{share:f.id});
      check(receipt.revoked===f.id,"请刷新核对撤销结果。");
      await refresh();notice("已撤销共享。");
    },"danger"));
    else{
      actions.append(button("下载",()=>api.download({...f,space,shared:true})));
      if(api.allowed(space))actions.append(button("另存到我的文件",()=>{
        const path=field("文件名",f.path);
        const key=ctx.key();
        openPanel("另存为独立副本",ctx.form([path,element("small","保存后占用你的项目空间。即使分享人撤销，副本也会保留。")],"另存",async()=>{
          const result=await api.call(space,"share_save",{share:f.id,path:path.input.value.trim()},key);
          check(result.space===space&&result.sha256===f.sha256,"未能核对另存结果。");
          api.viewState("files").tab="all";api.viewState("files").query="";api.folder="";
          await panels.close();await refresh();notice("已另存 "+result.path);
        }));
      }));
    }
    return [group("wb-title",element("strong",f.path),element("small",f.version+" · "+formatSize(f.size))),f.peer,group("wb-title",element("span",date(f.created)),f.expires?element("small","到期 "+date(f.expires)):null),actions];
  });
  return table(["文件 / 版本",sent?"共享给":"分享人","共享时间","操作"],rows,"没有匹配的共享文件。");
}

export async function storageView(ctx,api){
  const {button,form,check,panels,openPanel,notice,confirmAction}=ctx;
  const id=api.space(),writable=api.allowed(id),mine=api.project.role==="owner";
  // Stored versions outlive the machine they came from. A stale viewer
  // or transient runtime failure must not take the file browser down.
  let unavailable=false;
  const optionalRuntime=async(operation,fallback)=>{
    try{return await operation}
    catch(e){
      if(ctx.login.aborted||e.status===401)throw e;
      unavailable=true;
      return fallback;
    }
  };
  const team=api.teams&&api.teamId()?await api.teams.load(id):null;
  const sharing=!!api.home.file_sharing&&(mine||!!team)&&!api.home.bound;
  const canShare=items=>sharing&&writable&&(mine||team?.abilities.share_files||items.every(f=>team?.requests.some(r=>r.actor===api.home.actor&&r.object===f.id&&r.purpose==="share"&&r.phase==="approved")));
  const [data,inventory,shares]=await Promise.all([api.list(id),optionalRuntime(ctx.inventory(),{rows:[]}),
    sharing?ctx.request("v1/workflow/"+ctx.uuid(id)+"/shares").catch(e=>{if(ctx.login.aborted||e.status===401)throw e;return null}):null]);
  const received=(shares?.objects||[]).filter(s=>!s.sent),sent=(shares?.objects||[]).filter(s=>s.sent);
  const active=api.filter(inventory.rows).filter(r=>r.box&&r.state==="running"&&!r.unassigned&&(!r.viewer||r.work?.vm?.desktop_tools));
  const actions=group("actions");
  const head=group("section-title flow-head",group("wb-title",element("h2","项目文件"),element("small",
    data.items.filter(f=>f.kind!=="folder").length+" 个版本 · 去重后占用 "+formatSize(data.stored_bytes)+
    (api.project.quota_mib==null?"":" · 空间上限 "+formatSize(api.project.quota_mib*1048576)))),actions);
  const add=button("新建文件夹",()=>{
    const name=field("文件夹名称","","text",{maxLength:96});
    openPanel("新建文件夹",form([name],"新建",async()=>{
      const s=name.input.value.trim();check(s&&!s.includes("/"),"请填写单个文件夹名称。");
      await api.call(id,"folder_create",{path:join(api.folder,s)});resetFilter();await panels.close();await ctx.refresh();notice("已创建 "+s);
    }));
  });
  const input=element("input");input.type="file";input.multiple=true;input.hidden=true;
  const browse=button("上传文件",()=>{input.value="";input.click()},"primary");
  browse.prepend(icon("import"));
  const project=button("项目管理",()=>{
    const choices=group("project-actions");
    if(!api.home.bound&&api.home.write)choices.append(button("新建项目",()=>createProject(ctx,api)));
    if(team)choices.append(button("项目设置",()=>api.teams.settings(id)),button("成员与权限",async()=>{await panels.close();location.hash="team"}));
    if(mine&&!api.home.bound&&writable)choices.append(button(api.project.personal||team?"存储策略":"项目成员与策略",()=>manage(ctx,api,data)));
    choices.append(button("使用记录",()=>history(ctx,api,id)));
    openPanel("项目管理 · "+api.title(id),element("p","文件原始大小 "+formatSize(data.logical_bytes)+"，去重后占用 "+formatSize(data.stored_bytes)+"。"),choices);
  });
  if(writable)actions.append(browse,add);
  actions.append(project);
  if(team)project.textContent="存储管理";
  const box=group("flow-storage",input);
  const view=api.viewState("files");
  const focus=location.hash.startsWith("#files/"+id+"/")?location.hash.split("/")[2]:null;
  const focused=focus&&data.items.find(item=>item.id===focus);
  if(focus){
    const match=focused;
    check(match,"文件版本不存在或已撤销。");
    api.folder="";view.tab="all";view.query=match.path;
  }
  const search=finder("搜索项目文件","文件名、版本、提交号",view.query);
  const strip=filters(ctx,"文件分类",[["all","全部文件"],["build","构建制品"],["result","测试结果"],
    ...(sharing&&api.project.personal?[["received","收到的共享",(shares?.received.length||0)+received.length]]:[]),
    ...(sharing?[["sent","我共享的",(shares?.sent.length||0)+sent.length]]:[])],view.tab,
    value=>{view.tab=value;api.folder="";render()});
  function resetFilter(){view.tab="all";view.query=search.input.value="";strip.apply("all")}
  const crumbs=group("flow-path");
  const area=group("flow-results");
  const batch=group("flow-batch");batch.hidden=true;
  const info=group("flow-progress");info.hidden=true;info.setAttribute("role","status");
  const drop=group("flow-drop",icon("import"),element("span","拖入文件即可上传"),element("small","单文件上限 "+formatSize(api.home.max_file_bytes)+" · 支持断点续传"));
  const pathFor=name=>join(api.folder,name);
  let uploading=false;
  const selected=new Map();
  async function upload(files){
    if(uploading||!files.length)return;
    uploading=true;browse.disabled=true;
    info.hidden=false;
    const progress=element("progress"),note=element("span");progress.setAttribute("aria-label","上传进度");
    info.replaceChildren(progress,note);
    const folder=api.folder;
    let index=0;
    try{
      for(const f of files){
        index++;
        await api.upload(id,f,join(folder,f.name),(label,value,max)=>{
          note.textContent=label+" · "+index+"/"+files.length+" · "+f.name;
          if(value===null||max===0)progress.removeAttribute("value");else{progress.max=max;progress.value=value}
        });
      }
      if(!ctx.login.aborted&&info.isConnected){resetFilter();api.folder=folder;await ctx.refresh();notice("已上传并校验 "+index+" 个文件。")}
    }catch(e){
      if(!ctx.login.aborted){
        progress.remove();note.textContent="已完成 "+(index-1)+" 个。"+ctx.userMessage(e);
        info.append(button("重试未完成文件",()=>upload(files.slice(index-1))));
      }
    }finally{uploading=false;browse.disabled=false}
  }
  input.onchange=()=>upload(Array.from(input.files));
  if(writable){
    box.addEventListener("dragover",e=>{if(e.dataTransfer.types.includes("Files")){e.preventDefault();drop.classList.add("flow-over")}});
    box.addEventListener("dragleave",e=>{if(!box.contains(e.relatedTarget))drop.classList.remove("flow-over")});
    box.addEventListener("drop",e=>{
      e.preventDefault();drop.classList.remove("flow-over");
      if(Array.from(e.dataTransfer.items).some(i=>i.webkitGetAsEntry?.()?.isDirectory))return notice("上传文件夹前请先压缩，或新建文件夹后选择文件。",true);
      upload(Array.from(e.dataTransfer.files));
    });
  }
  async function save(action,body,label){
    await api.call(id,action,body);
    if(panels.current())await panels.close();
    await ctx.refresh();notice(label);
  }
  function publish(f){
    const path=field("制品名称",leaf(f.path)),version=field("版本号","","text",{placeholder:"例如 v1.2.0"}),commit=field("提交号","","text",{required:false});
    openPanel("发布构建制品",element("p","在当前项目发布固定版本，复用原文件内容。"),form([path,version,commit],"发布版本",async()=>{
      await save("artifact_publish",{file:f.id,path:path.input.value.trim(),version:version.input.value.trim(),commit:commit.input.value.trim()},"构建版本已保存。");
    }));
  }
  function detail(f){
    const folder=f.kind==="folder",target=field("项目内路径",f.path);
    const row=group("actions",ctx.copyButton("复制 ID",f.id),!folder?ctx.copyButton("复制 SHA-256",f.sha256):null);
    if(writable&&!folder)row.append(button("发布为制品",()=>publish(f)));
    if(writable)row.append(button("删除",async()=>{
      if(await confirmAction("删除「"+f.path+"」"+(folder?"":" 的这个版本")+"？已分发的副本不受影响。","删除"))
        await save("file_delete",{file:f.id},"已删除。");
    },"danger"));
    if(api.teams&&!folder)row.append(ctx.copyButton("复制版本链接",api.teams.linkTo("files",id,f.id)),element("small","链接只供已有权限的成员使用。"));
    openPanel(f.path,element("p",kinds[f.kind]+" · "+formatSize(f.size)+" · "+date(f.created_at)),
      element("small","创建人 "+(f.actor===api.home.actor?"我":short(f.actor))+" · "+(f.expires_at?"保留至 "+date(f.expires_at):"长期保留")),
      f.source?element("code","来源 "+f.source):null,f.commit?element("code","提交 "+f.commit):null,row,
      writable?form([target],"移动或重命名",()=>save("file_move",{file:f.id,path:target.input.value.trim()},"已移动。")):null);
  }

  function selectedFiles(){
    batch.hidden=!selected.size;
    const targets=api.writable().filter(([space])=>space!==id);
    batch.replaceChildren(element("strong","已选 "+selected.size+" 个文件"),button("发送到沙箱",()=>api.choose(id,[...selected.values()])),
      button("创建测试任务",()=>api.choose(id,[...selected.values()],true),"primary"),
      ...(canShare([...selected.values()])&&[...selected.values()].every(f=>f.kind!=="folder")?[button("共享",()=>sharePicker(ctx,api,id,[...selected.values()]))]:[]),
      button("移动",()=>place(null)),button("复制到项目",()=>place(targets)),button("下载",async()=>{for(const f of selected.values())await api.download(f)}),
      button("删除",async()=>{
        if(!await confirmAction("将删除已选择的 "+selected.size+" 个文件版本。已送达沙箱的副本不受影响。","删除所选"))return;
        await batchAction(async f=>api.call(id,"file_delete",{file:f.id}));
      },"danger"),button("清空选择",()=>{selected.clear();render()}));
  }
  async function batchAction(fn){
    const count=selected.size;
    let done=0;
    for(const item of [...selected.values()]){
      try{await fn(item);done++;selected.delete(item.id)}
      catch(e){
        if(done){await panels.close();await ctx.refresh()}
        throw new Error("已完成 "+done+"/"+count+"。"+ctx.userMessage(e))
      }
    }
    if(panels.current())await panels.close();
    await ctx.refresh();notice("已处理 "+done+" 个文件版本。");
  }
  function place(targets){
    if(targets&&!targets.length)return ctx.openPanel("复制到项目",element("p","请先新建团队项目，或取得其他项目的编辑权限。"),
      !api.home.bound?button("新建项目",()=>createProject(ctx,api)):null);
    const target=targets?select("目标项目",targets):null;
    const folder=help(field("目标文件夹","","text",{required:false,placeholder:"留空表示根目录"}),"可填多级文件夹。同版本同路径的文件不会覆盖。");
    const keys=new Map([...selected.keys()].map(k=>[k,ctx.key()]));
    ctx.openPanel(target?"复制到项目":"移动所选文件",element("p",target?"目标项目中的成员将能查看这些副本。":"仅调整当前项目中的文件路径。"),
      form([...(target?[target]:[]),folder],target?"确认复制":"确认移动",()=>batchAction(f=>{
        const path=join(folder.input.value.trim(),leaf(f.path));
        return target?ctx.request("v1/workflow/"+ctx.uuid(id)+"/copies",{method:"POST",body:{file:f.id,target_space:target.input.value,path},
            key:keys.get(f.id),signal:AbortSignal.timeout(480000)}):api.call(id,"file_move",{file:f.id,path},keys.get(f.id));
      })));
  }
  function enter(folder){api.folder=folder;resetFilter();render()}
  function render(){
    const tab=view.tab;
    crumbs.hidden=tab!=="all"||!api.folder;
    crumbs.replaceChildren(button(api.title(id),()=>enter(""),"wb-link"));
    let path="";
    for(const name of api.folder.split("/").filter(Boolean)){
      path=join(path,name);const folder=path;
      crumbs.append(element("span","/"),button(name,()=>enter(folder),"wb-link"));
    }
    view.query=search.input.value;
    const text=view.query.trim().toLowerCase();
    const shared=sharing&&["sent","received"].includes(tab);
    if(writable)drop.hidden=shared;
    if(shared){
      selected.clear();selectedFiles();
      const items=shares?.[tab].filter(f=>[f.path,f.version,f.peer].join(" ").toLowerCase().includes(text));
      const objects=(tab==="sent"?sent:received).filter(s=>[s.title,s.peer].join(" ").toLowerCase().includes(text));
      area.replaceChildren();
      if(objects.length)area.append(api.teams.sharedObjects(objects,id));
      if(items?.length||!objects.length)area.append(items?sharedTable(ctx,api,id,items,tab==="sent"):group("flow-note","暂时无法读取共享列表。",button("重试",()=>ctx.refresh())));
      return;
    }
    const files=[],dirs=new Map();
    for(const f of data.items){
      if(focus&&f.id!==focus&&view.query===focused?.path)continue;
      if(text&&!([f.path,f.version,f.commit].join(" ").toLowerCase().includes(text)))continue;
      if(tab!=="all"){if(f.kind===tab)files.push(f);continue}
      const prefix=api.folder?api.folder+"/":"";
      if(!f.path.startsWith(prefix))continue;
      const rest=f.path.slice(prefix.length),key=rest.split("/")[0];
      if(!text&&rest.includes("/")){
        if(!dirs.has(key))dirs.set(key,{path:pathFor(key),kind:"folder"});
      }else if(f.kind==="folder")dirs.set(key,f);
      else files.push(f);
    }
    const rows=[...dirs.values(),...files].map(f=>{
      const folder=f.kind==="folder",tools=group("actions");
      const checkBox=checkField("选择 "+f.path,selected.has(f.id));
      checkBox.input.setAttribute("aria-label","选择 "+f.path);
      checkBox.label.lastElementChild.remove();
      checkBox.input.onchange=()=>{if(checkBox.input.checked)selected.set(f.id,f);else selected.delete(f.id);selectedFiles()};
      const label=button(tab==="all"&&!text?leaf(f.path):f.path,()=>folder?enter(f.path):detail(f),"wb-link");
      label.title=f.path;
      const caption=group("wb-title",label,element("small",[kinds[f.kind],f.kind==="build"?f.version:null,f.commit, f.run?"任务 "+short(f.run):null].filter(Boolean).join(" · ")));
      if(!folder){
        if(writable&&api.home.execute)tools.append(button("发送到沙箱",()=>api.choose(id,[f]),"wb-link"),button(team?"提交测试":"测试",()=>api.choose(id,[f],true),"wb-link"));
        if(canShare([f]))tools.prepend(button("共享",()=>sharePicker(ctx,api,id,[f]),"team-share"));
        else if(team&&writable){
          const pending=team.requests.some(r=>r.actor===api.home.actor&&r.object===f.id&&r.purpose==="share"&&r.phase==="pending");
          if(pending)tools.append(element("small","共享待审批"));
          else tools.prepend(button("申请共享",()=>api.teams.change(team,{action:"request",purpose:"share",object:f.id},{message:"已提交共享申请。"}),"team-share"));
        }
        tools.append(button("下载",()=>api.download(f)));
      }
      if(f.id){
        const more=button("",()=>detail(f),"file-details");
        more.title=folder?"管理文件夹":"详情";
        more.setAttribute("aria-label",more.title+" · "+f.path);more.append(icon("more"));tools.append(more);
      }
      const mark=group("flow-file-icon",icon(folder?"folder":f.kind==="build"?"box":f.kind==="result"?"tasks":"file"));
      mark.dataset.kind=f.kind;
      return [group("flow-file",(!folder&&writable&&api.home.execute)?checkBox.label:null,mark,caption),folder?"—":formatSize(f.size),
        folder?"—":f.source?short(f.source):"上传",date(f.created_at),tools];
    });
    const rendered=table(["名称 / 版本","大小","来源","保存时间","操作"],rows,text?"没有匹配的文件。":tab==="build"?"在文件详情中发布构建版本。":tab==="result"?"测试完成后可在这里查看输出和日志。":"还没有文件。可从沙箱保存结果，或将文件拖到这里。");
    const t=rendered.querySelector("table");
    if(t){t.setAttribute("aria-label",api.title(id)+"文件列表");rendered.tabIndex=0;rendered.setAttribute("role","region");rendered.setAttribute("aria-label","项目文件")}
    area.replaceChildren(rendered);selectedFiles();
  }
  search.input.oninput=render;
  box.append(group("sandbox-toolbar",strip.node,search.label),crumbs);
  if(writable)box.append(drop);
  box.append(info,batch,area);render();
  const out=[head,box];
  const volumes=api.filter(inventory.rows).filter(r=>r.work?.vm?.project_mib);
  if(volumes.length){
    const rows=volumes.map(r=>[api.name(r),formatSize(r.work.vm.project_mib*2**20),r.state==="running"?"已挂载":"已保留",
      r.member?"仅使用人可操作":!r.unassigned&&ctx.can("execute")&&r.state==="running"?group("actions",api.teams&&r.work.vm.desktop_tools?button("打开文件",()=>api.drive(r),"primary"):null,button("进入桌面",()=>ctx.go(r.id,"desktop"))):!r.unassigned&&r.state==="stopped"&&ctx.can("execute")&&ctx.can("write")?button("启动桌面",()=>ctx.act(r,"open")):"—"]);
    out.push(group("flow-stack",element("h2",api.teams?"沙箱数据盘 · GH-Projects":"Windows 项目盘"),element("small","数据盘归各自的沙箱使用。停止后保留，删除沙箱时一并删除。只共享你选中的文件版本。"),
      table(["沙箱","数据盘容量","状态","操作"],rows)));
  }
  if(active.length&&writable&&api.home.execute){
    const entries=active.map(r=>[api.name(r),r.viewer?"Windows 公共桌面":"工作目录",
      button("收发文件",()=>api.filesFor(r,"send","",false,id))]);
    out.push(group("flow-stack",element("h2","运行中的沙箱"),table(["沙箱","收发位置","操作"],entries)));
  }
  let retained;
  if(ctx.access?.personal){
    const items=await Promise.all(active.map(r=>optionalRuntime(ctx.optional(ctx.collection("v1/artifacts?sandbox_id="+ctx.uuid(r.box.id))),[])));
    retained=items.flatMap(x=>x||[]);
  }else retained=await optionalRuntime(ctx.optional(ctx.collection("v1/artifacts")),[]);
  if(unavailable)out.push(group("flow-note",element("small","部分沙箱状态暂不可用，项目文件仍可访问。"),button("重新检查沙箱",()=>ctx.refresh())));
  const available=(retained||[]).filter(f=>f.state==="available");
  if(available.length){
    const legacy=element("details",null,"flow-attachments");
    legacy.append(element("summary","沙箱保留的制品 · "+available.length),table(["制品","来源","大小","操作"],available.map(f=>[
      f.name,short(f.sandbox_id),formatSize(f.size_bytes),group("actions",
        writable?button("导入项目",()=>{
          const name=field("项目文件名",f.name),version=field("构建版本");
          openPanel("导入沙箱制品",form([name,version],"导入",()=>save("artifact_import",{artifact:f.id,path:name.input.value,version:version.input.value},"已导入并校验。")));
        }):null,
        button("下载",async()=>{
          const res=await ctx.request("v1/artifacts/"+ctx.uuid(f.id)+"/content",{stream:true});
          const blob=await res.blob();const {fileHash}=await import("./launch.js");
          check(blob.size===f.size_bytes&&await fileHash(await blob.arrayBuffer())===f.sha256,"制品校验失败。");
          const {downloadBlob}=await import("./flow.js");downloadBlob(blob,f.name);
        }),
        ctx.can("write")?button("删除",async()=>{
          if(!await confirmAction("删除沙箱制品 "+f.name+"？","删除"))return;
          const op=await ctx.remove("v1/artifacts/"+ctx.uuid(f.id));if(op?.id)await ctx.operation(op);await ctx.refresh();
        },"danger"):null)
    ])));
    out.push(legacy);
  }
  out.push(group("flow-note",link("快照管理","snapshots"),element("small","原生快照、个人磁盘快照和休眠恢复点"),link("查看分发与测试",api.route())));
  return out;
}
