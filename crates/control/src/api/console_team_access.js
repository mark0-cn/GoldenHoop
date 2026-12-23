// Batch edits carry only touched fields. A mixed checkbox never removes
// a grant from the other images unless the operator explicitly changes it.
import {element as el,group,select,bytes,short,date} from "./ui.js";
import {finder,matchesEnvironment} from "./choices.js";
const options=[["use_image","使用",1],["snapshot","快照",2],["maintain","维护",4],["delegate","再授权",8]];
const rights=mask=>options.filter(([, ,bit])=>mask&bit).map(([,label])=>label).join("、")||"无";
const key=image=>({id:image.id,sha256:image.sha256});
const ref=i=>i.title+" · "+(i.version||"版本未标注");
export function teamAccess({ctx,api,btn,load,change,role,caption,actions,row,hint,head,all,ownerLabel}){
  const {request,panels,openPanel,check,confirmAction,teamCheck}=ctx;
  function subjects(info){
    return [["role:editor","开发组"],["role:tester","测试组"],["role:maintainer","维护者"],
      ...info.groups.map(g=>["group:"+g.id,"组 · "+g.name]),
      ...info.members.filter(m=>m.role!=="owner"&&m.role!=="reader"&&!m.label.startsWith("API ·")).map(m=>["user:"+m.id,m.label])];
  }
  function origin(data,img){
    if(!img.grants)return "我可以 · "+rights(img.rights);
    const keys=new Map(subjects(data));
    const labels=img.grants.filter(g=>!g.expires||g.expires>Date.now()).map(g=>(keys.get(g.subject)||"已失效")+" · "+(g.denied?"限制访问":rights(g.allowed)));
    return labels.join("　")||"尚未授权给成员";
  }
  async function link(space=null,initial=null){
    const still=panels.guard();
    const [index,registry]=await Promise.all([all(),request("v1/qemu/images")]);
    if(!still())return;
    const teams=index.items.filter(s=>s.state==="active"&&(!space||s.id===space));
    if(!teams.length){openPanel("分配镜像",hint("当前没有可分配的团队项目。请先新建项目。"));return}
    const projectName=s=>ownerLabel(s)?s.name+" · "+ownerLabel(s):s.name;
    const projects=teams.map(s=>[s,teamCheck(projectName(s),s.id===space||teams.length===1)]);
    const picker=group("flow-items",...projects.map(([,m])=>m.label));
    const source=registry.items.filter(i=>i.admin_only&&i.phase==="review"&&i.spec.os==="windows"&&!i.spec.managed&&i.sha256);
    const selected=source.map(i=>[i,teamCheck(i.spec.name+" · "+(i.image_version||"版本未标注"),i.id===initial)]);
    const search=finder("搜索待分配镜像","系统、软件、版本或 ID");
    const list=group("flow-items",...selected.map(([,control])=>control.label));
    const edit=()=>{
      for(const [im,c] of selected)c.label.hidden=!matchesEnvironment(search.input.value,im.spec.name,im.image_version,im.id);
    };
    search.input.oninput=edit;
    const flags=options.map(([,label],i)=>teamCheck(label,i===0));
    flags[0].input.disabled=true;
    const limit=el("fieldset",null,"role-row");limit.append(el("legend","允许负责人分配的权限上限"),...flags.map(f=>f.label));
    const selectAll=btn("选中筛选结果",()=>{for(const [,f] of selected)if(!f.label.hidden)f.input.checked=true;summary()});
    const clear=btn("清空选择",()=>{for(const [,f] of selected)f.input.checked=false;summary()});
    const counts=el("small");counts.setAttribute("role","status");
    const cleared=teamCheck("已逐一核对所选版本，确认已清理个人数据、凭据和自动登录信息，并处理了机器身份。");
    cleared.input.required=true;
    const summary=()=>{cleared.input.checked=false;counts.textContent="已选 "+selected.filter(([,x])=>x.input.checked).length+" 个版本 · "+projects.filter(([,x])=>x.input.checked).length+" 个项目"};
    list.onchange=picker.onchange=summary;summary();
    const panel=ctx.form([el("strong","分配到项目"),picker,el("strong","选择已完成管理员试用的版本"),search.label,actions(selectAll,clear),list,
      limit,counts,cleared.label,hint("只建立版本引用，不复制基础盘。项目负责人可在上限内分配权限。降低上限会同步收回超出范围的授权。")],"确认分配",async()=>{
      const to=projects.filter(([,f])=>f.input.checked).map(([s])=>s),images=selected.filter(([,f])=>f.input.checked).map(([v])=>key(v));
      check(to.length&&images.length,"请选择项目和镜像版本。");
      check(cleared.input.checked,"请先核对所选版本的发布条件。");
      const ceiling=flags.reduce((v,f,i)=>v+(f.input.checked?options[i][2]:0),0);
      if(!await confirmAction(to.map(projectName).join("、")+" 将可使用 "+images.length+" 个版本（"+selected.filter(([,f])=>f.input.checked).map(([i])=>i.spec.name+" "+(i.image_version||short(i.id))).join("、")+"）。权限上限为 "+rights(ceiling)+"。旧版镜像的权限不会自动继承。","分配镜像"))return;
      const done=[];
      try{
        for(const team of to){
          const receipt=await change(team,{action:"link_images",images,ceiling,confirmed_clean_sha256:[...new Set(images.map(v=>v.sha256))]},{quiet:true});
          check(receipt.linked?.length===images.length,"镜像绑定结果未确认。");
          done.push(projectName(team));
        }
      }catch(e){throw new Error((done.length?"已分配给 "+done.join("、")+"。":"")+"请刷新核对项目状态。"+ctx.userMessage(e))}
      await panels.close();await ctx.refresh();ctx.notice("已分配 "+images.length+" 个镜像版本。请按组设置使用权限。");
      if(to.length===1){
        const t=await load(to[0].id);
        grant(t,t.images.filter(v=>images.some(i=>i.id===v.id)));
      }
    });
    openPanel("分配镜像到项目",source.length?panel:hint("暂无可分配的受限 Windows 版本。请在平台镜像中先完成试用和审核。"));
  }
  function grant(info,initial,focus=""){
    const candidates=info.images.filter(i=>i.available&&i.grants&&i.grantable);
    if(!candidates.length){openPanel("镜像授权",hint("请先由平台管理员添加可分配的镜像版本。"));return}
    const targets=candidates.map(i=>[i,teamCheck(ref(i),initial.some(t=>t.id===i.id))]);
    const list=group("flow-items",...targets.map(([,c])=>c.label));
    const selectAll=teamCheck("全选可管理版本");
    const fields=group("wb-stack grant-scopes");
    const preview=el("p",null,"team-summary");preview.setAttribute("role","status");
    const touched=new Map(),selection=()=>targets.filter(([,c])=>c.input.checked).map(([t])=>t);
    const latest=(image,k)=>image.grants.find(v=>v.subject===k);
    const ceiling=()=>selection().reduce((mask,i)=>mask&i.grantable,15);
    const mask=(img,p)=>{
      let m=latest(img,p.subject)?.allowed||0;
      for(const [id,,bit] of options)if(p[id]!=null)m=p[id]?m|bit:m&~bit;
      return m;
    };
    const submit=btn("保存授权",async()=>{
      check(selection().length&&touched.size,"请选择镜像并调整权限。");
      const patches=[...touched.values()];
      if(patches.some(p=>Object.values(p).includes(false)||p.deny)&&!await confirmAction(preview.textContent+" 只调整已修改的项目。","更新镜像权限"))return;
      await change(info,{action:"authorize",images:selection().map(key),patches},{message:"已更新 "+info.name+" 的 "+selection().length+" 个镜像版本。"});
    },"primary");
    const reset=btn("重置修改",()=>{touched.clear();draw()});
    function summary(){
      let added=0,removed=0;
      for(const img of selection())for(const [s,p] of touched){
        const old=latest(img,s)?.allowed||0,next=mask(img,p);
        for(const [,,bit] of options)if((old&bit)!==(next&bit))next&bit?added++:removed++;
      }
      submit.disabled=!touched.size||!selection().length;
      for(const [,b] of targets)b.input.disabled=!!touched.size;
      selectAll.input.disabled=!!touched.size;
      reset.hidden=!touched.size;
      preview.textContent="已选 "+selection().length+" 个版本 · 新增 "+added+" 项 · 撤销 "+removed+" 项 · 调整 "+touched.size+" 个对象";
    }
    function draw(){
      const count=selection().length;
      selectAll.input.checked=count===targets.length;selectAll.input.indeterminate=count>0&&count<targets.length;
      fields.replaceChildren();
      const ordered=subjects(info);
      if(focus)ordered.sort((a,b)=>Number(b[0]===focus)-Number(a[0]===focus));
      for(const [subject,title] of ordered){
        const controls=el("fieldset",null,"role-row");
        controls.append(el("legend",title));
        const cells=new Map();
        const patch=()=>{if(!touched.has(subject))touched.set(subject,{subject});return touched.get(subject)};
        const flags=selection().map(i=>latest(i,subject));
        const fill=(id,b)=>{const v=cells.get(id);v.checked=b;v.indeterminate=false;patch()[id]=b};
        for(const [id,label,bit] of options){
          const seen=flags.filter(g=>(g?.allowed||0)&bit).length;
          const f=teamCheck(label,count>0&&seen===count);
          const box=f.input;cells.set(id,box);
          box.indeterminate=seen>0&&seen<count;
          box.disabled=!count||!(ceiling()&bit);
          box.setAttribute("aria-label",title+" "+label);
          box.onchange=()=>{
            fill(id,box.checked);
            if(id==="snapshot"&&box.checked)fill("use_image",true);
            if(id==="use_image"&&!box.checked)fill("snapshot",false);
            summary();
          };
          controls.append(f.label);
        }
        if(subject.startsWith("user:")&&(info.role==="owner"||info.platform)){
          const block=teamCheck("限制访问",count>0&&flags.every(g=>g?.denied));
          block.input.indeterminate=flags.some(g=>g?.denied)&&!block.input.checked;
          block.input.disabled=!count;
          block.input.onchange=()=>{patch().deny=block.input.checked;summary()};
          controls.append(block.label);
        }
        const prompt=flags.some(g=>g?.expires&&g.expires<=Date.now())?"已过期，需重新选择":flags.some(g=>g?.expires)?"部分授权有期限":"沿用原有效期";
        if(info.platform||info.role==="owner"){
          const expiry=select("有效期",[["",prompt],["24","1 天"],["168","7 天"],["720","30 天"],["none","长期"]]);
          expiry.input.required=false;expiry.input.disabled=!count;
          expiry.input.setAttribute("aria-label",title+" 有效期");
          expiry.input.onchange=()=>{
            const p=patch();delete p.expires;delete p.clear_expiry;
            if(expiry.input.value==="none")p.clear_expiry=true;
            else if(expiry.input.value)p.expires=Date.now()+Number(expiry.input.value)*3600000;
            if(Object.keys(p).length===1)touched.delete(subject);
            summary();
          };
          controls.append(expiry.label);
        }
        fields.append(controls);
      }
      summary();
    }
    list.onchange=draw;
    selectAll.input.onchange=()=>{for(const [,c] of targets)c.input.checked=selectAll.input.checked;draw()};
    draw();
    openPanel("镜像授权 · "+info.name,selectAll.label,list,hint("横线表示各版本权限不同，只更新改过的项。勾选快照会同时授予使用权。个人限制优先于分组授权。只有长期权限可以再授权。"),
      fields,preview,group("form-actions",btn("取消",()=>panels.back(),"form-cancel"),reset,submit));
  }
  function defaults(info,img){
    const old=img.boot_defaults;
    const options=(list,value,unit)=>[...new Set([...list,value])].sort((a,b)=>a-b).map(n=>[String(n),n+" "+unit]);
    const cores=(old?.cpu_millis||2000)/1000,ram=(old?.memory_mib||4096)/1024;
    const cpu=select("默认 CPU",options([1,2,4,6,8,12,16,24,32],cores,"核"));
    const memory=select("默认内存",options([0.5,1,2,4,6,8,12,16,24,32,64],ram,"GiB"));
    cpu.input.value=String(cores);memory.input.value=String(ram);
    const save=reset=>change(info,{action:"image_defaults",image:img.id,
      cpu_millis:reset?null:Number(cpu.input.value)*1000,memory_mib:reset?null:Number(memory.input.value)*1024},
      {message:reset?"已恢复平台默认值。":"已保存本项目的启动规格。"});
    openPanel("启动规格 · "+ref(img),ctx.form([hint("只对「"+info.name+"」中新建的环境生效。仍按成员配额和节点余量分配。"),
      group("wb-fields",cpu.label,memory.label)],"保存启动规格",()=>save(false)),old?btn("恢复平台默认值",()=>save(true),"wb-link"):null);
  }
  function section(info){
    const can=info.state==="active"&&info.images.some(i=>i.available&&i.grants&&i.grantable);
    const checks=[];
    const selected=()=>checks.filter(([,f])=>f.input.checked).map(([i])=>i);
    const selectAll=teamCheck("全选镜像版本");
    const batch=btn("批量授权",()=>grant(info,selected()),"primary");
    const update=()=>{
      const used=selected().length;
      selectAll.input.checked=!!used&&used===checks.length;
      selectAll.input.indeterminate=used>0&&used<checks.length;
      batch.textContent=used?"批量授权（"+used+"）":"批量授权";
    };
    selectAll.input.onchange=()=>{for(const [,f] of checks)f.input.checked=selectAll.input.checked;update()};
    const list=group("box team-images");
    const toolbar=head("项目镜像",info.platform&&info.state==="active"?btn("添加镜像",()=>link(info.id),"","plus"):null,can?batch:null);
    if(can)list.append(row(selectAll.label,hint("项目引用基础盘，实际用量按各自的写入方式计算。")));
    for(const img of info.images){
      let choose=null;
      if(can&&img.available&&img.grants&&img.grantable){
        const f=teamCheck("");f.input.setAttribute("aria-label","选择 "+ref(img));f.input.onchange=update;
        checks.push([img,f]);choose=f.label;
      }
      const env="qemu-"+img.id.replaceAll("-","");
      const offer=info.state==="active"&&img.available;
      const approve=offer&&info.role!=="reader"&&info.role!=="platform";
      const requestRight=(purpose,label)=>info.requests?.some(r=>r.purpose===purpose&&r.object===img.id&&r.actor===api.home.actor&&r.phase==="pending")?hint("已申请，等待审核"):btn(label,()=>change(info,{action:"request",purpose,object:img.id},{message:"已提交访问申请。"}));
      const line=caption(img.title,[img.version||"版本未标注",img.bytes?bytes(img.bytes):"",img.boot_defaults?(img.boot_defaults.cpu_millis/1000)+" 核 / "+(img.boot_defaults.memory_mib/1024)+" GiB":"",img.available?origin(info,img):"已停用"].filter(Boolean).join(" · "));
      const buttons=actions(choose?btn("授权",()=>grant(info,[img]),"team-share","people"):null,
        approve&&img.rights&4?btn("启动规格",()=>defaults(info,img)):null,
        approve&&!(img.rights&1)?requestRight("use","申请使用"):null,
        approve&&(img.rights&1)&&!(img.rights&2)&&(img.ceiling&2)?requestRight("snapshot","申请快照"):null,
        approve&&img.rights&1?btn("启动桌面",()=>ctx.launch("windows",{environment:env,desktop:true}),"terminal-action"):null,
        info.platform&&info.state==="active"?btn("解除关联",async()=>{
          if(await confirmAction("只解除本项目对「"+ref(img)+"」的引用和授权。不会删除平台镜像。","解除镜像关联"))
            await change(info,{action:"unlink_image",image:img.id},{message:"已解除项目镜像关联。"});
        },"wb-link"):null);
      list.append(row(group("team-image-name",choose,line),buttons));
    }
    if(!info.images.length)list.append(el("small",info.state==="archived"?"项目已归档，没有关联镜像。":info.platform?"先添加已审核的镜像，再选择分组授权。":"尚未关联受限镜像。平台管理员可以在环境库中分配版本。"));
    return group("wb-stack",toolbar,list);
  }
  async function member(info,peer){
    const guard=panels.guard();
    const state=await request("v1/workflow/"+ctx.uuid(info.id)+"/team/members/"+ctx.uuid(peer.id)+"/images");
    if(!guard())return;
    check(state.space===info.id&&state.member===peer.id&&state.revision===info.revision,"成员或授权刚有变更，请刷新项目。");
    const subjects=new Set(["role:"+peer.role,"user:"+peer.id,...info.groups.filter(g=>g.members.includes(peer.id)).map(g=>"group:"+g.id)]);
    const list=group("wb-stack");
    for(const img of info.images){
      const live=state.items.find(i=>i.id===img.id)?.rights||0;
      const sources=(img.grants||[]).filter(g=>subjects.has(g.subject)&&(!g.expires||g.expires>Date.now())).map(g=>{
        const title=g.subject.startsWith("user:")?"个人例外":g.subject.startsWith("role:")?role(peer.role):info.groups.find(m=>"group:"+m.id===g.subject)?.name;
        return title+" · "+(g.denied?"限制访问":rights(g.allowed))+(g.expires?" · 至 "+date(g.expires):"");
      });
      const note=peer.role==="owner"?"来自项目负责人权限":sources.join("，");
      list.append(row(caption(ref(img),[img.available?rights(live):"已停用",note].filter(Boolean).join("　")),
        peer.role!=="reader"&&peer.role!=="owner"&&img.available&&img.grantable?btn("调整",()=>grant(info,[img],"user:"+peer.id)):null));
    }
    openPanel("镜像权限 · "+peer.label,hint(state.developer?"显示角色、成员组和个人授权合并后的结果。":"账号当前没有开发权限。"),
      info.images.length?list:hint("本项目还未添加镜像。"));
  }
  return {link,section,grant,member};
}
