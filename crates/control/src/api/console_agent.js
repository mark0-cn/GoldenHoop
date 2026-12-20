// Connection instructions are derived from the current origin. Never copy bearer tokens.
import {date,element,field,group,select,short} from "./ui.js";
import {checkAdvice,periodChoice} from "./skill.js";
import {tabControl} from "./navigation.js";

const channels=[["skill","Skill"],["codex","Codex"],["claude","Claude Code"],["mcp","MCP"],["python","Python"],["rust","Rust"],["ts","TypeScript"],["cli","CLI"]];
export function agentConnect(ctx,record){
  const {button,copyButton,openPanel,root,access}=ctx;
  const sid=record?.box?.id;
  const wid=record?.binding?.id;
  const skill=new URL("skills/goldenhoop/SKILL.md",new URL(".",location.href)).href;
  const prompt="请帮我安装并启用 GoldenHoop Skill（"+skill+"）。从清单验证完整技能包，使用已单独配置的凭据连接 "+root.href+"。"+
    (wid?"固定 ID 为 "+wid+"。核对固定 ID 和运行实例的绑定。无法核实时停止，不能猜测绑定关系。":"")+
    (sid?"本次运行实例 ID 为 "+sid+"。只操作此实例。":"")+
    "优先使用官方 MCP 或 CLI。不要从聊天记录查找密钥。先做只读自检。所有项目编辑、装包、编译和测试都在远端执行。连接失败时停止并说明。未经确认不改变联网范围、不发布内容。"+
    (record?.binding?.persistence==="files"?"有权限时保存项目版本，权限不足时告诉我如何保存。":"")+"最后报告修改的文件和测试结果。"+checkAdvice();
  const args=["--endpoint",root.href,"mcp"];
  if(sid)args.push("--sandbox",sid);
  else if(wid&&record.mode==="files")args.push("--workspace",wid);
  const cfg=JSON.stringify({mcpServers:{goldenhoop:{command:"goldenhoop",args}}},null,2);
  const cfgToml='[mcp_servers.goldenhoop]\ncommand = "goldenhoop"\nargs = '+JSON.stringify(args)+'\nenv_vars = ["GOLDENHOOP_API_TOKEN"]';
  const target=wid||sid;
  const python="from goldenhoop import Client\n\nwith Client.from_env() as client:\n    print(client."+
    (sid?'sandbox("'+sid+'")':wid?'sandbox_binding("'+wid+'")':'profiles()')+")";
  const rust=target?(sid?'let sandbox = client.sandbox("'+sid+'".parse()?).await?;':'let binding = client.sandbox_binding("'+wid+'".parse()?).await?;'):"let profiles = client.profiles().await?;";
  const ts=target?(sid?'const instance = await client.sandbox("'+sid+'");':'const instance = await client.sandboxBinding("'+wid+'");'):"const profiles = await client.profiles();";
  const cli="goldenhoop --endpoint "+root.href+" "+(sid?"get "+sid:wid?"sandbox binding "+wid:"profiles");
  const variants={skill:[prompt,"复制提示词"],codex:[cfgToml,"复制 Codex 配置"],claude:[cfg,"复制 Claude Code 配置"],mcp:[cfg,"复制 MCP 配置"],
    python:[python,"复制 Python 示例"],rust:[rust,"复制 Rust 示例"],ts:[ts,"复制 TypeScript 示例"],cli:[cli,"复制命令"]};
  const anchor=group("wb-stack");
  const controls=tabControl("连接方式",channels,id=>{
    for(const panel of anchor.children)panel.hidden=panel.dataset.method!==id;
  });
  for(const [id] of channels){
    const [value,label]=variants[id];
    const wait=record&&!sid&&record.mode!=="files"&&["codex","claude","mcp"].includes(id);
    const pane=wait?group("wb-stack",element("p","请先启动或唤醒沙箱，再复制仅限本次运行的连接配置。")):
      group("wb-stack",element("pre",value),group("actions",copyButton(label,value)));
    pane.dataset.method=id;pane.hidden=id!=="skill";controls.bind(id,pane);anchor.append(pane);
  }
  const identity=record?group("wb-stack",element("strong",record.name+" · "+short(record.id)),group("actions",
    wid?copyButton("复制固定 ID",wid):null,sid?copyButton("复制运行 ID",sid):null)):element("strong",root.host);
  const keyHint=element("small","请在客户端私密设置中提供 GOLDENHOOP_API_TOKEN。复制的提示词和配置不会包含密钥。"+
    (sid?"绑定当前运行实例后，实例更换时需重新连接。":""));
  const managed=ctx.health?.agent_pairing===1&&access?.administrator&&wid;
  if(managed&&["running","stopped","hibernated"].includes(record.state)){
    const advanced=element("details","","agent-advanced");
    advanced.append(element("summary","手动接入已有客户端或 SDK"),controls.tabs,anchor,keyHint);
    return group("wb-stack",identity,invite(ctx,record),advanced);
  }
  const grant=access?.administrator&&sid?
    button("签发仅限本实例的密钥",()=>ctx.center().share(record.box,record.network)):null;
  return group("wb-stack",identity,controls.tabs,anchor,keyHint,grant?group("actions",grant):null);
}

