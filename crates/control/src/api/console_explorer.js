// In-place project browser and text editor for a single authenticated sandbox.
import {element,group,field,short,bytes} from "./ui.js";
import {icon} from "./navigation.js";
const add=(dir,file)=>dir==="."?file:dir+"/"+file;
const leaf=s=>s.slice(s.lastIndexOf("/")+1);
const display=s=>s==="."?"/workspace":"/workspace/"+s;
const valid=s=>s&&s.trim()===s&&![".",".."].includes(s)&&!/[\\/\x00-\x1f]/.test(s)&&s.length<=240;
function human(n){return n<1024?n+" B":n<1048576?(n/1024).toFixed(1)+" KiB":bytes(n)}
export function explorer(ctx,record,focusEditor) {
  const {button,request,post,remove,confirmAction,check,notice,userMessage,base64,decode,operations,panels}=ctx;
  const box=record.box,endpoint="v1/sandboxes/"+box.id;
  const writable=ctx.can("write");
  const start=record.project?"volumes/project":record.binding&&record.binding.persistence!=="memory"?"project":".";
  let cwd=start,epoch=0,selected=null,alive=true,original="",dirty=false,editing=0;
  const list=group("file-tree");
  const pathButton=element("code",display(cwd));
  const detail=element("small","选择左侧的文本文件，或新建文件。");
  const editor=group("wb-stack file-edit",detail);
  const side=group("file-browser");
  const upload=element("input");upload.type="file";upload.multiple=true;upload.hidden=true;upload.name="upload";
  let saveCurrent,asking;
  const ask=async()=>{
    if(!dirty)return true;
    const dialog=element("dialog",null,"confirmation");
    const title=element("h2","文件尚未保存");
    const cancel=element("button","留在编辑器");
    cancel.autofocus=true;
    const discard=element("button","放弃修改","danger");
    const save=element("button","保存并继续","primary");
    dialog.setAttribute("aria-label","文件尚未保存");
    dialog.append(title,element("p",display(selected)),group("actions",cancel,discard,save));
    document.body.append(dialog);
    const revision=editing;
    let drop=false;
    discard.onclick=()=>{drop=true;cancel.click()};
    const keep=await panels.confirm(dialog,cancel,save);
    if(!alive||revision!==editing||ctx.login.aborted)return false;
    if(drop){dirty=false;return true;}
    if(!keep)return false;
    try{
      await saveCurrent?.();
      return !dirty;
    }catch(error){
      notice(userMessage(error),true);
      return false;
    }
  };
  function dirtyGuard(){
    if(!dirty)return Promise.resolve(true);
    if(!asking)asking=ask().finally(()=>{asking=null});
    return asking;
  }
  const get=path=>request(endpoint+"/files?"+new URLSearchParams({path}));
  const put=(path,data)=>request(endpoint+"/files",{method:"PUT",body:{path,data_base64:base64(data)},signal:AbortSignal.timeout(120000)});
  function actions(path){
    const name=leaf(path);
    const download=button("下载",async()=>{
      const f=await get(path),a=element("a");
      check(f.data_base64!=null,"文件读取失败。");
      a.href=URL.createObjectURL(new Blob([decode(f.data_base64)]));a.download=name;a.click();
      setTimeout(()=>URL.revokeObjectURL(a.href),30000);notice("已请求下载 "+name);
    });
    const keep=button("存为制品",async()=>{
      const origin=panels.current();
      await operations.run("保存制品 "+name,async()=>{
        const made=await post(endpoint+"/artifacts",{path,name});
        await ctx.operation(made.operation,180000);
        const current=await request("v1/artifacts/"+ctx.uuid(made.artifact.id));
        check(current.state==="available","制品尚未可用。请在存储页面核对。");
        if(origin&&panels.current()===origin)await panels.close();
      },{open:()=>{location.hash="files"}});
    });
    const discard=button("删除",async()=>{
      if(!await confirmAction("确定删除 "+display(path)+"？","删除文件"))return;
      await remove(endpoint+"/files?"+new URLSearchParams({path}));
      if(selected===path){dirty=false;selected=null;editing++;editor.replaceChildren(detail);}
      await refresh();notice("文件已删除");
    },"danger");
    return group("actions",download,writable&&ctx.flow?button("存到项目",()=>ctx.flow.saveFrom(record,path)):null,
      writable&&ctx.flow?button("发送到…",()=>ctx.flow.saveFrom(record,path,true)):writable&&ctx.access?.global_access!==false?button("复制到…",()=>ctx.center().copyFile(box,path)):null,writable&&ctx.capable(box,"artifacts")?keep:null,writable?discard:null);
  }
  async function edit(path,create=false){
    if(!await dirtyGuard())return;
    const seq=++editing;
    const current=create?"":(await get(path)).data_base64;
    if(!alive||seq!==editing)return;
    selected=path;dirty=false;original=current;saveCurrent=null;focusEditor();
    const name=element("strong",display(path));
    const tools=actions(path);
    let value;
    try{
      const buffer=decode(current);
      if(buffer.byteLength>2*1024**2||buffer.includes(0))throw new Error();
      value=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(buffer);
    }catch{
      editor.replaceChildren(name,element("p","二进制文件、非 UTF-8 文本或大于 2 MiB 的文件请下载后查看。"),tools);return;
    }
    const input=element("textarea");input.name="contents";input.value=value;
    input.setAttribute("aria-label","编辑 "+leaf(path));input.autocomplete="off";input.autocapitalize="off";input.spellcheck=false;
    input.wrap="off";input.readOnly=!writable;
    let fresh=create;
    const status=element("small",fresh?"新文件":"已读取");status.setAttribute("role","status");
    const commit=async()=>{
      if(seq!==editing)return;
      const saved=input.value;
      const data=new TextEncoder().encode(saved);
      check(data.length<=2*1024**2,"文本超出编辑上限。");
      if(!fresh){
        const checkFile=await get(path);
        check(checkFile.data_base64===original,"远端文件已更新，请先复制修改内容再重新打开，避免覆盖。");
      }else{
        const parent=path.includes("/")?path.slice(0,path.lastIndexOf("/")):".";
        const items=await request(endpoint+"/directories?"+new URLSearchParams({path:parent}));
        check(!items.some(item=>leaf(item.path)===leaf(path)),"文件已存在，请从目录打开它。");
      }
      check(alive&&seq===editing,"文件选择已变化，请重新确认。");
      await put(path,data);
      const readback=await get(path);
      check(readback.data_base64===base64(data),"写入后的文件内容不匹配，请刷新核对。");
      if(seq!==editing)return;
      original=readback.data_base64;fresh=false;dirty=input.value!==saved;
      status.textContent=dirty?"仍有新修改":"已写入沙箱";tools.hidden=false;
      notice("文件已保存到当前沙箱");await refresh();
    };
    let saving;
    saveCurrent=()=>saving??=(commit().finally(()=>{saving=null}));
    const save=button("保存文件",saveCurrent,"primary");
    tools.hidden=fresh;save.hidden=!writable;
    if(!writable)status.textContent="只读";
    input.oninput=()=>{dirty=true;status.textContent="尚未保存"};
    input.onkeydown=e=>{
      if(writable&&(e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==="s"){e.preventDefault();save.click();}
      else if(e.key==="Tab"&&!e.shiftKey&&!e.ctrlKey&&!e.metaKey&&!e.altKey&&e.target.dataset.indent==="true"){
        e.preventDefault();input.setRangeText("  ",input.selectionStart,input.selectionEnd,"end");input.oninput();
      }
    };
    editor.replaceChildren(group("row",name,group("actions",status,save)),input,tools);
    input.focus();
  }
  function create(){
    const name=field("文件名","","text",{placeholder:"main.py",maxLength:240});
    panels.open("新建文件",ctx.form([name],"打开编辑器",async()=>{
      const filename=name.input.value.trim();
      check(valid(filename),"请使用单个文件名。");
      await panels.close();
      await edit(add(cwd,filename),true);
    }));
  }
  async function refresh(path=cwd){
    const rev=++epoch;
    list.setAttribute("aria-busy","true");
    try{
      const entries=await request(endpoint+"/directories?"+new URLSearchParams({path}));
      if(!alive||epoch!==rev)return;
      cwd=path;pathButton.textContent=display(cwd);
      up.disabled=cwd===".";
      const rows=entries.map(item=>{
        const title=leaf(item.path);
        check(valid(title),"无法识别目录项。");
        const file=add(cwd,title),folder=item.kind==="directory";
        const choice=button(title,()=>folder?refresh(file):edit(file),"tree-leaf");
        choice.prepend(icon(folder?"folder":"file"));choice.title=title;
        if(!folder)choice.append(element("small",human(item.size??0)));
        return choice;
      });
      list.replaceChildren(...(rows.length?rows:[element("small","目录为空。可拖入文件或新建文件。")]));
    }catch(error){if(alive)list.replaceChildren(element("p",userMessage(error),"error"),button("重试",()=>refresh(path)))}
    finally{if(rev===epoch)list.removeAttribute("aria-busy")}
  }
  async function transfer(files){
    check(writable,"此密钥只能读取文件。");
    const dir=cwd;
    const incoming=Array.from(files);
    if(!incoming.length)return;
    check(incoming.length<=64&&incoming.every(f=>valid(f.name)&&f.size<=16*1024**2),"请选择不超过 64 个文件，每个最大 16 MiB。");
    const existing=await request(endpoint+"/directories?"+new URLSearchParams({path:dir}));
    const overlap=incoming.filter(f=>existing.some(e=>leaf(e.path)===f.name));
    if(overlap.length&&!await confirmAction("将覆盖 "+overlap.length+" 个同名文件。","覆盖"))return;
    await operations.run("上传 "+incoming.length+" 个文件",async()=>{
      for(const file of incoming){
        ctx.login.throwIfAborted();
        const data=new Uint8Array(await file.arrayBuffer());
        const dest=add(dir,file.name);
        await put(dest,data);
        check((await get(dest)).data_base64===base64(data),"上传校验失败 · "+file.name);
      }
    });
    if(alive)await refresh();
  }
  const up=button("上级",()=>refresh(cwd.includes("/")?cwd.slice(0,cwd.lastIndexOf("/")):"."));
  const load=button("上传",()=>upload.click());
  const reload=button("刷新",()=>refresh());
  upload.onchange=async()=>{try{await transfer(upload.files)}catch(e){notice(userMessage(e),true)}finally{upload.value=""}};
  side.ondragover=e=>{e.preventDefault();side.classList.add("file-drop")};
  side.ondragleave=()=>side.classList.remove("file-drop");
  side.ondrop=e=>{e.preventDefault();side.classList.remove("file-drop");transfer(e.dataTransfer.files).catch(e=>notice(userMessage(e),true))};
  side.append(group("row",element("strong","项目文件"),reload),pathButton,
    group("actions",up,writable?button("新建",create):null,writable?load:null),list,upload);
  if(writable)side.append(button("更多文件操作",()=>ctx.files(box,cwd),"wb-link"));
  return {side,editor,create,edit,refresh,dirtyGuard,dirty:()=>dirty,dispose:()=>{alive=false;epoch++;editing++;}};
}
