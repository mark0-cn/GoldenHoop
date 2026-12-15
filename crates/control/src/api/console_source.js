// Only the files explicitly reviewed in the browser cross the client boundary.
import {element,field,group,bytes} from "./ui.js";
import {selection,syncProject,sourceState,fileHash,fold} from "./launch.js";

export function projectTools(ctx,record,files){
  const {button,login,openPanel,panels,operations,check,request}=ctx;
  const b=record.binding;
  const endpoint="v1/sandboxes/"+ctx.uuid(b.sandbox_id);
  async function download(){
    if(!await files.dirtyGuard())return;
    await operations.run("导出项目变更",async()=>{
      const res=await request("v1/sandboxes/"+ctx.uuid(b.id)+"/source",{method:"POST",stream:true,
        body:{generation:b.generation,sandbox_id:b.sandbox_id,action:"export"},signal:AbortSignal.timeout(300000)});
      const data=await res.arrayBuffer();
      check(data.byteLength<=16*1024**2 && res.headers.get("etag")==='"'+await fileHash(data)+'"',"导出内容校验失败，请重试。");
      const a=element("a");
      a.href=URL.createObjectURL(new Blob([data],{type:"application/zip"}));
      a.download="changes-"+b.id.slice(0,8)+".zip";a.click();setTimeout(()=>URL.revokeObjectURL(a.href),20000);
    },{success:"已导出变更包，包含文件、删除清单和可生成的文本补丁。"});
  }
  async function synchronize(){
    if(!await files.dirtyGuard())return;
    const picker=field("选择本地项目目录","","file",{multiple:true});
    picker.input.setAttribute("webkitdirectory","");
    const preview=group("wb-stack");
    let selected=null,epoch=0;
    const form=ctx.form([picker,element("small","从电脑同步到当前沙箱。只更新新增或远端未改动的文件，不会自动删除文件。跳过凭据、依赖和构建目录。"),preview],
      "同步并保存版本",async()=>{
        const choice=selected;
        check(choice,"请等待文件比对完成。");
        await operations.run("同步到「"+record.name+"」",async()=>{
          const before=await sourceState(ctx,b,"inspect");
          check(choice.items.every(x=>before[x.name]===choice.before[x.name]),"比对后远端文件发生了变化，请重新选择。");
          const uploaded=await syncProject(ctx,b.sandbox_id,choice);
          const after=await sourceState(ctx,b,"inspect");
          check(Object.keys(uploaded).every(k=>after[k]===uploaded[k]),"远端文件校验失败，请检查结果。");
          const body={...choice.baseline,...uploaded};
          await request(endpoint+"/files",{method:"PUT",body:{path:".dev-cache/source.json",
            data_base64:ctx.base64(new TextEncoder().encode(JSON.stringify(body)))}});
          const saved=await request("v1/sandboxes/"+ctx.uuid(b.id)+"/lifecycle",{method:"POST",
            body:{action:"save",generation:b.generation,sandbox_id:b.sandbox_id},signal:AbortSignal.timeout(320000)});
          check(saved.sandbox_id===b.sandbox_id&&saved.id===b.id,"保存结果与目标不符。");
        });
        if(panels.current()===origin)await panels.close();
        await files.refresh();
      });
    const submit=form.querySelector("button.primary");
    submit.disabled=true;
    picker.input.onchange=async()=>{
      const seq=++epoch;
      submit.disabled=true;selected=null;
      preview.replaceChildren(element("p","正在比对本地和远端文件…"));
      try{
        const source=selection(picker.input.files),expected=Object.create(null);
        const before=await sourceState(ctx,b,"inspect");
        const prior=await request(endpoint+"/files?path=.dev-cache%2Fsource.json").catch(e=>{if(e.status!==404)throw e;return null});
        const baseline=prior?JSON.parse(new TextDecoder().decode(ctx.decode(prior.data_base64))):{};
        const conflicts=[],items=[];
        for(const item of source.items){
          login.throwIfAborted();
          const name=item.name;
          const hash=await fileHash(await item.file.arrayBuffer());
          expected[name]=hash;
          if(hash===before[name]||hash===baseline[name])continue;
          if(before[name]!==baseline[name])conflicts.push(name);else items.push(item);
        }
        if(seq!==epoch)return;
        preview.replaceChildren(element("strong","可同步 "+items.length+" 个 · 冲突 "+conflicts.length+" 个 · 已跳过 "+source.skipped+" 个"),
          element("small","本次上传 "+bytes(items.reduce((n,v)=>n+v.file.size,0))));
        if(items.length)preview.append(fold("核对上传文件",element("pre",items.map(x=>x.name).join("\n"))));
        if(conflicts.length)preview.append(element("p","下列文件两侧均有变动，将保留原样。建议先导出变更。","inline-note"),element("pre",conflicts.join("\n")));
        if(items.length){selected={kind:"folder",items,expected,before,baseline};submit.disabled=false;}
      }catch(e){if(seq===epoch)preview.replaceChildren(element("p",ctx.userMessage(e),"error"))}
    };
    const origin=openPanel("项目同步",form);
  }
  const explain=()=>{
    openPanel("同步与导出",element("p","同步时先比对本地和沙箱。导出包含相对首次导入或最近同步的新增、修改和删除清单，压缩包最多 16 MiB。"),
      element("small","没有导入记录时按新增文件导出。二进制文件和缺少原文的文件以完整内容返回。更大的项目请先保存，再从保存记录下载。"),
      group("actions",button("同步本地项目",synchronize),button("导出变更",download,"primary")));
  };
  return button("同步与导出",explain,"wb-link");
}
