// Scope remains explicit on navigation, dialogs and writes. A changing
// session or project is never an implicit destination for an open form.
import {element as el,group,field,select,table,short,bytes,date} from "./ui.js";
import {icon} from "./navigation.js";
import {finder} from "./choices.js";
import {teamAccess} from "./team_access.js";
import {teamAssets} from "./team_assets.js";
const names={maintainer:"维护者",owner:"负责人",editor:"开发组",tester:"测试组",reader:"只读组",platform:"平台查看"};
const role=r=>names[r]||r;
const caption=(title,hint)=>group("wb-title",el("strong",title),el("small",hint));
const actions=(...buttons)=>group("actions",...buttons);
const row=(...parts)=>group("row team-row",...parts);
const hint=label=>el("small",label,"team-help");
const head=(title,...controls)=>group("section-title",el("h2",title),actions(...controls));
const roles=[["reader","只读组 · 查看项目内容"],["editor","开发组 · 构建与提交"],["tester","测试组 · 领取与验证"],["maintainer","维护者 · 管理成员及审核模板"]];
export function teamUI(ctx,api){
  const {request,check,button,form,panels,openPanel,confirmAction,notice,refresh,uuid,login}=ctx;
  const side=document.getElementById("projectNav"),bar=document.getElementById("spaceActions"),tab=document.getElementById("teamNav");
  const ownerLabel=p=>p.owner_label||(p.owner===api.home.actor?"我":p.owner?"账号 "+short(p.owner):"");
  const route=id=>"v1/workflow/"+uuid(id)+"/team";
  const load=(id=api.teamId())=>request(route(id));
  const all=()=>request("v1/workflow/teams");
  const btn=(label,fn,kind="",glyph="")=>{
    const b=button(label,fn,kind);
    if(glyph)b.prepend(icon(glyph));
    return b;
  };
  const newProject=async()=>{const {createProject}=await import("./storage.js");login.throwIfAborted();createProject(ctx,api)};
  async function change(info,change,options={}){
    const {message="已更新",route:page,quiet=false}=options;
    const key=ctx.key(),actor=api.home.actor;
    const result=await request(route(info.id),{method:"POST",key,body:{revision:info.revision,change}});
    login.throwIfAborted();
    check(actor===api.home.actor&&result.space===info.id&&result.revision>info.revision,"未能核对项目变更。请刷新后确认。");
    if(!quiet){
      if(panels.current())await panels.close();
      if(page&&location.hash!=="#"+page)location.hash=page;
      else await refresh();
      notice(message);
    }
    return result;
  }
  ctx.teamCheck=(text,checked=false)=>{
    const input=el("input");input.type="checkbox";input.checked=checked;
    const label=el("label",null,"flow-check");label.append(input,el("span",text));return {label,input};
  };
  const kit={ctx,api,btn,load,change,role,caption,actions,row,hint,head,route,all,ownerLabel};
  const images=teamAccess(kit),assets=teamAssets(kit,images);
  let signature="";
  const linkTo=(page,id,object)=>location.origin+location.pathname+"#"+page+"/"+uuid(id)+(object?"/"+uuid(object):"");
  const pref=()=>"goldenhoop.projects."+ctx.health.installation_id+"."+api.home.actor;
  function order(){
    try{
      const v=JSON.parse(localStorage.getItem(pref())||"{}");
      if(Array.isArray(v.stars)&&Array.isArray(v.recent))return v;
    }catch{}
    return {stars:[],recent:[]};
  }
  function remember(o){try{localStorage.setItem(pref(),JSON.stringify(o))}catch{}}
  function star(id){
    const o=order(),on=o.stars.includes(id);
    if(on)o.stars=o.stars.filter(k=>k!==id);else o.stars.unshift(id);
    remember(o);signature="";return refresh();
  }
  const eligible=()=>api.home.write&&!api.home.bound;
  function navigation(page){
    side.hidden=tab.hidden=false;
    const areas=api.home.spaces,teamId=api.teamId();
    const current=areas.find(s=>s.id===teamId);
    const operational=["team-home","sandboxes","templates","team","files","jobs","test-runs","archives","snapshots"].includes(page);
    const allMode=!api.filtered&&["sandboxes","archives","snapshots"].includes(page);
    const settingsOrder=order();
    if(teamId&&settingsOrder.recent[0]!==teamId){
      settingsOrder.recent=[teamId,...settingsOrder.recent.filter(k=>k!==teamId)].slice(0,12);
      remember(settingsOrder);
    }
    const key=JSON.stringify([api.selected,areas,page,eligible(),allMode,settingsOrder]);
    bar.hidden=!operational;
    if(signature===key)return;
    signature=key;
    side.replaceChildren();bar.replaceChildren();
    const link=(id,title,graphic)=>{
      const next=id!==api.home.personal&&(!current||page==="team-home")?"team-home":id===api.home.personal&&page==="team-home"?"sandboxes":null;
      const b=btn(title,()=>api.switchSpace(id,next),"project-item",graphic);
      b.title=title;
      if(id===api.selected||(!api.selected&&!allMode&&id===api.home.personal))b.setAttribute("aria-current","true");
      return b;
    };
    const top=group("space-switch",link(api.home.personal,"个人空间","folder"));
    if(ctx.admin()||areas.length>1)top.append(btn("全部沙箱",()=>api.switchSpace("","sandboxes"),"project-all","box"));
    if(allMode)top.lastElementChild.setAttribute("aria-current","true");
    const label=group("project-caption",el("span",ctx.admin()?"全部团队项目":"团队项目"),eligible()?btn("新建项目",newProject,"new-space","plus"):null);
    const list=group("space-list");
    const rank=new Map([...new Set([...settingsOrder.stars,...settingsOrder.recent])].map((v,i)=>[v,i]));
    const entries=areas.filter(s=>!s.personal).sort((a,b)=>(rank.get(a.id)??Infinity)-(rank.get(b.id)??Infinity));
    if(entries.length>6||ctx.admin()&&entries.length>1){
      const search=finder("查找团队项目",ctx.admin()?"项目或负责人":"搜索项目");
      search.input.oninput=()=>{for(const b of list.children)b.hidden=!b.textContent.toLowerCase().includes(search.input.value.trim().toLowerCase())};
      side.append(top,label,search.label);
    }else side.append(top,label);
    for(const s of entries){
      const title=s.name+(s.lifecycle==="archived"?" · 归档":"");
      const b=link(s.id,title,settingsOrder.stars.includes(s.id)?"star":"layers");
      if(ctx.admin()&&ownerLabel(s)){
        const owner=ownerLabel(s);
        const lines=group("project-label",el("span",title),el("small",owner));
        b.lastChild.replaceWith(lines);
        b.setAttribute("aria-label",title);b.setAttribute("aria-description","负责人 · "+owner);
        b.title=title+" · "+owner;
      }
      list.append(b);
    }
    const homeLink=document.getElementById("teamHome");
    homeLink.hidden=!current;
    if(current)homeLink.href="#team-home/"+current.id;
    if(!entries.length)list.append(el("small","暂无团队项目"));
    side.append(list);
    if(!operational)return;
    const tools=actions();
    const title=allMode?"全部沙箱":current?.name||"个人空间";
    const marker=el("span",current?role(current.team_role||current.role)+(current.lifecycle==="archived"?" · 已归档":""):allMode?"跨项目查看":"仅自己","space-role");
    const choose=btn(title,()=>pick(),"current-space",current?"layers":"folder");
    choose.setAttribute("aria-label","切换空间 · "+title);
    if(current){
      if(eligible()&&["owner","maintainer"].includes(current.team_role)&&current.lifecycle==="active")
        tools.append(btn("邀请成员",()=>invite(current.id),"team-share","people"));
      if(api.inspecting){
        if(current.lifecycle==="active"&&!["templates","team"].includes(page))tools.append(btn("分配镜像",()=>images.link(current.id),"team-share","layers"));
        if(page!=="team-home")tools.append(btn("项目概览",()=>api.switchSpace(current.id,"team-home"),"","home"));
      }else tools.append(btn("项目设置",()=>settings(current.id),"","settings"));
    }
    tools.append(btn("全部项目",()=>pick(),"wb-link"));
    bar.append(group("space-indicator",choose,marker),tools);
  }
  login.addEventListener("abort",()=>{signature="";side.replaceChildren();bar.replaceChildren();document.getElementById("teamHome").hidden=side.hidden=bar.hidden=tab.hidden=true},{once:true});

  async function pick(){
    const guard=panels.guard(),index=await all();if(!guard())return;
    const items=group("wb-stack team-switcher");
    const search=finder("搜索全部项目",index.platform?"项目名称或负责人":"搜索项目名称");
    items.append(row(caption("个人空间","个人沙箱和收到的共享"),btn("进入个人空间",()=>api.switchSpace(api.home.personal))));
    for(const p of index.items.filter(v=>v.state!=="trashed")){
      const identity=index.platform&&ownerLabel(p)?(p.role==="owner"?"我负责":"负责人 "+ownerLabel(p)):"";
      const description=[identity,identity&&p.role==="owner"?"":role(p.role),p.state==="archived"?"已归档":""].filter(Boolean).join(" · ");
      items.append(row(caption(p.name,description),
        actions(btn("打开项目",()=>api.switchSpace(p.id,"team-home"),"team-share"),
          p.role!=="platform"?btn("项目设置",()=>settings(p.id)):null,
          index.platform&&p.state==="active"?btn("分配镜像",()=>images.link(p.id),"","layers"):null)));
    }
    search.input.oninput=()=>{for(const item of items.children)item.hidden=!item.textContent.toLowerCase().includes(search.input.value.trim().toLowerCase())};
    openPanel("全部项目",actions(eligible()?btn("新建项目",newProject,"primary","plus"):null,
      btn("回收站",()=>trash(index)),ctx.admin()?btn("保留期限",()=>days(index)):null),index.platform||index.items.length>5?search.label:null,items);
  }
  async function days(index){
    const first=index.items.find(p=>p.state==="active");
    check(first,"请先选择一个可管理的团队项目。");
    const info=await load(first.id);
    const input=field("回收站保留天数",String(index.days),"number",{min:1,max:3650});
    openPanel("全站项目保留期限",form([input,hint("缩短保留期会提前清理已到期项目。")],"保存期限",async()=>{
      if(input.input.valueAsNumber<index.days&&!await confirmAction("已进入回收站的项目也将按新期限清理。","缩短保留期限"))return;
      await change(info,{action:"retention",days:input.input.valueAsNumber},{message:"已更新回收站保留期限。"});
    }));
  }
  function trash(index){
    const rows=index.items.filter(p=>p.state==="trashed").map(p=>[index.platform?caption(p.name,"负责人 "+ownerLabel(p)):p.name,date(p.removed_at),date(p.removed_at+index.days*86400000),
      p.role!=="owner"?hint("由负责人恢复"):btn("恢复项目",async()=>{
        if(await confirmAction("恢复「"+p.name+"」及保留的数据。需要重新邀请成员并检查访问权限，旧授权和流水线密钥不会恢复。","恢复项目"))
          await change(p,{action:"restore"},{message:"已恢复 "+p.name+"，请核对成员和授权。"});
      })]);
    openPanel("项目回收站",hint((index.platform?"显示全站回收站，只有项目负责人可以恢复。":"仅列出你负责的项目。")+"保留 "+index.days+" 天，到期后后台清理独占数据。"),
      table(["项目","移入时间","保留至","操作"],rows,"没有待恢复的项目。"));
  }
  async function review(info,action){
    const guard=panels.guard(),u=await request(route(info.id)+"/impact");if(!guard())return;
    const archive=action==="archive",verb=archive?"归档项目":"删除项目";
    const counts=group("team-counts",...[[u.files,"文件版本"],[u.templates,"模板"],[u.images,"镜像引用"],[u.members,"协作成员"],[u.runs,"测试记录"],[u.shares,"共享授权"],[u.integrations,"流水线"],[u.links,"关联沙箱"]].map(([n,title])=>caption(n+"",title)));
    const desc=el("p",archive?"归档后项目只读，暂停自动触发并收回外发授权。":"项目将在回收站保留 "+u.days+" 天，成员和授权将被移除。恢复项目不会自动恢复旧权限。","inline-note");
    const keep=hint("基础镜像、个人沙箱、个人盘和已另存的副本不受影响。已占用空间会在保留期后逐步释放。");
    const blockers=group("wb-stack");
    if(u.blocked){
      blockers.append(el("strong","先处理下列资源，再"+verb,"error"));
      if(u.active)blockers.append(row(el("span","仍有 "+u.active+" 个运行实例"),btn("查看沙箱",()=>api.switchSpace(info.id,"sandboxes"))));
      if(u.jobs)blockers.append(row(el("span",u.jobs+" 项测试未完成"),btn("查看任务",()=>api.switchSpace(info.id,api.route()))));
      if(u.uploads)blockers.append(el("span",u.uploads+" 个未完成的上传，请继续上传或等待暂存过期。"));
      for(const r of u.workspaces)blockers.append(row(caption(r.name,r.active?"使用中":r.machine?"保留的工作盘":r.project_mib?"独立项目盘":"已停止"),
        !r.mine?hint("请联系使用人处理"):r.active?btn("查看沙箱",()=>api.switchSpace(info.id,"sandboxes")):
        btn("移回个人空间",async()=>{
          if(await confirmAction("需要拥有个人镜像权限。移回后保留当前磁盘，解除项目文件关联。","移回个人空间"))
            await change(info,{action:"detach",workspace:r.id},{message:"已移回个人空间。请重新核对删除清单。"});
        })));
      blockers.append(btn("重新检查",async()=>{await panels.back();await review(await load(info.id),action)}));
    }else{
      blockers.append(actions(btn("取消",()=>panels.back()),btn(archive?"确认归档":"移入回收站",async()=>{
        const receipt=await change(info,{action,impact:u.impact},{quiet:true});
        check(receipt.state===(archive?"archived":"trashed"),"项目状态尚未确认。");
        await api.switchSpace(api.home.personal,"files");
        notice(info.name+(archive?" 已归档，可从全部项目中恢复。":" 已移入回收站，可在全部项目中恢复。"));
      },archive?"primary":"danger")));
    }
    openPanel(verb+" · "+info.name,desc,counts,keep,blockers);
  }
  async function settings(id){
    const guard=panels.guard(),info=await load(id);if(!guard())return;
    const controls=group("wb-stack");
    controls.append(actions(btn(order().stars.includes(id)?"取消星标":"设为星标",()=>star(id)),ctx.copyButton("复制项目链接",linkTo("team-home",id))));
    if(info.state==="archived"&&info.role==="owner")controls.append(btn("恢复使用",()=>change(info,{action:"restore"},{message:"项目已恢复使用。"}),"primary"));
    if(info.manage){
      const name=field("项目名称",info.name,"text",{maxLength:96});
      controls.append(form([name],"重命名",()=>change(info,{action:"rename",name:name.input.value.trim()},{message:"已修改项目名称。"})));
      controls.append(row(caption("成员与权限","角色、镜像和团队协作权限"),btn("管理权限",()=>api.switchSpace(id,"team"))));
    }
    if(info.role==="owner"){
      if(info.state==="active"){
        const runs=field("同时运行上限",info.run_quota??"","number",{min:0,required:false,placeholder:"按全站策略和实时余量"});
        const external=ctx.teamCheck("允许将文件、报告与模板共享给项目外账号",info.external_sharing);
        controls.append(form([runs,hint("留空使用动态上限，0 暂停新建运行实例。"),external.label],"保存策略",()=>change(info,
          {action:"update_policy",run_quota:runs.input.value?runs.input.valueAsNumber:null,external_sharing:external.input.checked},{message:"已更新项目策略。"})));
        const next=info.members.filter(m=>!["owner","reader"].includes(m.role)&&!m.label.startsWith("API ·"));
        if(next.length)controls.append(btn("移交负责人",()=>{
          const who=select("新负责人",next.map(m=>[m.id,m.label]));
          openPanel("移交项目 · "+info.name,form([who,hint("新负责人可管理此项目获准使用的镜像。你将保留维护者身份。流水线授权将被收回。")],"确认移交",async()=>{
            if(await confirmAction("将项目移交给 "+who.input.selectedOptions[0].text+"？","移交负责人"))
              await change(info,{action:"transfer",member:who.input.value},{message:"已移交项目。"});
          }));
        }));
        controls.append(row(caption("归档","保留内容，暂停写入和自动触发。"),btn("归档项目",()=>review(info,"archive"))));
      }
      controls.append(row(caption("删除项目","先检查关联资源和影响范围。"),btn("删除项目",()=>review(info,"trash"),"danger")));
    }else if(info.role!=="platform")controls.append(btn("退出项目",async()=>{
      if(!await confirmAction("退出「"+info.name+"」后，成员权限和项目共享将被收回。","退出项目"))return;
      await change(info,{action:"leave"},{quiet:true});await api.switchSpace(api.home.personal,"files");notice("已退出项目。");
    },"danger"));
    openPanel("项目设置 · "+info.name,controls);
  }
  async function invite(id,prior=null){
    const guard=panels.guard(),[info,list]=await Promise.all([load(id),request(route(id)+"/directory")]);
    if(!guard())return;
    const options=list.items.filter(p=>prior?p.id===prior.id:!info.members.some(m=>m.id===p.id)).sort((a,b)=>a.label.localeCompare(b.label));
    const member=select("成员",[["","选择已激活的账号"],...options.map(p=>[p.id,p.label])]);
    const search=finder("查找账号","按邮箱筛选");search.label.hidden=options.length<6;
    const permissions=select("分组角色",roles.filter(([v])=>v!=="maintainer"||info.role==="owner"));
    const preview=el("p","","inline-note");preview.setAttribute("role","status");
    function show(){
      const who=options.find(u=>u.id===member.input.value);
      for(const o of permissions.input.options)o.disabled=o.value!=="reader"&&!who?.developer;
      if(permissions.input.selectedOptions[0]?.disabled)permissions.input.value="reader";
      const key="role:"+permissions.input.value;
      const grants=info.images.filter(i=>i.available).map(i=>[i,i.grants?.find(g=>g.subject===key&&(!g.expires||g.expires>Date.now()))]).filter(([,g])=>g?.allowed&1);
      preview.textContent=who&&!who.developer?"该账号全站只读，只能加入只读组。":grants.length?"加入后可用 "+grants.map(([i,g])=>i.title+(g.allowed&2?"（含快照）":"")).join("、"):"该角色未获镜像使用权。";
    }
    if(prior){member.input.value=prior.id;member.input.disabled=true;permissions.input.value=prior.role}
    member.input.onchange=permissions.input.onchange=show;show();
    search.input.oninput=()=>{for(const o of member.input.options)o.hidden=!!o.value&&!o.text.toLowerCase().includes(search.input.value.trim().toLowerCase());if(member.input.selectedOptions[0]?.hidden)member.input.value="";show()};
    const ops=prior?btn("移除成员",async()=>{
      if(await confirmAction("移除 "+prior.label+" 的项目权限和共享访问？","移除成员"))
        await change(info,{action:"member",member:prior.id,role:null},{message:"已移除成员。"});
    },"danger"):null;
    openPanel((prior?"调整成员":"邀请成员")+" · "+info.name,options.length?form([search.label,member,permissions,preview],prior?"保存角色":"确认邀请",
      ()=>change(info,{action:"member",member:uuid(member.input.value),role:permissions.input.value},{message:prior?"角色已更新。":"成员已加入项目。"})):hint("没有其他可邀请的激活账号。"),ops);
  }
  function editGroup(info,old){
    const label=field("组名",old?.name||"","text",{maxLength:96});
    const people=info.members.filter(m=>!["owner","reader"].includes(m.role)).map(m=>[m,ctx.teamCheck(m.label,!!old?.members.includes(m.id))]);
    const list=group("flow-items",...people.map(([,c])=>c.label));
    openPanel(old?"编辑成员组":"新建成员组",form([label,people.length?list:hint("先邀请开发或测试成员，之后可加入此组。")],"保存成员组",
      ()=>change(info,{action:"group",group:old?.id||null,label:label.input.value.trim(),members:people.filter(([,c])=>c.input.checked).map(([m])=>m.id)},{message:"已保存成员组。"})),
      old?btn("删除成员组",async()=>{if(await confirmAction("组内成员仍在项目中，来自这个组的权限将收回。","删除成员组"))await change(info,{action:"remove_group",group:old.id},{message:"已删除成员组。"})},"danger"):null);
  }
  function policies(info){
    const labels={share_files:"共享制品",publish_templates:"发布模板",process_tests:"处理测试"};
    return info.role==="owner"&&info.manage?group("wb-stack",head("团队协作权限"),...roles.filter(([k])=>k!=="reader").map(([k])=>{
      const flags=Object.entries(labels).map(([id,text])=>[id,ctx.teamCheck(text,!!info.roles[k][id])]);
      const controls=el("fieldset",null,"role-row");controls.append(el("legend",role(k)),...flags.map(([,c])=>c.label),btn("保存"+role(k),()=>
        change(info,{action:"role_policy",role:k,rights:Object.fromEntries(flags.map(([id,c])=>[id,c.input.checked]))},{message:"已更新"+role(k)+"权限。"})));
      return controls;
    })):null;
  }
  async function inspect(section){
    const project=api.project;
    const info=await load(project.id);
    check(info.role==="platform"&&info.platform&&info.id===project.id,"项目权限有变化，请刷新后重试。");
    const usage=info.usage,go=page=>api.switchSpace(info.id,page);
    const intro=group("wb-title",el("strong","负责人 · "+ownerLabel(project)),
      hint("你正在以超级管理员身份查看项目。读取文件、启动环境和处理任务需要项目成员权限。"));
    if(section==="templates")return [intro,images.section(info)];
    const heading={"team-home":"项目概览",jobs:"任务概览","test-runs":"任务概览",files:"存储概览",snapshots:"存储概览",archives:"存储概览"}[section];
    const stats=group("team-counts admin-totals",
      ...[[info.members.length,"成员"],[info.images.length,"项目镜像"],[usage.templates,"已发布模板"],[usage.active,"在用实例"],[usage.runs,"测试任务"],[usage.files,"文件版本"]]
        .map(([count,label])=>caption(String(count),label)));
    const links=actions(btn("查看成员与权限",()=>go("team"),"terminal-action","people"),
      btn("项目镜像",()=>go("templates"),"","layers"),btn("查看沙箱",()=>go("sandboxes"),"","box"));
    const state=info.state==="archived"?"已归档":"使用中";
    const infoLine=hint(state+" · 文件总大小 "+(usage.bytes<1024?usage.bytes+" B":usage.bytes<1048576?(usage.bytes/1024).toFixed(1)+" KiB":bytes(usage.bytes))+
        (info.run_quota==null?" · 按可用资源分配":" · 同时运行上限 "+info.run_quota));
    return [group("box wb-stack team-inspect",head(heading,ctx.copyButton("复制项目链接",linkTo("team-home",info.id))),
      intro,stats,infoLine,links)];
  }
  async function overview(){
    const id=api.teamId();
    const [info,d]=await Promise.all([load(id),api.list(id)]);
    const can=api.allowed(id)&&api.home.execute;
    const todo=d.runs.filter(r=>!r.terminal&&((r.assignee===api.home.actor&&(!r.accepted||r.counts.manual||r.counts.held))||(r.mine&&!r.assignee&&(r.counts.manual||r.counts.held))));
    const builds=d.items.filter(f=>f.kind==="build").sort((a,b)=>Number(b.created_at)-Number(a.created_at));
    const active=(info.usage?.workspaces||[]).filter(w=>w.active&&w.mine);
    const write=api.allowed(id),go=page=>api.switchSpace(id,page);
    const header=group("box wb-stack team-home",head("项目工作台",ctx.copyButton("复制项目链接",linkTo("team-home",id))),
      row(caption(info.members.length+" 名成员 · "+info.images.filter(i=>i.available&&(i.rights&1)).length+" 个可用项目镜像",
          (info.usage?.active||0)+" 个实例运行中"+(info.run_quota==null?"":" / 上限 "+info.run_quota)+" · 已存 "+bytes(info.usage?.bytes||0)),
        actions(btn(can?"从模板启动":"查看环境",()=>go("templates"),can?"primary":""),btn(write?"上传构建":"查看文件",()=>go("files")),can?btn("提交测试",()=>api.choose(id,[],true),"team-share"):null)));
    const tasks=group("box wb-stack",head("我的待办 · "+todo.length,btn("全部任务",()=>go(api.route()),"wb-link")));
    for(const r of todo.slice(0,5))tasks.append(row(caption(r.name,r.accepted||!r.assignee?"等待测试结论":"等待我领取"),
      actions(btn("查看任务",()=>{location.hash=api.route()+"/"+id+"/"+r.id}),can&&r.assignee&&!r.accepted?btn("领取",()=>assets.claim(id,r),"team-share"):null)));
    if(!todo.length)tasks.append(hint("暂无待办。分配给你的测试会出现在这里。"));
    const env=group("box wb-stack",head("我正在使用的环境",btn("全部沙箱",()=>go("sandboxes"),"wb-link")));
    for(const w of active.slice(0,5))env.append(row(caption(w.name,ctx.environmentNames[w.environment]||"项目沙箱"),btn("打开",()=>ctx.go(w.id))));
    if(!active.length)env.append(hint("暂无运行中的项目环境。"));
    const artifacts=group("box wb-stack",head("最近构建",btn("文件与制品",()=>go("files"),"wb-link")));
    for(const f of builds.slice(0,5))artifacts.append(row(caption(f.path,f.version+" · "+date(f.created_at)),
      actions(btn("查看版本",()=>{location.hash="files/"+id+"/"+f.id}),can?btn("提交测试",()=>api.choose(id,[f],true),"team-share"):null)));
    if(!builds.length)artifacts.append(hint("将沙箱输出或已上传的文件发布为构建版本后，即可交给同事测试。"));
    const grid=group("project-dashboard",tasks,env);
    grid.dataset.pending=String(todo.length>0||active.length>0);
    return [header,grid,artifacts];
  }
  async function page(){
    if(!api.teamId())return [row(caption("团队项目","选择项目后可管理镜像、模板和协作权限。"),actions(btn("全部项目",pick),eligible()?btn("新建项目",newProject,"primary","plus"):null)),
      ...api.home.spaces.filter(s=>!s.personal).map(s=>group("box",row(caption(s.name,role(s.team_role)),actions(btn("成员与权限",()=>api.switchSpace(s.id,"team")),s.team_role==="platform"?btn("项目概览",()=>api.switchSpace(s.id,"team-home")):btn("项目设置",()=>settings(s.id))))))];
    const info=await load();
    const members=table(["成员","角色","分组","操作"],info.members.map(m=>[m.label,role(m.role),info.groups.filter(g=>g.members.includes(m.id)).map(g=>g.name).join("、")||"—",
      actions(info.state==="active"&&(info.manage||info.platform||m.id===api.home.actor)&&info.images.length?btn("查看权限",()=>images.member(info,m),"team-share"):null,
        info.manage&&m.role!=="owner"&&m.id!==api.home.actor&&(info.role==="owner"||m.role!=="maintainer")?btn("调整成员",()=>invite(info.id,m)):null)]));
    const list=group("wb-stack team-members",head("项目成员",info.manage?btn("新建成员组",()=>editGroup(info)):null),members);
    for(const g of info.groups)list.append(row(caption(g.name,g.members.length+" 名成员"),info.manage?btn("编辑成员组",()=>editGroup(info,g)):null));
    const requests=info.requests?.filter(r=>r.phase==="pending")||[];
    const approvals=requests.length?group("box wb-stack",head("访问申请"),...requests.map(r=>row(
      caption((info.members.find(m=>m.id===r.actor)?.label||short(r.actor))+" · "+({share:"共享文件",use:"使用镜像",snapshot:"镜像快照"})[r.purpose],info.images.find(i=>i.id===r.object)?.title||short(r.object)),
      info.manage&&r.actor!==api.home.actor&&(r.purpose==="share"||info.images.some(i=>i.id===r.object&&(i.grantable&(r.purpose==="snapshot"?2:1))))?actions(...[true,false].map(ok=>btn(ok?"批准":"拒绝",()=>change(info,
        {action:"resolve_request",request:r.id,approve:ok},{message:ok?"已批准":"已拒绝"}),ok?"team-share":""))):hint("待审核")))):null;
    return [list,approvals,images.section(info),policies(info),assets.pending(info)].filter(Boolean);
  }
  return {navigation,page,overview,inspect,settings,invite,load,change,pick,role,images,linkTo,...assets};
}