const roles={viewer:"查看者",developer:"开发者",maintainer:"维护者"};
const pairPath="v1/agent-grants";
const day=86400000;
function toggle(label,checked=false){
  const input=element("input");input.type="checkbox";input.checked=checked;
  const box=element("label","","pair-flag");box.append(input,element("span",label));
  return {input,box};
}
const clientType=()=>select("Agent 客户端",[["codex","Codex"],["claude-code","Claude Code"]]);
const deviceType=()=>{
  const os=select("本机系统",[["windows-x86_64","Windows x64"],["linux-x86_64","Linux x64"]]);
  if(/Linux/i.test(navigator.platform))os.input.value="linux-x86_64";
  return os;
};
async function distributions(ctx){
  try{
    const response=await fetch(new URL("console/clients/manifest.json",ctx.root),{cache:"no-store",credentials:"omit",redirect:"error",signal:AbortSignal.timeout(6000)});
    return response.ok?await response.json():{};
  }catch{return {}}
}
function cliSetup(ctx,grant,os,client,assets,hours){
  const root=ctx.root.href;
  if(!["windows-x86_64","linux-x86_64"].includes(os)||!["codex","claude-code"].includes(client)||
    !/^https?:\/\/[A-Za-z0-9.:/_\-[\]]+\/$/.test(root))throw new Error("请用控制台的受信任地址接入。");
  const asset=assets[os];
  const sha=asset?.sha256;
  const pair=grant?" --pair "+ctx.uuid(grant.key_id)+" --project "+ctx.uuid(grant.logical_id)+" --profile agent-"+short(grant.agent_id)+" --no-wait":"";
  const args=" --endpoint '"+root+"' agent setup --client "+client+" --interval-hours "+Number(hours)+pair;
  if(!/^[0-9a-f]{64}$/.test(sha||"")){
    return {command:"goldenhoop"+args,ready:false};
  }
  const link=new URL("console/clients/"+os,ctx.root).href;
  if(os==="windows-x86_64"){
    return {ready:true,command:"$ErrorActionPreference = 'Stop'\n"+
      "$exe = Join-Path ([IO.Path]::GetTempPath()) ('goldenhoop-' + [guid]::NewGuid() + '.exe')\n"+
      "try {\n  Invoke-WebRequest -UseBasicParsing -MaximumRedirection 0 -Uri '"+link+"' -OutFile $exe\n"+
      "  if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne '"+sha+"') { throw 'SHA-256 mismatch' }\n"+
      "  & $exe"+args+"\n  if ($LASTEXITCODE) { throw 'Setup failed' }\n"+
      "} finally { if (Test-Path -LiteralPath $exe) { Remove-Item -LiteralPath $exe -Force } }"};
  }
  return {ready:true,command:"(\n  set -eu\n  file=$(mktemp)\n  trap 'rm -f -- \"$file\"' EXIT\n"+
    "  curl --fail --silent --show-error --proto '=https' '"+link+"' -o \"$file\"\n"+
    "  printf '%s  %s\\n' '"+sha+"' \"$file\" | sha256sum -c -\n"+
    "  chmod 700 \"$file\"\n  \"$file\""+args+"\n)"};
}
export async function agentInstaller(ctx){
  return installation(ctx,await distributions(ctx));
}
let preferredClient,preferredOS;
function installation(ctx,assets,grant=null){
  const host=deviceType(),type=clientType(),period=periodChoice();
  if(preferredClient)type.input.value=preferredClient;
  if(preferredOS)host.input.value=preferredOS;
  const controls=group("actions");
  const preview=element("pre","","agent-code");
  const text=element("p","","agent-hint");
  const steps=element("details","","agent-advanced");
  steps.append(element("summary","查看安装命令"),preview);
  const refresh=()=>{
    const hours=Number(period.input.value);
    const {ready,command}=cliSetup(ctx,grant,host.input.value,type.input.value,assets,hours);
    preview.textContent=command;
    const msg="请为 "+type.input.selectedOptions[0].text+" 安装并启用 GoldenHoop Skill（"+new URL("console/skills/goldenhoop/SKILL.md",ctx.root).href+"）与官方 MCP。"+
      "仅在本机完成客户端设置，不要在聊天中索取、读取或保存访问令牌。每 "+hours+" 小时检查更新，发现变化先提醒。"+
      (grant?"配对后把确认码告诉我，等待我在控制台授权。然后用安装结果中的 cli 路径运行 agent confirm --profile agent-"+short(grant.agent_id)+"，核对固定 ID "+grant.logical_id+"。项目操作全部在远端完成，断开时停止。":"安装后先检查连接状态，未配对时提示我在沙箱中点击「连接 Agent」。")+
      "\n"+(ready?"执行以下经过摘要校验的安装命令。":"先确认已安装当前服务匹配的官方 CLI。")+"\n"+command;
    text.textContent=ready?"包含官方 CLI、Skill 和 MCP。仅首次安装或更新后需要重新加载客户端。":"此服务尚未发布该平台的 CLI。请先安装匹配的官方命令行工具。";
    const primary=ctx.copyButton(grant?"复制配对提示":"复制完整接入提示",msg);primary.className="primary";
    controls.replaceChildren(primary,ctx.copyButton("复制安装命令",command));
  };
  host.input.onchange=type.input.onchange=period.input.onchange=()=>{
    preferredClient=type.input.value;preferredOS=host.input.value;refresh();
  };
  refresh();
  return group("wb-stack",group("pair-fields",type.label,host.label,period.label),text,controls,steps);
}
function scope(g){
  const p=g.policy;
  const parts=[roles[p.role],p.role==="viewer"?"只读":"读写和执行"];
  if(p.save)parts.push(p.auto_save?"执行成功后自动保存":"可保存版本");
  if(p.wake)parts.push("允许唤醒及连接新实例");
  if(g.online&&p.role!=="viewer")parts.push("使用已授权网络");
  if(p.power)parts.push("重启与停止此虚拟机");
  if(p.network)parts.push("修改本项目白名单");
  if(p.delete)parts.push("删除已停止的项目");
  if(p.max_runs)parts.push("提交 "+g.runs+" / "+p.max_runs+" 次");
  return parts.join(" · ");
}

