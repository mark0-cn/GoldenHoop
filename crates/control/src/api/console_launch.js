// One configuration form drives the available presets. Inputs are always literal.
import {element,group,field,select,bytes} from "./ui.js";
import {connectionFields} from "./configs.js";
import {icon} from "./navigation.js";
import {catalog as recipes,finder,matchesEnvironment,windowsGroups} from "./choices.js";
import {imageCaption} from "./versions.js";

export const presets=[
  ["develop","code","开发环境","编辑、编译和测试，保留项目"],
  ["import","import","导入项目","从本地文件夹或 Git 开始"],
  ["desktop","desktop","图形桌面","打开可休眠的 Linux 桌面"],
  ["temporary","terminal","临时任务","快速运行，结束后释放"]
];
const reserved=/TOKEN|SECRET|PASSWORD|PRIVATE_KEY|API_KEY|ACCESS_KEY|CREDENTIAL|AUTHORIZATION|PROXY|^GOLDENHOOP_/i;
const variableName=/^[a-zA-Z_][a-zA-Z0-9_]{0,63}$/;
const encoder=new TextEncoder();
function variableAllowed(name,value){
  return variableName.test(name) && !reserved.test(name) && !value.includes("\0") && !value.includes("ghk_")
    && !/-----BEGIN .*PRIVATE KEY|:\/\/[^/?#]*@/.test(value) && encoder.encode(value).length<=2048;
}
export function variableFields(ctx,initial={},label="环境变量"){
  const area=element("textarea");
  area.setAttribute("aria-label",label);area.name="variables";area.rows=3;area.spellcheck=false;
  area.autocomplete="off";
  area.placeholder="NODE_ENV=development";
  area.value=Object.entries(initial).map(([k,v])=>k+"="+v).join("\n");
  const pick=field("导入 .env","","file",{required:false});
  const status=element("small");
  const title=element("label",label);
  title.append(area);
  function read(text,importing=false){
    const map=Object.create(null);
    let skipped=0;
    for(const [i,raw] of text.split(/\r?\n/).entries()){
      const line=raw.replace(/^\s*export\s+/,"");
      if(!line.trim()||/^\s*#/.test(line))continue;
      const eq=line.indexOf("="),key=line.slice(0,eq).trim();
      let value=line.slice(eq+1);
      if(importing && /^(['"]).*\1$/.test(value))value=value.slice(1,-1);
      if(eq<1||!variableAllowed(key,value)||importing&&/[$][({]|[\x60]/.test(value)){
        if(importing){skipped++;continue;}
        throw new Error("第 "+(i+1)+" 行变量无效或含敏感配置，请使用凭据绑定。");
      }
      if(Object.hasOwn(map,key))throw new Error("第 "+(i+1)+" 行变量名重复。");
      map[key]=value;
    }
    if(Object.keys(map).length>32)throw new Error("最多可配置 32 个变量。");
    return {map,skipped};
  }
  pick.input.onchange=async()=>{
    try{
      const file=pick.input.files[0];
      if(!file)return;
      if(file.size>65536)throw new Error("变量文件应小于 64 KiB。");
      const draft=read(area.value).map, incoming=read(await file.text(),true);
      for(const [k,v] of Object.entries(incoming.map)){
        if(Object.hasOwn(draft,k))throw new Error("已存在同名变量，请核对已有配置后重试。");
        draft[k]=v;
      }
      if(Object.keys(draft).length>32)throw new Error("导入后超过 32 个变量。");
      area.value=Object.entries(draft).map(([k,v])=>k+"="+v).join("\n");
      status.textContent="待确认 "+Object.keys(incoming.map).length+" 项，已跳过 "+incoming.skipped+" 项。请再次检查内容。";
      status.className="";
    }catch(e){status.className="error";status.textContent=e.message}
    finally{pick.input.value=""}
  };
  const note=element("small","每行 NAME=value。普通变量明文保存。请勿填写密码、密钥或私密地址。");
  const node=group("wb-stack",title,note,pick.label,status);
  return {node,area,value:()=>read(area.value).map};
}
export function fold(title,...children){
  const details=element("details",null,"wb-fold");
  details.append(element("summary",title),group("wb-stack",...children));
  return details;
}
export function cards(ctx,current=null,onPick,items=presets){
  const list=group("launch-presets");
  for(const [id,mark,title,description] of items){
    const btn=ctx.button("",()=>onPick(id),"launch-preset");
    btn.append(group("preset-icon",icon(mark)),group("wb-stack",element("strong",title),element("small",description)));
    if(current)btn.setAttribute("aria-pressed",String(id===current));
    btn.dataset.preset=id;
    list.append(btn);
  }
  return list;
}
const skip=/^(?:\.git|\.hg|\.svn|\.codex|\.github-secrets|\.dev-cache|credentials\.json|credentials\.toml|secrets\.json|\.ssh|\.gnupg|\.aws|\.kube|\.config|node_modules|\.?venv|__pycache__|target|\.terraform|\.cache|\.npmrc|\.pypirc|\.netrc|\.git-credentials|\.docker|\.azure|\.gcloud|\.env.*|id_rsa.*|id_ed25519.*|.+\.(?:pem|key|p12|pfx|jks|kdbx))$/i;
export function selection(files){
  const seen=new Set(),items=[];
  let total=0,skipped=0;
  for(const file of files){
    const path=file.webkitRelativePath.split("/").slice(1);
    if(!path.length||path.some(k=>!k||/[. ]$/.test(k)||/^(?:aux|con|nul|prn|com[0-9]|lpt[0-9])(?:\..*)?$/i.test(k)||/[\u0000-\u001f\\:*?"<>|]/.test(k)||skip.test(k))){skipped++;continue;}
    const name=path.join("/");
    if(seen.has(name.toLowerCase())||name.length>=490)throw new Error("文件路径过长或重复。");
    seen.add(name.toLowerCase());
    if(file.size>16*1024**2)throw new Error("单文件超过 16 MiB，请使用 SDK 分块传输。");
    total+=file.size;
    if(total>256*1024**2||items.length>=4096)throw new Error("文件夹超过 256 MiB 或 4096 个文件，请缩小导入范围。");
    items.push({file,name});
  }
  if(!items.length)throw new Error("没有可导入的项目文件。");
  return {items,skipped,total,seen};
}

function devcontainer(text){
  // Dev Containers commonly use JSON with comments and trailing commas.
  // Keep quoted URLs and escapes intact. Never evaluate expressions.
  return JSON.parse(text.replace(/"(?:[^"\\]|\\.)*"|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g,x=>x.startsWith('"')?x:" ")
    .replace(/"(?:[^"\\]|\\.)*"|,\s*(?=[}\]])/g,x=>x.startsWith('"')?x:""));
}
async function detectProject(files){
  const dev=files.items.find(f=>[".devcontainer/devcontainer.json",".devcontainer.json"].includes(f.name));
  let env="",variables={};
  if(dev&&dev.file.size<65536){
    try{
      const config=devcontainer(await dev.file.text());
      const custom=config?.customizations?.goldenhoop?.environment;
      const base=String(config?.image||"").split("/").pop().split(":")[0];
      env=typeof custom==="string"?custom:({node:"nodejs","javascript-node":"nodejs","typescript-node":"nodejs",python:"python",rust:"rust"})[base];
      variables=Object.fromEntries(Object.entries(config?.containerEnv||{}).filter(([k,v])=>
        typeof v==="string"&&variableAllowed(k,v)&&!v.includes("$")&&!v.includes("\n")).slice(0,32));
    }catch{ /* Unsupported declarations leave the environment selectable. */ }
  }
  if(!env)env=files.seen.has("cargo.toml")?"rust":files.seen.has("package.json")?"nodejs":
    ["pyproject.toml","requirements.txt","setup.py"].some(f=>files.seen.has(f))?"python":"ai-coding";
  return {env,variables};
}

export async function syncProject(ctx,id,source){
  const hashes=Object.create(null);
  const path="v1/sandboxes/"+id;
  if(source.kind==="git"){
    await ctx.exec(id,["git","-c","credential.helper=","-c","http.followRedirects=false","clone","--depth","1","--",source.url,"."],180,{cwd:"/workspace/project"});
    return hashes;
  }
  let next=0,done=0;
  const upload=async()=>{
    while(next<source.items.length){
      ctx.login.throwIfAborted();
      const {file,name}=source.items[next++];
      const data=new Uint8Array(await file.arrayBuffer());
      hashes[name]=await fileHash(data);
      if(source.expected)ctx.check(source.expected[name]===hashes[name],"本地文件已变化，请重新选择并核对。");
      await ctx.request(path+"/files",{method:"PUT",body:{path:"project/"+name,data_base64:ctx.base64(data)},signal:AbortSignal.timeout(90000)});
      done++;
      if(done%8===0||done===source.items.length)ctx.notice("已上传 "+done+" / "+source.items.length+" 个文件",false,true);
    }
  };
  const results=await Promise.allSettled(Array.from({length:Math.min(2,source.items.length)},upload));
  const failed=results.find(r=>r.status==="rejected");
  if(failed)throw failed.reason;
  return hashes;
}
export async function fileHash(bytes){
  return Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",bytes)),x=>x.toString(16).padStart(2,"0")).join("");
}

export async function sourceState(ctx,b,action){
  const state=await ctx.request("v1/sandboxes/"+ctx.uuid(b.id)+"/source",{method:"POST",body:{action,sandbox_id:b.sandbox_id,generation:b.generation},signal:AbortSignal.timeout(295000)});
  ctx.check(state.id===b.id&&state.generation===b.generation&&state.sandbox_id===b.sandbox_id&&state.files,"运行实例已变化，暂不继续同步。");
  return state.files;
}
function repository(raw){
  const u=new URL(raw.trim());
  if(u.protocol!=="https:"||u.username||u.password||u.port||u.search||u.hash||!/^\/[\w.-]+(?:\/[\w.-]+)+$/.test(u.pathname))
    throw new Error("请使用不含用户名、密码和令牌的 HTTPS 仓库地址。");
  return u;
}
function checkBox(label,hint){
  const f=field("","","checkbox",{required:false,checked:false,name:label});
  f.label.className="wb-switch";f.input.setAttribute("aria-label",label);
  f.label.append(group("wb-stack",element("strong",label),element("small",hint)));
  return f;
}
function storageChoices(){
  return select("停止时",[
    ["files","保留项目文件和依赖缓存"],["temporary","删除临时数据"],["memory","休眠，保留运行状态"]
  ]);
}
function valueField(label,initial,hint){return field(label,initial,"text",{required:false,placeholder:hint})}
function domains(value){
  return [...new Set(value.trim().toLowerCase().split(/[\s,，]+/).filter(Boolean))];
}
function projectSource(ctx,onDetected) {
  const kind=select("项目来源",[["empty","空白项目"],["folder","本地文件夹"],["git","Git 仓库"]]);
  const folder=field("选择本地项目","","file",{required:false});
  folder.input.setAttribute("webkitdirectory","");
  folder.input.multiple=true;
  const git=valueField("HTTPS 仓库地址","","https://github.com/owner/project.git");
  const proof=checkBox("已核对文件清单","只上传选中的项目文件。请确认没有敏感数据。");
  const summary=element("div",null,"wb-stack");
  const warning=element("small","只同步项目文件。跳过 .git、.env、常见密钥、依赖和构建目录。不会执行仓库中的初始化脚本。");
  let chosen=null,rev=0;
  const update=()=>{
    folder.label.hidden=warning.hidden=kind.input.value!=="folder";
    git.label.hidden=kind.input.value!=="git";
    summary.hidden=proof.label.hidden=folder.label.hidden||!folder.input.files.length;
    git.input.required=!git.label.hidden;
    proof.input.required=!proof.label.hidden;
    folder.input.required=!folder.label.hidden;
  };
  kind.input.onchange=()=>{
    update();
    if(kind.input.value==="git")onDetected("ai-coding",{},null,true);
  };
  folder.input.onchange=async()=>{
    const epoch=++rev;
    chosen=null;proof.input.checked=false;
    summary.textContent="正在识别项目…";update();
    try{
      const files=selection(folder.input.files);
      const detected=await detectProject(files);
      if(rev!==epoch||kind.input.value!=="folder")return;
      chosen=files;
      const list=element("pre",files.items.map(x=>x.name).join("\n"));
      summary.replaceChildren(fold("核对 "+files.items.length+" 个文件 · "+bytes(files.total)+" · 排除 "+files.skipped+" 项",list));
      onDetected(detected.env,detected.variables,files.items[0].file.webkitRelativePath.split("/")[0],false);
    }catch(e){summary.replaceChildren(element("p",e.message,"error"))}
  };
  update();
  return {node:group("wb-stack",kind.label,folder.label,git.label,warning,summary,proof.label),kind:kind.input,update,value(){
    if(kind.input.value==="git")return {kind:"git",url:repository(git.input.value).href};
    if(kind.input.value==="empty")return null;
    if(!chosen||!proof.input.checked)throw new Error("请先选择项目目录并核对文件清单。");
    return {kind:"folder",items:chosen.items};
  }};
}

export async function launchForm(ctx,preset="develop",initial={}){
  const {button,panels,notice,check,environmentNames,request}=ctx;
  const current=panels.guard();
  const targetSpace=ctx.flow?.teamId();
  if(targetSpace)check(ctx.flow.allowed(targetSpace),"当前项目只读，请先取得项目开发或测试权限。");
  const [catalog,quota]=await Promise.all([request(ctx.flow?.catalog()||"v1/sandboxes/catalog"),ctx.access?.personal?null:request("v1/quota").catch(()=>null)]);
  if(!current())return;
  check(catalog.can_create,"此令牌没有创建沙箱的权限。");
  const options=catalog.environments;
  const isWindows=v=>v?.qemu&&v.os==="windows";
  const windows=options.filter(opt=>isWindows(opt)&&opt.ready);
  if(initial.environment&&!options.some(o=>o.name===initial.environment))
    throw new Error("所选模板已下线或授权已变化。请刷新模板库后重新选择。");
  if(preset==="windows"&&!windows.length)throw new Error("没有可用的 Windows 桌面。请刷新模板库后重试。");
  if(options.some(o=>o.name===initial.environment&&isWindows(o)))preset="windows";
  const entries=options.map(v=>[v.name,v.qemu?imageCaption(v):environmentNames[v.name]||v.name]);
  check(entries.length,"没有已登记的开发环境。请在系统管理中检查镜像。");
  const form=element("form",null,"launch-form");
  form.method="post";
  form.setAttribute("aria-label","新建沙箱");
  const name=field("名称",initial.name||"","text",{maxLength:60,required:false,placeholder:"留空自动命名"});
  const env=select("环境模板",entries);
  const families=windowsGroups(windows);
  const family=select("Windows 系统",families.choices);
  family.input.required=false;
  function showGroup(){
    for(const [i,opt] of options.entries()){
      env.input.options[i].hidden=selected==="windows"&&(!isWindows(opt)||!families.match(opt,family.input.value));
    }
  }
  family.input.onchange=()=>{
    const target=windows.find(o=>families.match(o,family.input.value));
    if(!target)return;
    showGroup();
    if(!families.match(picked(),family.input.value)){
      env.input.value=target.name;
      env.input.dispatchEvent(new Event("change",{bubbles:true}));
    }
    if(browse.open)find();
  };
  const search=finder("筛选环境模板","输入系统、软件或版本，如 Win7 2013");
  const results=group("environment-options");
  const browse=fold("搜索其他模板",search.label,results);
  browse.hidden=entries.length<8;
  const find=()=>{
    const matches=options.filter((o,i)=>!env.input.options[i].hidden&&
      matchesEnvironment(search.input.value,entries[i][1],o.name,o.version_id,o.image_version));
    results.replaceChildren(...matches.map(o=>{
      const b=button(o.qemu?imageCaption(o):environmentNames[o.name]||o.name,()=>{
        env.input.value=o.name;
        env.input.dispatchEvent(new Event("change",{bubbles:true}));
        browse.open=false;
        env.input.focus();
      },"environment-option");
      b.disabled=!o.ready;
      if(!o.ready)b.append(element("small","暂不可用"));
      else if(o.name===env.input.value)b.append(icon("check"));
      return b;
    }));
    if(!matches.length)results.append(element("small","没有找到对应的模板。请调整关键词。"));
  };
  search.input.addEventListener("input",find);
  search.input.addEventListener("keydown",event=>{
    if(event.key!=="Enter")return;
    event.preventDefault();
    const matches=results.querySelectorAll("button:not(:disabled)");
    if(!event.isComposing&&matches.length===1)matches[0].click();
  });
  browse.addEventListener("toggle",()=>{if(browse.open){search.input.value="";find();search.input.focus()}});
  const persistence=storageChoices();
  const copyNotice=element("small",null,"copy-warning");
  copyNotice.id="full-copy-"+crypto.randomUUID();
  copyNotice.setAttribute("role","status");
  persistence.input.setAttribute("aria-describedby",copyNotice.id);
  const retain=new Option("保留整机磁盘（不保留内存）","machine");
  const canKeep=o=>o?.disk_tasks&&o?.can_snapshot;
  if(options.some(o=>o.machine||canKeep(o)))persistence.input.add(retain);
  const filesChoice=persistence.input.querySelector('[value="files"]');
  const projectSize=select("独立项目盘容量",["4","8","16","32","64","128","256","512"].map(n=>[String(Number(n)*1024),n+" GiB"]));
  projectSize.input.value="16384";
  const projectNote=element("small","在 Windows 的「计算机」中找 GH-Projects 盘，将项目和依赖放在里面。容量按需占用，停止时会清空系统盘上的更改。");
  projectNote.id="project-disk-"+crypto.randomUUID();
  projectSize.input.setAttribute("aria-describedby",projectNote.id);
  projectSize.label.append(projectNote);
  const network=select("联网方式",[["offline","离线"],["allowlist","默认白名单"],["public","开放公网（受控代理）"]]);
  const netTip=element("small");
  const netId="launch-network-"+crypto.randomUUID();
  network.input.id=netId;
  network.label.htmlFor=netId;
  netTip.id=netId+"-help";
  netTip.setAttribute("role","status");
  network.input.setAttribute("aria-describedby",netTip.id);
  const domainsText=valueField("额外允许的域名","","例如 packages.example.com，多个用逗号分隔");
  const environmentNote=element("small");
  const desktop=checkBox("开启图形桌面","终端和文件仍然可用。");
  const size=select("屏幕分辨率",[["1280x720","1280 × 720"],["1600x900","1600 × 900"],["1024x768","1024 × 768"]]);
  const displayHelp=element("small");
  displayHelp.className="display-help";
  const variable=variableFields(ctx,initial.variables);
  const services=await connectionFields(ctx,initial.connections,catalog.service_connections===true);
  if(!current())return;
  const inherited=Object.entries(initial.template_variables||{});
  const cpu=field("CPU 核数","2","number",{min:0.25,max:8,step:0.25});
  const memory=field("内存（GiB）","2","number",{min:0.25,max:16,step:0.25});
  const space=select("工作目录容量",[["auto","自动分配"]]);
  function setSpace(max,initialValue){
    const before=Number(initialValue??space.input.value);
    const options=new Set([1024,2048,3072,4096,Math.ceil(max/2),max]);
    if(Number.isSafeInteger(before))options.add(before);
    for(let v=8192;v<max;v*=2)options.add(v);
    const initial=Math.min(4096,Math.max(64,Math.floor(Number(memory.input.value)*512)));
    const sizes=[...options].filter(n=>n>initial&&n<=max&&Number.isSafeInteger(n)).sort((a,b)=>a-b);
    space.input.replaceChildren(new Option("自动分配 · "+bytes(initial*1048576),"auto"),...sizes.map(n=>new Option(bytes(n*1048576),String(n))));
    if(sizes.includes(before))space.input.value=String(before);
  }
  function durations(target,max){
    const previous=Number(target.value);
    const options=[...new Set([120,600,1200,1800,3600,7200,14400,28800,43200,86400,max,previous])].filter(n=>n>=120&&n<=max).sort((a,b)=>a-b);
    const title=n=>n%3600===0?n/3600+" 小时":n%60===0?n/60+" 分钟":n+" 秒";
    target.replaceChildren(...options.map(v=>new Option(title(v),String(v))));
    if(options.length)target.value=String(options.includes(previous)?previous:options.at(-1));
  }
  const ttl=select("单次有效期",[["1200","20 分钟"],["3600","1 小时"],["14400","4 小时"],["28800","8 小时"],["86400","24 小时"]]);
  function setLifetime(seconds){
    // A shorter maximum on the previous template can remove this option.
    // Restore it before clamping to the newly chosen template's own limits.
    if(!Array.from(ttl.input.options).some(o=>o.value===String(seconds)))
      ttl.input.add(new Option(seconds+" 秒",String(seconds)));
    ttl.input.value=String(seconds);
  }
  const replicas=field("创建数量", "1", "number",{min:1,max:16,step:1});
  const warm=checkBox("优先使用预热实例","仅领取相同配置的实例。沿用原到期时间，可能早于所选有效期。没有匹配项时按当前规格新建。");
  warm.input.checked=initial.prefer_warm===true;
  const idle=select("空闲后休眠",[["0","关闭"],["120","2 分钟"],["300","5 分钟"],["600","10 分钟"]]);
  const retention=select("休眠快照保留时间",[["0","手动删除"],["86400","1 天"],["604800","7 天"]]);
  const cwd=valueField("默认工作目录","/workspace/project","项目目录内的路径");
  const startup=valueField("启动命令","","可选，例如 python -m pytest");
  const metadata=variableFields(ctx,initial.labels,"标签（最多 16 个）");
  const envHelp=element("small");
  const project=projectSource(ctx,(detected,vars,title,git)=>{
    if(entries.some(([k])=>k===detected))env.input.value=detected;
    if(!name.input.value&&title)name.input.value=title.slice(0,60);
    if(Object.keys(vars).length&&!variable.area.value){
      variable.area.value=Object.entries(vars).map(([k,v])=>k+"="+v).join("\n");
      variables.open=true;
      envHelp.textContent="识别到配置文件中的普通变量，请核对。";
    }
    if(git&&catalog.can_network)network.input.value="allowlist";
    if(persistence.input.value==="memory")persistence.input.value="files";
    update();
  });
  const source=fold("项目来源",project.node);
  const resourceHint=element("small");
  const compute=fold("资源与有效期",group("wb-fields",cpu.label,memory.label,space.label,ttl.label,idle.label,retention.label,replicas.label),warm.label,resourceHint);
  const variables=fold("环境变量与凭据",inherited.length?group("wb-stack",element("strong","继承的普通变量 · 同名沙箱变量优先"),
    element("pre",inherited.map(([k,v])=>k+"="+v).join("\n"))):null,variable.node,envHelp,
    element("small",services.node?"联网后可以引用 HTTPS 服务凭据。请勿把令牌粘贴到普通变量。":"普通变量在配置和任务记录中可见。请勿填写令牌或密码。"),services.node);
  const advanced=fold("启动与标签",cwd.label,startup.label,element("small","仅填写你信任的命令。每次全新启动执行一次，唤醒不会重复执行。"),metadata.node);
  const displayOption=group("display-option",desktop.label,size.label);
  const details=group("wb-stack launch-options",
    group("wb-fields launch-environment",family.label,env.label,name.label),group("environment-line",environmentNote,browse),source,
    displayOption,displayHelp,
    group("wb-fields",persistence.label,network.label),copyNotice,netTip,domainsText.label,projectSize.label,compute,variables,advanced);
  const attachment=ctx.flow?.launchFiles();
  if(attachment)details.insertBefore(attachment.node,advanced);
  const summary=group("wb-stack preview-plan");
  const submit=element("button","创建并打开","primary");submit.type="submit";
  const cancel=button("取消",()=>panels.back(),"form-cancel");
  const error=element("p",null,"error");
  error.setAttribute("role","alert");
  const actions=group("form-actions",cancel,submit);
  const picked=()=>options.find(x=>x.name===env.input.value);
  function applyVmDefaults(){
    const item=picked(),boot=item?.boot_defaults;
    cpu.input.value=String((boot?.cpu_millis??2000)/1000);
    memory.input.value=String((boot?.memory_mib??4096)/1024);
    network.input.value=item?.desktop_web&&catalog.can_network&&["allowlist","public"].includes(item.network_default)?item.network_default:"offline";
  }
  let previousMemory=false;
  let selected=preset;
  const available=presets.filter(([id])=>id!=="desktop"||options.some(o=>!o.qemu&&o.name==="base"&&o.hibernate));
  if(windows.length){
    const desktop=available.findIndex(([id])=>id==="desktop");
    if(desktop>=0)available[desktop]=["desktop","desktop","Linux 桌面","XFCE · 可休眠"];
    available.splice(1,0,["windows","windows","Windows 桌面","选择系统和版本"]);
  }
  const shortcuts=cards(ctx,preset,choose,available);
  function highlight(choice){
    selected=choice;
    family.label.hidden=family.input.disabled=choice!=="windows"||!families.choices.length;
    family.input.value="";
    showGroup();
    for(const b of shortcuts.querySelectorAll("button"))b.setAttribute("aria-pressed",String(b.dataset.preset===choice));
  }
  const chart=group("launch-body",details,group("launch-summary",summary));
  if(ctx.flow?.teams)form.append(element("small","创建到 · "+(targetSpace?ctx.flow.title(targetSpace):"个人空间"),"launch-scope"));
  form.append(shortcuts,chart,error,actions);
  function matchDefaults(){
    const item=picked(),native=!item?.qemu&&persistence.input.value==="memory";
    if(item?.qemu&&item.boot_defaults)return;
    const offer=native?catalog.desktop_capacity:item?.capacity;
    if(!offer?.fresh)return;
    const step=native||item?.qemu?1000:250;
    const fit=(k,value,increment,minimum)=>{
      const limit=Math.min(offer.limits?.[k]??Infinity,offer.remaining?.[k]??Infinity);
      const next=Math.floor(Math.min(value,limit)/increment)*increment;
      return next>=minimum?next:value;
    };
    cpu.input.value=String(fit("cpu_millis",Number(cpu.input.value)*1000,step,step)/1000);
    memory.input.value=String(fit("memory_mib",Number(memory.input.value)*1024,256,native?512:256)/1024);
  }
  function choose(choice) {
    const native=choice==="desktop",temporary=choice==="temporary";
    if(!available.some(([id])=>id===choice))throw new Error("当前环境不可用，请在模板库重新选择。");
    highlight(choice);browse.open=false;
    const win=choice==="windows";
    const preferred=native||temporary?"base":"python";
    env.input.value=win?windows[0].name:entries.some(([n])=>n===preferred)?preferred:entries[0][0];
    desktop.input.checked=native||win;
    persistence.input.value=native?"memory":temporary||win?"temporary":"files";
    setLifetime(temporary||native?1200:28800);
    cpu.input.value=temporary||native?"1":"2";
    memory.input.value=native?"0.5":temporary?"1":"2";
    network.input.value="offline";
    project.kind.value=choice==="import"?"folder":"empty";
    project.update();
    source.open=choice==="import";
    update();
    if(win)applyVmDefaults();
    matchDefaults();update();
  }
  function update(){
    const item=picked(),vm=!!item?.qemu,viewer=vm&&!item.managed;
    displayOption.hidden=viewer||!item?.desktop&&persistence.input.value!=="memory";
    retain.disabled=retain.hidden=!item?.machine&&!canKeep(item);
    const diskSize=item?.virtual_bytes?bytes(item.virtual_bytes):"";
    retain.textContent=canKeep(item)?(item.admin_only?"配置草稿":"保留工作盘")+"（全盘复制"+(diskSize?" "+diskSize:"")+"，较慢）":"保留整机磁盘（不保留内存）";
    persistence.input.querySelector('[value="temporary"]').textContent=viewer?"删除临时数据（快速启动）":"删除临时数据";
    filesChoice.disabled=viewer&&!item.project_disk;
    filesChoice.textContent=viewer?"保留项目盘（重置系统盘，无原生快照）":"保留项目文件和依赖缓存";
    if((retain.disabled&&persistence.input.value==="machine")||(filesChoice.disabled&&persistence.input.value==="files")){
      persistence.input.value=viewer?"temporary":"files";
    }
    if(!item?.hibernate&&persistence.input.value==="memory")persistence.input.value=viewer?"temporary":"files";
    projectSize.label.hidden=projectSize.input.disabled=!viewer||!item.project_disk||persistence.input.value!=="files";
    if(viewer)desktop.input.checked=true;
    if(vm){project.kind.value="empty";project.update()}
    source.hidden=vm;variables.hidden=advanced.hidden=viewer;
    if(services.node)services.node.hidden=vm;
    const native=!vm&&persistence.input.value==="memory";
    if(previousMemory!==native){
      cpu.input.value=native?"1":"2";
      memory.input.value=native?"0.5":"2";
      setLifetime(native?1200:28800);
      cwd.input.value=native?"/workspace":"/workspace/project";
      previousMemory=native;
    }
    persistence.input.querySelector('[value="memory"]').disabled=!item?.hibernate;
    desktop.input.disabled=viewer||native||!item?.desktop;
    if(native)desktop.input.checked=true;
    else if(!item?.desktop)desktop.input.checked=false;
    network.input.disabled=native||!catalog.can_network||(viewer&&!item.desktop_web);
    const publicWeb=network.input.querySelector('[value="public"]');
    publicWeb.hidden=publicWeb.disabled=catalog.can_public===false;
    if(network.input.disabled||(publicWeb.disabled&&network.input.value==="public"))network.input.value="offline";
    size.label.hidden=vm||!desktop.input.checked;
    displayHelp.textContent=viewer?(isWindows(item)?"Windows 通过图形桌面操作。系统启动后可以拖入文件或从项目中选择。":"通过图形桌面操作，分辨率由虚拟机管理。"):vm?"客体服务响应后才可使用终端。桌面分辨率由虚拟机管理。":native?"可以休眠并恢复已打开的程序。":item?.desktop?
      "桌面在当前环境中运行，共用相同的文件和资源。":"该环境尚无配套桌面镜像。需要桌面时请选择支持的环境或图形桌面预设。";
    const tools=recipes.find(([k])=>k===item?.name)?.[1]||"Shell · 常用命令";
    environmentNote.textContent=vm?[item.os==="windows"?"Windows":"Linux",item.admin_only?"仅管理员":item.assigned?(item.can_snapshot?"已授权使用和快照":"已授权使用"):viewer?"仅桌面":"支持 Guest Agent"].join(" · "):native?"Linux · XFCE":tools;
    if(vm&&item.boot_defaults){
      const boot=item.boot_defaults;
      environmentNote.textContent+=" · 镜像默认 "+boot.cpu_millis/1000+" 核、"+boot.memory_mib/1024+" GiB";
      if(Number(cpu.input.value)*1000!==boot.cpu_millis||Number(memory.input.value)*1024!==boot.memory_mib)
        displayHelp.textContent="本次规格与镜像默认值不同。如果系统无法启动，请恢复镜像默认规格后重试。";
    }
    const net=network.input.value;
    netTip.textContent=native?"可休眠桌面使用独立的网络策略。":!catalog.can_network?"当前账号或密钥没有联网管理权限。":
      viewer?(!item.desktop_web?"此实例未启用桌面联网或网络隔离检查未通过，当前仅可离线启动。":
      net==="offline"?"不接入网卡。如需在桌面浏览网页，请选择白名单或开放公网。":
      net==="allowlist"?"允许通过 HTTPS 访问 "+catalog.allowlist.length+" 个默认域名和下方添加的域名。运行时可在「联网管理」增删。":
      "允许桌面应用通过域名访问公网 HTTPS 和部分 HTTP 网页。禁止直连 IP 和内网。请确认镜像不含敏感数据。"):
      vm&&net!=="offline"?"联网仅适用于终端内使用代理的程序。":
      net==="offline"?"只在沙箱内运行。安装依赖可选默认白名单。":net==="allowlist"?
      "已包含 "+catalog.allowlist.length+" 个软件源域名，运行中可增删自定义域名。":"允许通过代理访问公网 HTTPS 及部分 HTTP 请求。内网、主机和元数据地址仍被隔离。";
    domainsText.label.hidden=net!=="allowlist";
    services.update(!vm&&!native&&net!=="offline");
    const offer=native?catalog.desktop_capacity:item?.capacity;
    const bound=offer?.limits||{};
    const remain=offer?.remaining||{};
    const maxAge=bound.ttl_seconds??(native?1200:86400);
    durations(ttl.input,maxAge);
    for(const field of [memory,ttl])field.input.disabled=native&&!offer;
    cwd.input.disabled=native;
    for(const opt of idle.input.options)opt.disabled=Number(opt.value)>Number(ttl.input.value)-120;
    if(idle.input.selectedOptions[0]?.disabled)idle.input.value="0";
    for(const field of [idle,retention])field.label.hidden=!native;
    cpu.input.step=native||vm?"1":"0.25";cpu.input.min=cpu.input.step;
    const caps=native?catalog.desktop_limits:catalog.command_limits;
    const cpuMax=(bound.cpu_millis??(vm?8000:caps?.cpu_millis??8000))/1000;
    const memMax=(bound.memory_mib??(vm?16384:(caps?.memory_bytes??16*2**30)/1048576))/1024;
    cpu.input.max=String(cpuMax);
    memory.input.min=native?"0.5":"0.25";
    memory.input.max=String(memMax);
    space.label.hidden=native||!item?.online_resize;
    setSpace(Math.min(Number(memory.input.value)*1024,bound.workspace_mib??Infinity));
    resourceHint.textContent=vm?(persistence.input.value==="machine"?"每个项目单独保留一份系统盘。":"共用只读基础盘，每台只保存自己的改动。")+(item?.virtual_bytes?"单台虚拟容量 "+bytes(item.virtual_bytes)+"，实际占用随写入增长。":""):(native?"释放计算资源请先休眠。":"目录数据占用沙箱内存，可用容量受内存上限约束。")+
      (offer?" 单台最多 "+cpuMax+" 核、"+bytes(memMax*2**30)+"。":"");
    const mode=persistence.input.value;
    const available=quota?.available;
    const copying=canKeep(item)&&mode==="machine";
    copyNotice.hidden=!copying;
    copyNotice.textContent=copying?"首次要复制并校验整个系统盘"+(diskSize?"（"+diskSize+"）":"")+"，可能需要排队，耗时可达数十分钟。准备完成后到「沙箱」点「启动」。仅做临时测试可选「删除临时数据」。":"";
    const message=copying?"保留系统和软件改动，关机后可以"+(item.admin_only?"保存为新版本或创建快照。":"创建个人快照。"):mode==="machine"?"停止后保留独立的系统盘，继续占用存储。请在关机前保存已打开的文件。":viewer&&mode==="memory"?"到期前点击「休眠」保存系统盘和运行中的程序，释放 CPU 和内存。唤醒后继续使用。":viewer&&mode==="files"?"保留 "+projectSize.input.selectedOptions[0].text+" 项目盘。桌面文件请移到 GH-Projects 盘。此模式不支持运行中打原生快照。":vm&&mode==="files"?"保存项目目录。系统盘的其他更改在释放后丢弃。":vm?"终止或到期会删除本机的改动，不影响基础盘或其他人的桌面。":native?"到期前请主动休眠，或设置空闲休眠。":mode==="files"?
      "保存并停止会保留项目和缓存。到期前请保存，未保存的更改会丢失。":"停止或到期后，临时文件将被删除。";
    replicas.label.hidden=replicas.input.disabled=copying||project.kind.value!=="empty";
    const quantity=replicas.input.disabled?1:Math.max(1,replicas.input.valueAsNumber||1);
    warm.label.hidden=warm.input.disabled=item?.admin_only||item?.assigned||mode==="machine"||(viewer&&(net!=="offline"||mode!=="temporary"))||!catalog.prewarm||native&&(idle.input.value!=="0"||retention.input.value!=="0");
    const pool=warm.input.checked&&!warm.input.disabled;
    const eachCPU=cpu.input.valueAsNumber*1000,eachRam=memory.input.valueAsNumber*1024;
    const bounds=[
      [remain.sandboxes??available?.sandboxes,1,"实例名额"],
      [remain.cpu_millis??available?.cpu_millis,eachCPU,"CPU"],
      [remain.memory_mib??(available?.memory_bytes/1048576),eachRam,"内存"],
      [remain.pids??available?.pids,offer?.defaults?.pids??256,"进程额度"],
      [remain.workspaces,1,"工作区数量"],[remain.batch??(offer?256:16),1,"批量创建"]
    ].filter(([n,c])=>Number.isFinite(n)&&c>0).map(([n,c,label])=>[Math.floor(n/c),label]).sort((a,b)=>a[0]-b[0]);
    const maximum=copying?item.disk_capacity?.working_disks:bounds[0]?.[0];
    replicas.input.max=String(Math.max(1,pool?remain.batch??16:maximum??16));
    const mount=space.input.value==="auto"?Math.min(Math.max(64,Math.floor(eachRam/2)),4096):Number(space.input.value);
    const warning=offer&&!offer.fresh?"暂时无法核实节点余量，请稍后刷新。":
      maxAge<120?"策略不允许在此环境启动新实例。":
      eachCPU>cpuMax*1000||eachRam>memMax*1024?"超出单台上限，请展开「资源与有效期」调整。":
      !space.label.hidden&&mount>bound.workspace_mib?"工作目录超过策略上限，请降低内存或联系管理员。":
      mode==="files"&&!viewer&&(bound.versions===0||bound.revision_mib===0)?"当前策略已停用版本保存，请选择临时使用或联系管理员。":
      copying&&(maximum===0||remain.workspaces===0)?"工作盘数量或存储余量不足，请检查资源策略。":
      !copying&&!pool&&quantity>maximum?"受"+bounds[0][1]+"限制，请减少数量或调整规格。":
      !native&&!item?.ready?"此开发环境暂时不可用。":native&&!item?.hibernate?"此环境不支持内存休眠。":"";
    const plan=group("wb-stack",
      element("h3","本次申请"),element("strong",item.title||environmentNames[item.name]||item.name),
      item.qemu?element("span",[item.image_version||"版本未标注","ID "+(item.version_id||item.name.slice(5)).slice(0,8)].join(" · "),"launch-version"):null,
      quantity>1?element("strong",quantity+" 个沙箱 · 共 "+Number(cpu.input.value)*quantity+" 核 · "+Number(memory.input.value)*quantity+" GiB"):null,
      element("span",(quantity>1?"每个 ":"")+cpu.input.value+" 核 · "+memory.input.value+" GiB · "+(pool?"最长 ":"")+(ttl.input.selectedOptions[0]?.textContent||"当前禁止启动")),
      pool?element("small","匹配到预热实例时，以该实例的剩余时间为准。"):null,
      element("span",persistence.input.selectedOptions[0].textContent),
      element("span",network.input.selectedOptions[0].textContent),element("small",message),
      Number.isFinite(maximum)?element("small",copying?"可再准备 "+maximum+" 块工作盘 · 每块预留 "+bytes(item.disk_capacity.unit_mib*1048576):"按本次规格估计还能启动 "+maximum+" 台 · 主要限制为"+bounds[0][1]):null,
      mode==="files"&&!viewer&&offer?element("small","最多保留 "+(bound.versions??catalog.history)+" 版 · 单版压缩后上限 "+bytes(bound.revision_mib!=null?bound.revision_mib*1048576:catalog.max_archive_bytes)):null,
      warning?element("p",warning,"error"):null);
    summary.replaceChildren(plan);
    attachment?.update(picked(),persistence.input.value);
    if(attachment?.hasFiles())summary.append(element("small","启动后自动分发，进度在「任务中心 → 分发与测试」查看。"));
    submit.disabled=!!warning;
    submit.textContent=copying?(item.admin_only?"创建配置草稿":"准备独立工作盘"):quantity>1?"创建 "+quantity+" 个沙箱":selected==="import"?"导入并打开":desktop.input.checked?"创建并进入桌面":"创建并进入终端";
  }
  choose(preset);
  if(initial.environment&&entries.some(([n])=>n===initial.environment)){
    env.input.value=initial.environment;
    if(initial.desktop&&picked().desktop)desktop.input.checked=true;
    if(initial.persistence==="memory"&&picked()?.hibernate){persistence.input.value="memory";update();}
    if(picked()?.qemu){if(!picked().managed&&!initial.persistence)persistence.input.value="temporary";update();applyVmDefaults();}
    if(initial.persistence&&initial.persistence!=="memory")persistence.input.value=initial.persistence;
    if(initial.memory_mib)memory.input.value=String(initial.memory_mib/1024);
    if(initial.cpu_millis)cpu.input.value=String(initial.cpu_millis/1000);
    if(initial.ttl_seconds)setLifetime(initial.ttl_seconds);
    if(initial.network&&catalog.can_network)network.input.value=initial.network;
    if(initial.resolution)size.input.value=initial.resolution;
    if(initial.working_directory)cwd.input.value=initial.working_directory;
    if(initial.workspace_mib&&picked()?.project_disk){
      const v=String(initial.workspace_mib);
      if(![...projectSize.input.options].some(o=>o.value===v))projectSize.input.add(new Option(v+" MiB",v));
      projectSize.input.value=v;
    }else if(initial.workspace_mib)setSpace(memory.input.valueAsNumber*1024,initial.workspace_mib);
    for(const [f,seconds] of [[idle,initial.idle_seconds],[retention,initial.retention_seconds]]){
      if(seconds){
        if(![...f.input.options].some(o=>o.value===String(seconds)))f.input.add(new Option(seconds+" 秒",String(seconds)));
        f.input.value=String(seconds);
      }
    }
    if(initial.allow_hosts?.length)domainsText.input.value=initial.allow_hosts.join(", ");
    if(inherited.length||Object.keys(initial.variables||{}).length)variables.open=true;
    if(initial.presetName){
      details.prepend(group("inline-note",element("strong","来自模板 · "+initial.presetName),
        element("p",initial.startup?"请先检查启动命令。确认创建后才会执行。":"请核对该模板的环境变量与联网方式。")));
      if(initial.startup){advanced.open=true;startup.input.value=initial.startup}
    }
    update();
  }
  env.input.addEventListener("change",()=>{
    if(isWindows(picked())&&selected!=="windows")highlight("windows");
    else if(!isWindows(picked())&&(selected==="windows"||selected==="desktop"&&!picked()?.hibernate))highlight("develop");
    if(!picked()?.hibernate&&persistence.input.value==="memory")persistence.input.value="files";
    if(picked()?.qemu){
      if(!picked().managed)persistence.input.value="temporary";
      desktop.input.checked=true;
      update();
      applyVmDefaults();
      space.input.value="auto";
    }
  });
  form.addEventListener("change",event=>{
    update();
    if([env.input,persistence.input].includes(event.target)){matchDefaults();update();}
  });
  form.addEventListener("input",event=>{if([cpu.input,memory.input,replicas.input].includes(event.target))update()});
  form.addEventListener("invalid",e=>{const f=e.target.closest("details");if(f)f.open=true},true);
  let replay=ctx.key(),last;
  form.onsubmit=async e=>{
    e.preventDefault();
    if(submit.disabled)return;
    error.textContent="";
    try{
      const vm=picked()?.qemu,viewer=vm&&!picked().managed;
      const input=vm?null:project.value();
      const native=!vm&&persistence.input.value==="memory";
      check(!input||!native,"导入开发项目请选「保留项目文件和依赖缓存」。");
      check(!input||!startup.input.value,"导入完成后请在沙箱里设置启动命令，避免在文件到齐前执行。");
      if(input?.kind==="git"){
        check(["ai-coding","vscode"].includes(env.input.value),"Git 导入需要带 Git 的环境，例如 AI 编程或 VS Code。");
        check(network.input.value!=="offline","从 Git 拉取需要联网，请选择默认白名单或使用本地文件夹。");
      }
      if(input||project.kind.value!=="empty")check(persistence.input.value==="files","导入项目需要保留文件。");
      const spec={name:name.input.value.trim(),environment:env.input.value,desktop:desktop.input.checked,
        network:network.input.value,persistence:persistence.input.value,cpu_millis:cpu.input.valueAsNumber*1000,
        memory_mib:memory.input.valueAsNumber*1024,ttl_seconds:Number(ttl.input.value),working_directory:cwd.input.value,
        variables:viewer?{}:variable.value(),connections:vm?{}:services.value(),template_variables:viewer?{}:initial.template_variables||{},labels:metadata.value(),startup:viewer?"":startup.input.value};
      for(const key of Object.keys(spec.connections))check(!Object.hasOwn(spec.variables,key)&&!Object.hasOwn(spec.template_variables,key),"凭据引用不能覆盖已有的普通变量。");
      if(spec.network==="allowlist")spec.allow_hosts=domains(domainsText.input.value);
      if(spec.desktop&&!vm)spec.resolution=size.input.value;
      if(native){spec.idle_seconds=Number(idle.input.value);spec.retention_seconds=Number(retention.input.value)}
      if(!space.label.hidden&&space.input.value!=="auto")spec.workspace_mib=Number(space.input.value);
      if(!projectSize.input.disabled)spec.workspace_mib=Number(projectSize.input.value);
      if(warm.input.checked&&!warm.input.disabled)spec.prefer_warm=true;
      if(attachment){
        const storage=attachment.value(picked(),spec.persistence);
        if(storage){
          check(!storage.inputs.length||!spec.startup,"请在文件分发完成后再执行启动命令。");
          spec.storage=storage;
        }
      }
      if(canKeep(picked())&&spec.persistence==="machine"){
        const value=JSON.stringify(spec);
        if(last&&last!==value)replay=ctx.key();
        last=value;
        submit.disabled=cancel.disabled=true;
        submit.textContent="正在提交…";
        const {submitCopy}=await import("./disks.js");
        await submitCopy(ctx,{action:"prepare",...(targetSpace?{space:targetSpace}:{}),name:spec.name||"Windows-"+replay.slice(0,8),image:picked().version_id,
          ...(spec.network!=="offline"?{network:spec.network,allow_hosts:spec.allow_hosts}:{}),
          cpu_millis:spec.cpu_millis,memory_mib:spec.memory_mib,ttl_seconds:spec.ttl_seconds},replay);
        return;
      }
      const quantity=input?1:replicas.input.valueAsNumber;
      check(quantity===1||Number.isInteger(quantity)&&quantity>1&&quantity<=Number(replicas.input.max),"本次最多可申请 "+replicas.input.max+" 个沙箱。");
      if(quantity>1){
        check(spec.name.length<=57,"批量创建时名称不能超过 57 个字符。");
        if(!await ctx.confirmAction("将按同一配置创建 "+quantity+" 个独立沙箱。每个沙箱都会占用配额。已创建的实例会保留，失败项可单独重试。","批量创建"))return;
      }
      const value=JSON.stringify([spec,quantity]);
      if(last&&last!==value)replay=ctx.key();
      last=value;
      const origin=location.hash;
      const preferred=input?"agent":spec.desktop?"desktop":"terminal";
      const key=replay;
      const execute=async(index=0)=>{
        const body=quantity===1||!spec.name?spec:{...spec,name:spec.name+"-"+(index+1)};
        const launched=await ctx.request("v1/sandboxes/launch",{method:"POST",key:quantity===1?key:key+"-"+index,body,signal:AbortSignal.timeout(vm?735000:410000)});
        check(launched.sandbox_id&&launched.state==="running","已登记沙箱，请到沙箱列表检查启动状态。");
        if(input){
          try{
            const hashes=await syncProject(ctx,launched.sandbox_id,input);
            ctx.notice("正在校验导入文件并保存首个版本…",false,true);
            const current=await sourceState(ctx,launched,"baseline");
            ctx.check(Object.keys(hashes).every(k=>current[k]===hashes[k]),"有文件内容与本地不符，请检查后重新同步。");
            const saved=await ctx.request("v1/sandboxes/"+ctx.uuid(launched.id)+"/lifecycle",{method:"POST",body:{
              action:"save",generation:launched.generation,sandbox_id:launched.sandbox_id},signal:AbortSignal.timeout(320000)});
            ctx.check(saved.sandbox_id===launched.sandbox_id&&saved.id===launched.id,"未能核实导入后的保存结果。");
          }
          catch(err){
            const text=ctx.userMessage(err);
            throw new Error("已创建「"+launched.name+"」，导入未完成。原始文件仍在本机，请进入沙箱检查已上传的内容。"+text);
          }
        }
        return launched;
      };
      const run=async()=>{
        const result=await ctx.operations.run((input?"导入项目到":"创建")+ (spec.name||environmentNames[spec.environment]||spec.environment),execute,
          {open:r=>ctx.go(r.id,preferred),retry:input?null:run});
        if(location.hash===origin&&!document.getElementById("panel").open)ctx.go(result.id,preferred);
        return result;
      };
      submit.disabled=true;cancel.disabled=true;
      await panels.close();
      if(quantity===1)await run();
      else{
        const launchOne=index=>ctx.operations.run("创建「"+(spec.name||environmentNames[spec.environment]||spec.environment)+"-"+(index+1)+"」",
          ()=>execute(index),{open:r=>ctx.go(r.id,preferred),retry:()=>launchOne(index)});
        let next=0,success=0;
        const worker=async()=>{
          while(next<quantity&&!ctx.login.aborted){
            const index=next++;
            try{await launchOne(index);success++}catch{ /* Each failure is inspectable in the operation center. */ }
          }
        };
        await Promise.all([worker(),worker()]);
        if(!ctx.login.aborted){
          await ctx.refreshIfHome();
          ctx.notice("已创建 "+success+" / "+quantity+" 个沙箱。"+(success<quantity?"请在后台操作中核对失败项。":""),success<quantity);
        }
      }
    }catch(err){
      if(err.name==="AbortError")return;
      if(form.isConnected){error.textContent=ctx.userMessage(err);submit.disabled=false;cancel.disabled=false;update()}
      else if(!ctx.login.aborted)await ctx.refreshIfHome();
    }
  };
  const panel=document.getElementById("panel");
  panel.classList.add("launch-dialog");
  panels.open("新建沙箱",form);
  panels.onClose(()=>panel.classList.remove("launch-dialog"));
}
