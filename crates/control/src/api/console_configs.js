// Versioned, reviewable presets and private service references. The launch
// history stores no credentials. A secret is read only by the create form.
import {element,group,field,select,table} from "./ui.js";

const presets="v1/sandbox-presets";
const connections="v1/sandbox-connections";

function overview(ctx,d){
  const summary=group("wb-stack",element("strong",(ctx.environmentNames[d.environment]||d.environment)+(d.desktop?" · 图形桌面":"")),
    element("small",({files:"保留项目",temporary:"临时使用",memory:"休眠"})[d.persistence]+" · "+
      ({offline:"离线",allowlist:"默认白名单",public:"开放公网"})[d.network]));
  if(d.working_directory)summary.append(element("code",d.working_directory));
  const vars=Object.entries({...d.template_variables,...d.variables});
  if(vars.length)summary.append(element("span","继承的普通变量"),element("pre",vars.map(([k,v])=>k+"="+v).join("\n")));
  if(d.startup)summary.append(element("strong","首次启动时将执行"),element("pre",d.startup,"config-preview"));
  if(d.allow_hosts?.length)summary.append(element("small","额外域名 "+d.allow_hosts.join("、")));
  return summary;
}

export async function publishPreset(ctx,r){
  const current=ctx.panels.guard();
  const catalog=await ctx.request(presets);
  if(!current())return;
  const s=r.work.settings;
  const choices=catalog.items.filter(t=>!t.team||catalog.can_publish_team);
  const selected=select("保存为",[["new","新建模板"],...choices.map(t=>[t.id,"更新"+(t.team?"团队":"个人")+"模板 · "+t.name])]);
  const name=field("模板名称",r.name,"text",{maxLength:60});
  const scope=select("谁可以使用",catalog.can_publish_team?[["mine","仅自己"],["team","团队成员"]]:[["mine","仅自己"]]);
  const picked=()=>choices.find(t=>t.id===selected.input.value);
  const info=element("p",null,"inline-note");
  const update=()=>{
    const prev=picked();
    name.label.hidden=scope.label.hidden=!!prev;
    name.input.disabled=scope.input.disabled=!!prev;
    const team=prev?prev.team:scope.input.value==="team";
    info.textContent=(team?"团队可查看下列配置和普通变量，请先核对。":"仅你可查看下列配置。")+"不会包含项目文件、缓存和凭据引用。";
  };
  selected.input.onchange=scope.input.onchange=update;
  update();
  const definition={environment:r.environment,desktop:r.graphical,persistence:r.mode,network:s.network,ttl_seconds:s.ttl_seconds,
    cpu_millis:s.cpu_millis,memory_mib:s.memory_mib,prefer_warm:s.prefer_warm===true,working_directory:s.working_directory,variables:{...s.template_variables,...s.variables},
    labels:s.labels||{},startup:s.startup||"",allow_hosts:r.work.extra_hosts||[]};
  if(s.display)definition.resolution=s.display;
  if(r.mode==="memory"){definition.idle_seconds=s.idle_seconds;definition.retention_seconds=s.retention_seconds}
  else if(r.work.retained_workspace_mib)definition.workspace_mib=r.work.retained_workspace_mib;
  const draft=ctx.key();
  const form=ctx.form([selected,name,scope,info,group("box",overview(ctx,definition))],"保存模板",async()=>{
    const prev=picked();
    const body={name:prev?.name||name.input.value.trim(),expected_version:prev?.version||0,
      team:prev?prev.team:scope.input.value==="team",definition};
    ctx.check(body.name,"请填写模板名称。");
    if(body.team&&!await ctx.confirmAction("团队成员都能查看这些普通变量和启动命令。确认已移除敏感内容？","发布到团队"))return;
    const still=ctx.panels.guard();
    await ctx.operations.run("保存模板",()=>ctx.request(presets+"/"+(prev?.id||draft),{method:"PUT",body}));
    if(still())await ctx.panels.back();
  });
  ctx.openPanel("保存为模板",form);
}