function pairPanel(ctx,grant,assets){
  const status=element("p","等客户端提交配对请求…","pair-status");
  status.setAttribute("role","status");
  const tools=group("actions");
  const part=group("wb-stack",element("strong","仅授权「"+grant.name+"」访问所选沙箱"),element("small",scope(grant)),
    installation(ctx,assets,grant),element("small","配对邀请有效至 "+date(grant.pair_until)+"。不要把访问令牌发给 Agent。"),
    status,tools);
  ctx.openPanel("核对设备并授权",part);
  let stopped=false;
  const poll=async()=>{
    if(stopped||ctx.login.aborted||!part.isConnected)return;
    try{
      const result=await ctx.request(pairPath);
      const pending=result.items.find(x=>x.grant.key_id===grant.key_id);
      if(stopped||!part.isConnected)return;
      if(!pending||pending.revoked){
        status.textContent="邀请已过期或撤销，请重新配对。";tools.replaceChildren();return;
      }
      if(pending.grant.approved_at){
        status.textContent="授权成功。请让 Agent 继续确认连接，随后可在「Agent 接入」查看最近通信时间。";
        tools.replaceChildren(ctx.button("完成",async()=>{await ctx.panels.close();await ctx.refresh()}));return;
      }
      if(pending.code&&tools.childElementCount===0){
        status.textContent="核对 Agent 给出的确认码，必须与这里的 "+pending.code+" 一致。";
        tools.append(ctx.button("确认配对",async()=>{
          if(!await ctx.confirmAction("我已核对确认码 "+pending.code+"。授权范围为 "+scope(grant)+"，到期时间 "+date(grant.expires_at)+"。","核对一致并授权"))return;
          await ctx.post(pairPath+"/"+ctx.uuid(grant.key_id)+"/approve",{code:pending.code});
          tools.replaceChildren();await poll();
        },"primary"));
      }
      if(Date.now()>=Date.parse(grant.pair_until)){tools.replaceChildren();status.textContent="配对邀请已过期。";return}
    }catch{status.textContent="暂时无法查询配对状态，正在重试。"}
    if(!stopped&&part.isConnected)timer=setTimeout(poll,2500);
  };
  let timer=setTimeout(poll,150);
  ctx.panels.onClose(()=>{stopped=true;clearTimeout(timer)});
}
function invite(ctx,record){
  const b=record.binding,files=b.persistence==="files";
  const name=field("Agent 名称","开发助手","text",{maxLength:50});
  const role=select("授权角色",[["developer","开发者 · 编辑和运行"],["viewer","查看者 · 只读"],["maintainer","维护者 · 可选管理权限"]]);
  const hours=select("授权有效期",[["24","1 天"],["168","7 天"],["720","30 天"],["1","1 小时"]]);
  hours.input.value="168";
  const max=field("命令与终端启动次数上限",0,"number",{min:0,max:10000,step:1});
  const save=toggle("允许保存项目版本",files);
  const auto=toggle("命令成功后自动保存",files);
  const wake=toggle("允许唤醒及跟随此项目的新实例",record.state!=="running");
  const power=toggle("允许重启和停止这台虚拟机");
  const network=toggle("允许调整项目联网白名单");
  const deletion=toggle("允许删除已停止的项目");
  const options=group("pair-options",save.box,auto.box,wake.box,power.box,network.box,deletion.box);
  const note=element("small");
  note.setAttribute("role","status");
  const form=ctx.form([group("pair-fields",name.label,role.label,hours.label,max.label),options,note],
    "生成配对提示",async()=>{
      const permitted=t=>!t.box.hidden&&t.input.checked;
      const active=ctx.panels.guard();
      const policy={role:role.input.value,save:permitted(save),auto_save:permitted(save)&&permitted(auto),wake:permitted(wake),
        network:permitted(network),delete:permitted(deletion),max_runs:role.input.value==="viewer"?0:max.input.valueAsNumber};
      if(permitted(power))policy.power=true;
      const [result,assets]=await Promise.all([ctx.post(pairPath,{name:name.input.value.trim(),policy,hours:Number(hours.input.value),logical_id:b.id,
        sandbox_id:b.sandbox_id,generation:b.generation}),distributions(ctx)]);
      if(active())pairPanel(ctx,result,assets);
    });
  const update=()=>{
    const edit=role.input.value!=="viewer",manage=role.input.value==="maintainer";
    save.box.hidden=!edit||!files;
    auto.box.hidden=save.box.hidden||!save.input.checked;
    wake.box.hidden=!edit||b.persistence==="temporary";
    power.box.hidden=!record.vm||!edit||wake.box.hidden||!wake.input.checked||(files&&!save.input.checked);
    network.box.hidden=!manage||record.network!=="allowlist";
    deletion.box.hidden=!manage||(!files&&b.persistence!=="machine");
    max.label.hidden=!edit;
    const needsWake=record.state!=="running"&&(!edit||!wake.input.checked);
    form.querySelector("button.primary").disabled=needsWake;
    note.textContent=needsWake?"已停止的项目需要授权唤醒。":!edit?"可读取文件，不能执行命令或保存版本。":
      "次数填 0 表示不限。"+(files?"保存后只保留最近三个版本。":"")+(!wake.box.hidden&&wake.input.checked?"重新打开后可继续访问同一项目。":"授权仅限当前运行实例。")+
      (record.network&&record.network!=="offline"?"执行者可使用已授权的网络和服务凭据。":"");
  };
  form.addEventListener("change",update);update();
  return group("wb-stack",element("h3","授权这个沙箱"),form);
}

