// Project configuration, file references and live screens deliberately
// have different lifetimes. Only a reviewed version is shared.
import {element as el,group,field,select,table,date,short} from "./ui.js";
import {finder,matchesEnvironment} from "./choices.js";
import {icon} from "./navigation.js";
import {overview,publishPreset} from "./configs.js";

const objectNames={template:"配置模板",report:"测试报告",desktop:"桌面画面"};
const severity={pending:"待审核",rejected:"未通过",published:"已发布"};
const windowsName=v=>v.startsWith("qemu-");
export function teamAssets({ctx,api,btn,load,change,caption,actions,row,hint,head,role},images){
  const {request,uuid,openPanel,panels,login,check,confirmAction,notice,form}=ctx;
  const individual=id=>api.home.spaces.find(s=>s.personal&&s.id===id);
  const spaceInfo=async id=>individual(id)||await load(id);
  function memberList(info){
    return (info.members||[]).filter(m=>m.id!==api.home.actor&&!m.label.startsWith("API ·"));
  }
  async function offer(kind,object,title,version,id=api.space()){
    const guard=panels.guard(),info=await spaceInfo(id);if(!guard())return;
    const noun=objectNames[kind];
    const submit=async who=>{
      const receipt=await change(info,{action:"share",kind,object:uuid(object),recipient:uuid(who),version,hours:Number(hours.input.value)},{quiet:true});
      check(receipt.share&&receipt.kind===kind,"请重新核对共享记录。");
      await panels.close();notice("已共享"+noun+"，对方可在个人空间的「收到的共享」打开。");
    };
    let contacts=memberList(info);
    if(info.personal||info.external_sharing&&info.abilities.share_files){
      const data=await request("v1/workflow/"+uuid(id)+"/share-recipients");
      contacts=data.items;
    }
    if(!guard())return;
    if(!contacts.length){openPanel("共享"+noun,hint("暂无可共享的成员，请先邀请同事加入项目。"));return}
    const target=select("共享给",[["","选择同事"],...contacts.map(m=>[m.id,m.label])]);
    const hours=select("有效期",(kind==="desktop"?[1,2,4,8]:[1,24,168,720]).map(n=>[String(n),n>=24?n/24+" 天":n+" 小时"]));
    hours.input.value=kind==="desktop"?"1":"168";
    const recent=quickRecipients(contacts,target);
    const description={desktop:"仅允许查看本次运行的画面。对方还需有对应的镜像权限，不会获得键鼠、文件和命令权限。共享前请隐藏隐私信息。",
      report:"只共享目标、执行状态和结论摘要，不提供文件、原始日志或控制权。",template:"共享第 "+version+" 版的配置。不会授予基础镜像的使用权。"}[kind];
    openPanel("共享"+noun,form([caption(title,api.title(id)),recent,target,hours,hint(description)],"确认共享",async()=>{
      await submit(target.input.value);remember(target.input.value);
    }));
  }
  const recentKey=()=>"goldenhoop.contacts."+ctx.health.installation_id+"."+api.home.actor;
  function recentIds(){try{const ids=JSON.parse(sessionStorage.getItem(recentKey())||"[]");return Array.isArray(ids)?ids:[]}catch{return []}}
  function remember(id){try{sessionStorage.setItem(recentKey(),JSON.stringify([id,...recentIds().filter(i=>i!==id)].slice(0,8)))}catch{}}
  function quickRecipients(members,select){
    const ids=recentIds();
    const choices=members.slice().sort((a,b)=>(ids.includes(a.id)?ids.indexOf(a.id):100)-(ids.includes(b.id)?ids.indexOf(b.id):100)).slice(0,4);
    const buttons=actions();
    const label=group("wb-stack",hint(ids.some(i=>choices.some(v=>v.id===i))?"最近协作":"快速选择"),buttons);
    const paint=()=>{for(const b of buttons.children)b.setAttribute("aria-pressed",String(b.dataset.member===select.input.value))};
    for(const item of choices){
      const b=btn(item.label,()=>{select.input.value=item.id;select.input.dispatchEvent(new Event("change",{bubbles:true}))},"quick-recipient");
      b.dataset.member=item.id;buttons.append(b);
    }
    select.input.addEventListener("change",paint);paint();return label;
  }
  async function received(item){
    const path="v1/workflow/"+uuid(api.home.personal)+"/received/"+uuid(item.id);
    if(item.kind==="desktop"){
      const screen=el("img");screen.alt="共享桌面画面";screen.className="shared-frame";
      const state=el("small","正在核对共享…");state.setAttribute("role","status");
      openPanel("只读画面 · "+item.title,state,screen);
      const owner=panels.current();
      const live=()=>owner===panels.current()&&!login.aborted;
      let url=null;
      const release=()=>{if(url)URL.revokeObjectURL(url);url=null;screen.removeAttribute("src")};
      const timer=setInterval(()=>{if(!live()){clearInterval(timer);release()}},500);
      const tick=async()=>{
        if(!live())return;
        if(document.hidden){release();setTimeout(tick,2500);return}
        try{
          const response=await request(path,{stream:true,signal:AbortSignal.timeout(15000)});
          const data=await response.blob();
          check(data.type==="image/png"&&data.size>0,"无法确认桌面画面。");
          if(!live())return;
          const previous=url;url=URL.createObjectURL(data);screen.src=url;if(previous)URL.revokeObjectURL(previous);
          state.textContent="只读 · 更新于 "+date(Date.now())+" · "+date(item.expires)+" 到期";
          setTimeout(tick,2500);
        }catch(e){release();if(live()){state.textContent=[401,403,404,409,410].includes(e.status)?"共享已结束、权限已变化或原实例已停止。":"暂时无法读取，将自动重试。";
          if(![401,403,404,409,410].includes(e.status))setTimeout(tick,5000)}}
      };
      await tick();return;
    }
    const guard=panels.guard(),data=await request(path);if(!guard())return;
    if(data.kind==="template"){
      const d=data.definition;openPanel("配置模板 · "+item.title,overview(ctx,d),hint("仅复用配置。系统在启动前重新检查你的镜像及网络权限。"),
        api.home.execute?btn("使用模板",()=>use({...item,name:item.title,definition:d}),"primary"):null);return;
    }
    check(data.kind==="report"&&Array.isArray(data.items),"无效的共享报告。");
    const labels={passed:"通过",failed:"失败",delivered:"已送达",cancelled:"已取消"};
    openPanel("测试报告 · "+item.title,table(["环境","状态","退出码"],data.items.map(s=>[s.name,labels[s.state]||s.state,s.exit_code??"—"])));
  }
  function sharedObjects(items,id){
    return table(["共享对象","成员","到期时间","操作"],items.map(item=>[
      caption(item.title,objectNames[item.kind]+(item.kind==="template"?" · v"+item.version:"")),item.peer||"已停用账号",date(item.expires),
      item.sent?btn("撤销共享",async()=>{
        if(await confirmAction("撤销与 "+item.peer+" 的共享？已另存的副本不受影响。","撤销共享"))
          await change(await spaceInfo(id),{action:"revoke",share:item.id},{message:"已撤销共享。"});
      },"danger"):btn(item.kind==="desktop"?"查看画面":"打开",()=>received(item),"team-share")]));
  }
  function use(t){
    const d=t.definition;
    return ctx.launch(d.persistence==="memory"&&!windowsName(d.environment)?"desktop":d.persistence==="temporary"?"temporary":"develop",
      {...d,presetName:t.name+" · 第 "+t.version+" 版"});
  }
  function pending(info){
    const list=info.templates?.filter(t=>t.state==="pending")||[];
    if(!list.length)return null;
    return group("box wb-stack",head("待审核模板"),...list.map(t=>row(caption(t.name,"第 "+t.version+" 版"),btn("查看配置",()=>details(info,t)))));
  }
  function details(info,t){
    const actionsBar=actions();
    if(info.manage&&t.state==="pending")for(const approve of [true,false])actionsBar.append(btn(approve?"审核发布":"拒绝发布",async()=>{
      if(approve&&!await confirmAction("项目成员将看到该版本的配置和普通变量。确认审核通过？","审核发布"))return;
      await change(info,{action:"review_template",template:t.id,version:t.version,approve},{message:approve?"模板已发布。":"已拒绝发布。"});
    },approve?"primary":""));
    if(info.manage)actionsBar.append(btn("停用模板",async()=>{
      if(await confirmAction("停用该配置的全部版本，已创建的沙箱不会停止。","停用模板"))
        await change(info,{action:"retire_template",template:t.id},{message:"模板已停用。"});
    },"danger"));
    openPanel(t.name+" · 第 "+t.version+" 版",hint(severity[t.state]+" · "+date(t.created)),overview(ctx,t.definition),actionsBar);
  }
  async function createFrom(){
    const guard=panels.guard(),data=await ctx.inventory();if(!guard())return;
    const rows=data.rows.filter(r=>r.work&&!r.member&&!r.unassigned&&!r.job&&!r.brokenDisk&&r.environment&&r.mode!=="machine");
    if(!rows.length){openPanel("新建配置模板",hint("先创建一个可复用的沙箱。独立系统盘请通过保存镜像版本来保留软件。"));return}
    const options=select("从已有沙箱选择",rows.map(r=>[r.id,api.name(r)+" · "+short(r.id)]));
    openPanel("保存配置模板",options.label,btn("下一步",()=>publishPreset(ctx,rows.find(r=>r.id===options.input.value)),"primary"));
  }
  async function environment(catalog,picker,saved){
    const info=api.teamId()?await load():null;
    const content=group("wb-stack team-environments");
    const tools=actions();
    if(api.home.write&&api.home.execute)tools.append(btn("从沙箱保存模板",createFrom,"","plus"));
    if(ctx.admin()&&!info)tools.append(btn("分配镜像到项目",()=>images.link(),"team-share","layers"));
    const query=api.viewState("environment");
    const tabs=[...(info?[["templates","本项目模板"],["images","项目镜像"]]:[]),["base","基础环境"],["personal","个人与全站模板"]];
    if(!tabs.some(([id])=>id===query.tab))query.tab=info?(info.templates.some(t=>t.state==="published")?"templates":"images"):"base";
    const strip=group("filter-strip");
    strip.setAttribute("role","group");strip.setAttribute("aria-label","环境范围");
    const search=finder("搜索配置和镜像","搜索模板、镜像或版本",query.query);
    const results=group("wb-stack");
    const templates=info?.templates||[];
    const filter=new Map();
    for(const [id,label] of tabs){
      const control=btn(label,()=>{query.tab=id;query.query=search.input.value="";paint()},"filter-item");
      strip.append(control);filter.set(id,control);
    }
    function paint(){
      const term=query.query.trim();
      for(const [id,b] of filter)b.setAttribute("aria-pressed",String(!term&&id===query.tab));
      results.replaceChildren();
      if(info&&(query.tab==="templates"||term)){
        const matches=templates.filter(t=>matchesEnvironment(term,t.name,t.definition.environment,t.version));
        const byTemplate=new Map();
        for(const t of matches){
          if(!byTemplate.has(t.id))byTemplate.set(t.id,[]);
          byTemplate.get(t.id).push(t);
        }
        for(const versions of byTemplate.values()){
          const t=versions.find(v=>v.state==="published")||versions[0];
          const live=catalog.environments.find(i=>i.name===t.definition.environment);
          const ops=actions();
          if(t.state==="published"&&info.abilities.share_files&&info.state==="active")ops.append(btn("共享",()=>offer("template",t.id,t.name,t.version,info.id),"team-share","share"));
          ops.append(btn("版本与配置",()=>openPanel(t.name,group("wb-stack",...versions.map(v=>row(caption("第 "+v.version+" 版 · "+severity[v.state],date(v.created)),
            btn("查看配置",()=>details(info,v))))))));
          if(t.state==="published"&&live?.ready&&api.allowed(info.id))ops.append(btn("使用模板",()=>use(t),"terminal-action"));
          if(!live)ops.append(hint("需先取得镜像使用权"));
          results.append(group("box",row(caption(t.name,[live?.title||ctx.environmentNames[t.definition.environment]||t.definition.environment,"第 "+t.version+" 版",severity[t.state]].join(" · ")),ops)));
        }
        if(!matches.length&&!term)results.append(group("box wb-stack",el("h2","还没有项目模板"),hint("从已有沙箱保存配置，或选择基础环境开始。"),
          actions(api.allowed(info.id)?btn("从现有沙箱创建",createFrom,"primary"):null,btn("选择基础环境",()=>filter.get("base").click()))));
      }
      if(info&&(query.tab==="images"||term)){
        const subset=info.images.filter(i=>matchesEnvironment(term,i.title,i.version,i.id));
        if(subset.length||!term)results.append(images.section({...info,images:subset}));
      }
      if(query.tab==="base"||term){
        const input=picker.querySelector(".quick-find input");
        if(input&&input.value!==term){input.value=term;input.dispatchEvent(new Event("input"))}
        if(!term||picker.querySelector(".template-entry"))results.append(picker);
      }
      if(query.tab==="personal"||term){
        const custom=group("saved-template-groups",...(saved||[]));
        for(const tile of custom.querySelectorAll(".wb-template"))tile.hidden=!matchesEnvironment(term,tile.textContent);
        if(!term||custom.querySelector(".wb-template:not([hidden])"))results.append(custom);
      }
      if(!results.children.length)results.append(group("box empty","没有匹配的模板或镜像。"));
    }
    search.input.oninput=()=>{query.query=search.input.value;paint()};
    picker.classList.add("team-base");
    paint();
    content.append(group("section-title",strip,tools),search.label,results);
    return [content];
  }
  async function assign(id,r){
    const guard=panels.guard(),info=await load(id);if(!guard())return;
    const members=info.members.filter(m=>m.role!=="reader"&&(info.roles[m.role]?.process_tests||m.role==="owner"));
    if(!members.length){openPanel("指派测试",hint("请先为项目添加有处理测试权限的成员。"));return}
    const to=select("测试负责人",members.map(m=>[m.id,m.label+" · "+role(m.role)]));
    to.input.value=members.find(m=>m.role==="tester"&&m.id!==r.assignee)?.id||members[0].id;
    openPanel("指派测试 · "+r.name,form([to,hint("同事领取后可提交结论和复测。不会自动获得原桌面的操作权。")],"确认指派",()=>
      change(info,{action:"assign",run:r.id,assignee:to.input.value,expected_revision:r.assignment_revision},{message:"任务已指派给 "+to.input.selectedOptions[0].text+"。"})));
  }
  async function claim(id,r){
    const info=await load(id);
    if(r.awaiting){
      const [plan,catalog]=await Promise.all([api.call(id,"test_results",{run:r.id}),request(api.catalog(id))]);
      check(plan.awaiting&&plan.assignment_revision===r.assignment_revision,"任务状态已变化。请刷新确认。");
      const environments=plan.steps.map(t=>{
        const match=catalog.environments.find(e=>e.name===t.target.environment);
        check(match?.ready,"有目标环境未授权或尚未就绪，请在环境库核对。");
        const mode={offline:"离线",allowlist:"白名单",public:"开放公网"}[t.target.network];
        return (match.title||ctx.environmentNames[match.name]||match.name)+" "+(match.image_version||"")+" · "+mode;
      });
      const outputs=plan.output_paths.map(n=>n==="@screen.png"?"桌面截图":n);
      const files=plan.inputs.map(f=>f.path+" ("+f.version+")").join("、");
      if(!await confirmAction("使用你的权限创建 "+environments.length+" 个环境。"+environments.join("、")+"。输入文件："+(files||"无")+"。将收集到项目："+(outputs.join("、")||"无")+"。","领取并启动"))return;
    }else if(!await confirmAction("领取后可提交测试结论，不会移交同事的运行实例。如需操作，请新建自己的环境。","领取判定任务"))return;
    return change(info,{action:"claim",run:r.id,expected_revision:r.assignment_revision},{message:r.awaiting?"已领取，正在申请环境。":"已领取判定任务。"});
  }
  return {offer,sharedObjects,quickRecipients,remember,environment,createFrom,pending,assign,claim};
}