export async function savedTemplates(ctx,catalog){
  const list=await ctx.request(presets);
  if(!list.items.length)return [element("h2","我的模板与团队模板"),group("box empty",list.can_publish?"在沙箱设置中选择「保存为模板」，即可复用环境、资源和普通变量。":"还没有可用的自定义模板。")];
  const use=t=>ctx.launch(t.definition.persistence==="memory"?"desktop":t.definition.persistence==="temporary"?"temporary":"develop",
    {...t.definition,presetName:t.name+" · 第 "+t.version+" 版"});
  const nodes=[];
  const history=async t=>{
    const still=ctx.panels.guard();
    const data=await ctx.request(presets+"/"+ctx.uuid(t.id));
    if(!still())return;
    const history=group("wb-stack");
    for(const v of data.items){
      const open=ctx.button("使用此版本",()=>use(v));
      open.disabled=!catalog.can_create;
      history.append(group("box wb-stack",group("row",element("h3","第 "+v.version+" 版"),open),overview(ctx,v.definition)));
    }
    if(t.team?data.can_publish_team:data.can_publish){
      history.append(ctx.button("删除模板",async()=>{
        if(!await ctx.confirmAction("将删除「"+t.name+"」的全部版本。已创建的沙箱不受影响。","删除模板"))return;
        await ctx.operations.run("删除模板",()=>ctx.request(presets+"/"+ctx.uuid(t.id)+"/"+data.items[0].version,{method:"DELETE"}));
        await ctx.panels.close();await ctx.refresh();
      },"danger"));
    }
    ctx.openPanel("模板版本 · "+t.name,history);
  };
  for(const team of [false,true]){
    const entries=list.items.filter(t=>t.team===team);
    if(!entries.length)continue;
    const section=element("h2",team?"团队模板":"我的模板");
    const grid=group("template-catalog");
    for(const t of entries){
      const open=ctx.button("使用模板",()=>use(t),"primary");
      open.disabled=!catalog.can_create;
      const meta=(ctx.environmentNames[t.definition.environment]||t.definition.environment)+(t.definition.desktop?" · 桌面":"");
      grid.append(group("box wb-template",element("h3",t.name),element("small",meta+" · 第 "+t.version+" 版"),
        group("actions",ctx.button("版本与配置",()=>history(t)),open)));
    }
    const tip=list.can_publish?"在沙箱设置中选择「保存为模板」，即可复用资源、变量和启动命令。":"尚无可用模板。";
    nodes.push(section,entries.length?grid:group("box empty",tip));
  }
  return nodes;
}

function createConnection(ctx,added){
  const title=field("名称","","text",{maxLength:64,placeholder:"例如 订单服务"});
  const host=field("HTTPS 域名","","text",{placeholder:"api.example.com",maxLength:253});
  const path=field("允许的路径前缀","/v1","text",{maxLength:512});
  const methods=select("允许的操作",[["GET HEAD","只读 · GET / HEAD"],["POST","只提交 · POST"],["GET HEAD POST","读取和提交"]]);
  const value=field("Bearer 令牌","","password",{maxLength:4096,autocomplete:"new-password"});
  const hint=element("small","仅向你信任的 HTTPS 服务授权。令牌加密保存，无法再次查看。获得该沙箱执行权限的程序可以在授权范围内访问服务。");
  const form=ctx.form([hint,title,host,path,methods,value],"保存凭据",async()=>{
    const stay=ctx.panels.guard();
    const body={name:title.input.value.trim(),host:host.input.value.trim(),prefix:path.input.value.trim(),
      methods:methods.input.value.split(" "),secret:value.input.value};
    value.input.value="";
    let record;
    try{record=await ctx.request(connections,{method:"POST",body})}
    finally{body.secret=""}
    if(stay()){await ctx.panels.back();await added(record)}
    ctx.notice("凭据已保存。引用后还需要允许对应的域名。");
  });
  ctx.openPanel("添加服务凭据",form);
  ctx.panels.onClose(()=>{value.input.value=""});
}

export async function connectionPage(ctx) {
  const data=await ctx.request(connections);
  const revoke=async r=>{
    if(!await ctx.confirmAction("要撤销「"+r.name+"」吗？所有引用它的沙箱将无法再发起新的授权请求。","撤销凭据"))return;
    await ctx.operations.run("撤销凭据",()=>ctx.request(connections+"/"+ctx.uuid(r.id),{method:"DELETE"}));
    await ctx.refresh();
  };
  return [group("section-title",element("h2","我的服务凭据"),
    data.configured?ctx.button("添加凭据",()=>createConnection(ctx,()=>ctx.refresh()),"primary"):null),
    element("p",data.configured?"只会列出当前身份保存的凭据。沙箱获得专用代理地址，后台仅为允许的 HTTPS 请求附加令牌。":"未配置服务凭据密钥，请检查控制服务的密钥文件。"),
    table(["名称","目标服务","允许的操作","操作"],data.items.map(r=>[r.name,element("code",r.host+r.prefix),r.methods.join(" · "),
      ctx.button("撤销",()=>revoke(r),"danger")]),"尚未添加服务凭据。")];
}