export async function agentStatus(ctx){
  const data=await ctx.request(pairPath);
  const wrap=group("box wb-stack");
  const active=data.items.filter(({grant:g,revoked})=>!revoked&&Date.parse(g.expires_at)>Date.now());
  const expired=data.items.filter(v=>!active.includes(v));
  wrap.append(group("section-title",element("h2","Agent 连接与授权"),element("small",active.length+" 项有效或待确认")));
  if(!active.length)wrap.append(element("p","在「沙箱」选择项目，再点「连接 Agent」生成专属配对提示。"));
  for(const {grant:g} of active){
    const seen=Date.parse(g.last_seen);
    const recent=Number.isFinite(seen)&&Date.now()-seen<75000;
    const expires=Date.parse(g.expires_at)-Date.now()<day;
    const action=group("actions");
    if(!g.approved_at)action.append(ctx.button("继续配对",async()=>pairPanel(ctx,g,await distributions(ctx))));
    else action.append(ctx.button("轮换密钥",async()=>{
      if(!await ctx.confirmAction("新设备获准后，原密钥立即失效。项目、权限和预算保持不变。","开始轮换"))return;
      const next=await ctx.post(pairPath,{name:g.name,logical_id:g.logical_id,sandbox_id:g.sandbox_id,generation:g.generation,policy:g.policy,hours:1,replaces:g.key_id});
      pairPanel(ctx,next,await distributions(ctx));
    }));
    action.append(ctx.button(g.approved_at?"撤销":"取消邀请",async()=>{
      if(!await ctx.confirmAction("停止「"+g.name+"」使用此授权？项目文件会保留。","确认撤销"))return;
      await ctx.remove(pairPath+"/"+ctx.uuid(g.key_id));await ctx.refresh();ctx.notice("已撤销");
    },"danger"));
    const label=!g.approved_at?"等待配对":!g.last_seen?"已授权，等待连接":recent?"最近有通信":"暂无近期通信";
    wrap.append(group("agent-grant",group("wb-title",group("actions",element("strong",g.name),
      element("span",label,"badge "+(recent?"good":"waiting")),expires?element("span","即将到期","badge waiting"):null),
      element("small",scope(g)),element("small","项目 "+short(g.logical_id)+" · 第 "+g.generation+" 代 · "+(g.client||"未连接")+" · 最近通信 "+date(g.last_seen)),
      element("small","到期 "+date(g.expires_at)+" · 授权 "+short(g.key_id))),action));
  }
  if(expired.length){
    const history=element("details","","agent-advanced");
    history.append(element("summary","已过期或已撤销 · "+expired.length));
    for(const {grant:g,revoked} of expired)history.append(element("p",g.name+" · "+short(g.key_id)+" · "+(revoked?"已撤销":"已过期")));
    wrap.append(history);
  }
  wrap.dataset.live="true";
  return wrap;
}