export async function connectionFields(ctx,current={},enabled=true){
  if(!enabled)return {node:null,update(){},value:()=>current};
  const data=await ctx.request(connections);
  const picked=new Map();
  const box=group("wb-stack");
  const hint=element("small","引用后将获得专用代理地址，如 $API_URL/v1/items。凭据仅在请求到达受信任的目标时由后台附加。域名仍需通过联网策略。");
  const add=(r,name)=>{
    const check=field("","","checkbox",{name:r.name,required:false,checked:!!name});
    check.input.setAttribute("aria-label","引用 "+r.name);
    check.label.className="wb-switch";
    check.label.append(group("wb-stack",element("strong",r.name),element("small",r.host+r.prefix+" · "+r.methods.join("、"))));
    const ref=field("代理地址变量名",name||"API_URL","text",{pattern:"[A-Z][A-Z0-9_]*_URL",maxLength:64});
    const update=()=>{ref.label.hidden=ref.input.disabled=!check.input.checked};
    check.input.onchange=update;update();
    box.append(group("wb-fields",check.label,ref.label));
    picked.set(r.id,{check,ref});
  };
  const missing=Object.entries(current).filter(([,id])=>!data.items.some(r=>r.id===id));
  for(const r of data.items)add(r,Object.keys(current).find(k=>current[k]===r.id));
  const node=group("wb-stack",element("strong","凭据引用"),hint,box,
    missing.length?element("p","凭据已撤销，保存时会移除引用 "+missing.map(([k])=>k).join("、"),"error"):null,
    data.configured?group("actions",ctx.button("添加服务凭据",()=>createConnection(ctx,r=>add(r,"API_URL")))):element("small","服务未启用凭据代理。"));
  return {node,update:visible=>{node.hidden=!visible;for(const row of picked.values())row.ref.input.disabled=!visible||!row.check.input.checked},
    value:()=>{
      const value=Object.create(null);
      if(!node.hidden)for(const [id,{check,ref}] of picked){
        if(!check.input.checked)continue;
        const key=ref.input.value.trim();
        ctx.check(!value[key],"凭据引用的变量名不能重复。");
        value[key]=id;
      }
      return value;
    }};
}

export async function networkPage(ctx){
  const {button,request,form,operations,confirmAction,refresh}=ctx;
  const policy=await request("v1/sandbox-network");
  const extra=new Set(policy.added);
  const pending=async(host,add)=>{
    ctx.check(host&&host.length<=253&&host.includes(".")&&!host.includes("/")&&!host.includes("*"),"请填写准确的公网域名。");
    const message=(add?"允许所有使用默认白名单的沙箱访问 ":"从默认白名单移除 ")+host+
      (add?"？请先核对域名和用途。":"？依赖该规则的连接将断开，项目单独授权的例外仍然有效。");
    if(!await confirmAction(message,add?"允许此域名":"移除默认域名"))return;
    const body={expected_revision:policy.revision,add:add?[host]:[],remove:add?[]:[host]};
    const frame=ctx.panels.current();
    await operations.run("更新默认白名单",()=>request("v1/sandbox-network",{method:"PUT",body}));
    if(frame&&ctx.panels.current()===frame)await ctx.panels.close();
    if(location.hash==="#network")await refresh();
  };
  const add=button("添加默认域名",()=>{
    const host=field("公网域名","","text",{maxLength:253,placeholder:"packages.example.com"});
    ctx.openPanel("添加默认域名",form([host,element("small","影响所有选择白名单的现有和新建沙箱。仅为单个项目授权时，请到该沙箱的联网管理。")],
      "核对范围",()=>{
        const name=host.input.value.trim().toLowerCase().replace(/[.]$/,"");
        ctx.check(!policy.domains.includes(name),"该域名已包含在默认白名单中。");
        return pending(name,true);
      }));
  },"primary");
  const top=group("section-title",element("h2","默认白名单 · "+policy.domains.length+" 个域名"),add);
  const intro=element("p","这里的调整对使用白名单的沙箱立即生效，不影响离线和开放公网模式。单个项目的例外请在沙箱内管理。");
  const input=field("查找域名或分类","","search",{required:false,placeholder:"例如 PyPI、GitHub、企业镜像"});
  const category=select("分类",[["all","全部"],["removed","已移除的内置域名"],...Object.keys(policy.groups).map(k=>[k,k])]);
  const rows=group("wb-stack");
  function draw(){
    const q=input.input.value.trim().toLowerCase();
    const selected=category.input.value;
    const items=[];
    for(const [name,domains] of Object.entries({...policy.groups,removed:policy.removed})){
      if(name==="removed"?selected!=="removed":!["all",name].includes(selected))continue;
      for(const domain of domains){
        if(!(name+" "+domain).toLowerCase().includes(q))continue;
        const removed=name==="removed";
        items.push([element("code",domain),removed?"已移除":extra.has(domain)?"自定义":name,
          button(removed?"恢复默认":"移除",()=>pending(domain,removed),removed?"":"danger")]);
      }
    }
    rows.replaceChildren(table(["域名","来源","操作"],items,"没有匹配的域名。"));
  }
  input.input.oninput=category.input.onchange=draw;draw();
  return [top,intro,group("box wb-fields",input.label,category.label),rows];
}
