// File selection reads only a local 512-byte header. No upload occurs before submission.
// Never persist the file handle, bearer or private path.
import {element,group,bytes,date,field,select} from "./ui.js";
import {assignments,loadTasks,taskList} from "./disks.js";
import {finder,matchesEnvironment} from "./choices.js";
import {imageVersionField,suggestImageMetadata,versionText} from "./versions.js";

const api="v1/qemu/images";
const phases={uploading:"等待上传",verifying:"校验中",importing:"导入系统盘",booting:"试启动中",
  review:"待确认",published:"已发布",retired:"已停用",failed:"验证失败",cancelling:"正在清理"};
const operational=new Set(["verifying","importing","booting","cancelling"]);
const sha=async part=>Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",await part.arrayBuffer())),b=>b.toString(16).padStart(2,"0")).join("");
function sourceLabel(image){
  return [image.spec.os==="windows"?"Windows":"Linux",image.spec.format.toUpperCase(),image.spec.firmware.toUpperCase(),
    image.spec.bus==="virtio"?"VirtIO":"SATA",image.spec.managed?"终端和桌面":"仅桌面"].join(" · ");
}

const gib=2**30;
function limits(data){
  const cfg=data.configured_limits;
  if(cfg){
    const lines=[];
    if(Number.isSafeInteger(data.local_budget_bytes))lines.push("按可用空间分配 · 当前可用 "+bytes(data.local_budget_bytes)+"（已扣除预留和待处理任务）");
    if(cfg.upload_gib!=null)lines.push("单文件上限 "+bytes(data.max_bytes));
    if(cfg.disk_gib!=null)lines.push("虚拟磁盘上限 "+bytes(data.max_disk_bytes));
    if(cfg.staging_gib!=null)lines.push("剩余暂存空间 "+bytes(data.remaining_staging_bytes));
    return lines.join(" · ")||"上传前将核对存储容量。";
  }
  return "单文件上限 "+bytes(data.max_bytes)+" · 虚拟磁盘上限 "+bytes(data.max_disk_bytes??data.max_bytes)
    +(Number.isSafeInteger(data.remaining_staging_bytes)?" · 剩余上传空间 "+bytes(data.remaining_staging_bytes):"");
}

// Refuse impossible imports before reserving space or sending a large first part.
// The controller validates the same limits again on upload and before CDI conversion.
async function inspectDisk(file,state,original,check){
  check(file&&file.size>=512,"请选择完整的 QCOW2 或 RAW 系统盘。");
  check(Number.isSafeInteger(state.max_bytes)&&state.max_bytes>=512,"服务端上传限额无效。");
  check(file.size<=state.max_bytes,"文件大小 "+bytes(file.size)+"，超过单文件上限 "+bytes(state.max_bytes)+"。");
  const h=new DataView(await file.slice(0,512).arrayBuffer());
  const qcow=h.getUint32(0)===0x514649fb;
  const format=qcow?"qcow2":"raw";
  check(qcow||!file.name.toLowerCase().endsWith(".qcow2"),"文件内容与 QCOW2 格式不符。");
  if(qcow){
    const version=h.getUint32(4);
    check([2,3].includes(version)&&h.getUint32(20)>=9&&h.getUint32(20)<=21,"无法识别 QCOW2 版本或块大小。");
    check(h.getBigUint64(8)===0n&&h.getUint32(16)===0,"请先将依赖其他磁盘的差分镜像导出为独立系统盘。");
    check(h.getUint32(32)===0,"不支持加密的 QCOW2 镜像。");
    check(h.getUint32(60)===0&&h.getBigUint64(64)===0n,"请移除内部快照，或将需要的版本导出为独立系统盘。");
    check(version===2||h.getBigUint64(72)===0n,"镜像包含不支持的特性或需要修复。请先离线检查。");
  }else check(![0x4b444d56,0x76686478,0x636f6e65,0x3c3c3c20].includes(h.getUint32(0)),"请将虚拟磁盘转换为独立的 QCOW2 或 RAW 文件。");
  const capacity=qcow?Number(h.getBigUint64(24)):file.size;
  const maxDisk=state.max_disk_bytes??state.max_bytes;
  check(Number.isSafeInteger(capacity)&&capacity>=512&&capacity%512===0,"磁盘容量无效，请检查文件是否完整。");
  check(capacity<=maxDisk,"虚拟磁盘容量 "+bytes(capacity)+"，超过上限 "+bytes(maxDisk)+"。压缩文件不能缩小虚拟磁盘容量。");
  if(original){
    check(file.size===original.spec.bytes&&format===original.spec.format&&(!original.virtual_bytes||capacity===original.virtual_bytes),
      "文件大小、格式或容量已变化，请选择原来的系统盘。");
  }else{
    if(Number.isSafeInteger(state.remaining_staging_bytes))check(file.size<=state.remaining_staging_bytes,"上传空间不足。请先完成或取消其他导入。");
    const required=2*file.size+Math.ceil(capacity/gib)*gib;
    if(Number.isSafeInteger(state.local_budget_bytes))check(Number.isSafeInteger(required)&&required<=state.local_budget_bytes,
      "节点空间不足。上传分片、转换临时文件和展开后的系统盘合计需要 "+bytes(required)+"，当前可用 "+bytes(state.local_budget_bytes)+"。");
  }
  return {format,capacity};
}

function upload(ctx,state,original){
  const {check,button,request,openPanel}=ctx;
  const file=field("系统盘文件","","file",{accept:".qcow2,.raw,.img"});
  const name=field("模板名称",original?.spec.name||"","text",{maxLength:60,placeholder:"例如 Windows 11 开发环境"});
  const version=imageVersionField({value:original?.image_version||""});
  const suggest=suggestImageMetadata(name.input,version.input);
  const os=select("操作系统",[["windows","Windows"],["linux","Linux"]]);
  if(state.windows_profile==="unavailable"&&!original){
    os.input.querySelector('[value="windows"]').disabled=true;
    os.input.value="linux";
  }
  const firmware=select("启动方式",[["uefi","UEFI"],["bios","传统 BIOS"]]);
  const bus=select("磁盘接口",[["sata","SATA"],["virtio","VirtIO（已安装驱动）"]]);
  const agent=select("可用功能",[["console","仅桌面"],["managed","终端和桌面（已安装 Guest Agent）"]]);
  const digest=field("预期 SHA-256（可选）","","text",{required:false,pattern:"[a-fA-F0-9]{64}",maxLength:64});
  const fields=group("wb-fields",name.label,version.label,os.label,firmware.label,bus.label,agent.label,digest.label);
  const status=element("p","请选择已正常关机、无外部依赖的完整系统盘。");
  status.setAttribute("role","status");
  const native=element("progress");
  native.setAttribute("aria-label","已确认的镜像数据");native.hidden=true;
  const problem=element("p","","error");problem.setAttribute("role","alert");
  const outcome=element("p");outcome.setAttribute("role","status");
  const fieldset=element("fieldset");fieldset.append(element("legend","系统盘与镜像版本"),file.label,fields);
  const update=()=>{
    const windows=os.input.value==="windows";
    agent.input.disabled=!windows;
    if(!windows)agent.input.value="console";
  };
  os.input.onchange=update;update();
  if(original){
    fields.hidden=true;
    for(const control of fields.querySelectorAll("input,select"))control.disabled=true;
    status.textContent=sourceLabel(original)+" · "+versionText(original)+"。选择原文件后，先逐块核对已上传的数据。";
  }
  let record=original, pending=null, stop;
  let selection=0;
  file.input.onchange=async()=>{
    const rev=++selection,selected=file.input.files[0];
    problem.textContent=outcome.textContent="";
    native.hidden=true;submit.disabled=true;
    if(!record)suggest(selected?.name);
    if(!selected){status.textContent="请选择完整的系统盘。";return}
    if(!record)pending=null;
    status.textContent="正在本机检查磁盘信息…";
    try{
      const d=await inspectDisk(selected,state,record,check);
      if(rev!==selection||!form.isConnected)return;
      status.textContent=d.format.toUpperCase()+" · 文件 "+bytes(selected.size)+" · 虚拟磁盘 "+bytes(d.capacity)
        +(!record&&Number.isSafeInteger(state.local_budget_bytes)?" · 导入需预留 "+bytes(selected.size*2+Math.ceil(d.capacity/gib)*gib):"")
        +(record?" · 将逐块核对已上传的数据。":" · 请核对原虚拟机的启动方式和磁盘接口。");
      submit.disabled=false;
    }catch(e){
      if(rev!==selection||!form.isConnected)return;
      status.textContent="本机检查未通过，未上传文件。";
      problem.textContent=e.message;
    }
  };
  const submit=element("button",original?"继续上传":"上传并验证","primary");
  submit.type="submit";submit.disabled=true;
  const pause=button("暂停上传",()=>stop?.abort());
  pause.hidden=true;
  const cancel=button("返回",()=>ctx.panels.back());
  const form=element("form","","wb-stack qemu-upload");form.method="post";
  form.append(element("small",limits(state)),fieldset,element("small","支持 QCOW2、RAW。仅桌面不开放命令和文件访问。验证完成后还需管理员确认发布。"),
    status,native,problem,outcome,group("form-actions",cancel,pause,submit));
  openPanel(original?"继续上传 · "+original.spec.name:"导入 QEMU 系统盘",form);
  const current=ctx.panels.guard();
  form.onsubmit=async event=>{
    event.preventDefault();if(submit.disabled)return;
    stop=new AbortController();
    const {signal}=stop;
    const opts=()=>({signal:AbortSignal.any([signal,AbortSignal.timeout(180000)])});
    problem.textContent=outcome.textContent="";
    fieldset.disabled=submit.disabled=true;cancel.hidden=true;pause.hidden=false;
    submit.setAttribute("aria-busy","true");submit.textContent="正在处理…";
    try{
      const selected=file.input.files[0];
      const {format}=await inspectDisk(selected,state,record,check);
      signal.throwIfAborted();if(!current())return;
      check(Number.isSafeInteger(state.part_bytes)&&state.part_bytes>0&&state.part_bytes<=16*1024*1024,"服务端分片配置无效。");
      const spec=record?.spec||{name:name.input.value.trim(),os:os.input.value,firmware:firmware.input.value,bus:bus.input.value,
        managed:agent.input.value==="managed",format,bytes:selected.size,sha256:digest.input.value.trim().toLowerCase()||null};
      check(spec.bytes===selected.size&&format===spec.format,"请重新选择同一份系统盘。");
      if(!pending)pending=record?.id||ctx.key();
      const url=api+"/"+ctx.uuid(pending);
      const label=record?record.image_version:version.input.value;
      record=await request(url,{method:"PUT",body:label?{...spec,image_version:label}:spec,...opts()});
      check((record.image_version||"")===(label||""),"镜像版本不一致，请刷新后重新核对。");
      for(const control of fields.querySelectorAll("input,select"))control.disabled=true;
      check(record.id===pending&&record.phase==="uploading"&&record.received<=selected.size,"上传状态已变化，请返回镜像管理核实。");
      native.max=selected.size;native.value=record.received;native.hidden=false;
      const start=performance.now(),previous=record.received;
      for(let off=0,index=0;off<selected.size;off+=state.part_bytes,index++){
        signal.throwIfAborted();if(!current())return;
        const part=selected.slice(off,off+state.part_bytes);
        const hash=await sha(part);
        signal.throwIfAborted();if(!current())return;
        const path=url+"/parts/"+index;
        if(off<record.received){
          status.textContent="正在核对已有分片 "+(index+1);
          const old=await request(path,opts());
          check(old.sha256===hash&&old.bytes===part.size,"文件前半部分已变化。请换回原文件，或另建导入。");
          continue;
        }
        check(off===record.received,"上传进度发生变化，请重新核对。");
        status.textContent="正在上传第 "+(index+1)+" 块 · "+bytes(off)+" / "+bytes(selected.size);
        const next=await request(path,{method:"PUT",body:part,partHash:hash,...opts()});
        check(next.id===pending&&next.received===off+part.size,"服务未确认完整分片，请重新连接。");
        record=next;native.value=record.received;
        const speed=(native.value-previous)*1000/Math.max(1,performance.now()-start);
        status.textContent=bytes(native.value)+" / "+bytes(native.max)+" · "+bytes(speed)+"/秒 · 约剩 "+Math.ceil((native.max-native.value)/speed)+" 秒";
      }
      if(!current())return;
      const verified=await request(url+"/verify",{method:"POST",body:{},...opts()});
      check(verified.id===pending&&operational.has(verified.phase),"请返回镜像管理核实校验状态。");
      outcome.textContent="上传完成，后台正在验证镜像。";
      await ctx.panels.back();await ctx.refresh();ctx.notice("已提交镜像验证，可在镜像管理查看进度。");
    }catch(e){
      if(!current())return;
      if(signal.aborted)outcome.textContent="上传已暂停。服务器保留已确认的分片。";
      else problem.textContent=e.message+" 可以选取原文件继续上传。";
    }finally{
      fieldset.disabled=submit.disabled=false;pause.hidden=true;cancel.hidden=false;
      submit.removeAttribute("aria-busy");submit.textContent=record?"继续上传":"重试";
    }
  };
}

function labelVersion(ctx,image,url){
  const version=imageVersionField({required:true});
  const form=ctx.form([element("strong",image.spec.name),element("small","请对照来源文件核实版本号。补录后不可改写，不改变系统盘内容和使用权限。"),
    group("image-meta",element("small","SHA-256"),element("code",image.sha256)),version],"保存版本号",async()=>{
    const value=version.input.value;
    let result;
    try{
      result=await ctx.request(url+"/version",{method:"PUT",body:{sha256:image.sha256,image_version:value}});
    }catch(e){
      if(e.status===409)throw new Error("版本号或系统盘已变化，请刷新镜像管理。");
      throw e;
    }
    ctx.check(result.id===image.id&&result.image_version===value&&result.sha256===image.sha256,"未确认镜像版本，请刷新核对。");
    await ctx.panels.close();
    await ctx.refresh();
    ctx.notice("已补录镜像版本 "+value);
  });
  ctx.openPanel("补录镜像版本",form);
}

const netNames={offline:"离线",allowlist:"默认白名单",public:"开放公网（受控代理）"};
function editBootDefaults(ctx,image,url,previous,web,networkDefault){
  const cpu=field("CPU 核数",String((previous?.cpu_millis??2000)/1000),"number",{min:1,step:1,name:"cores"});
  const ram=field("内存（GiB）",String((previous?.memory_mib??4096)/1024),"number",{min:0.25,step:0.25,name:"memory_gib"});
  const help=element("small","仅影响从此版本新建的桌面和工作盘。请选择实测能进入系统的规格，申请时仍可手动调整。");
  help.id="boot-help-"+image.id;
  for(const entry of [cpu,ram]){
    entry.input.id="boot-"+entry.input.name+"-"+image.id;
    entry.label.htmlFor=entry.input.id;
    entry.input.setAttribute("aria-describedby",help.id);
  }
  const fields=[element("strong",image.spec.name+" · "+versionText(image)),help,cpu,ram];
  const network=select("默认联网方式",Object.entries(netNames));
  if(web){
    const hint=element("small","预填到使用此版本的控制台申请表中。用户仍可修改，未获联网权限时只能离线。已有实例不受影响。");
    network.input.value=networkDefault;
    network.input.id="boot-web-"+image.id;
    network.label.htmlFor=network.input.id;
    hint.id=network.input.id+"-help";
    network.input.setAttribute("aria-describedby",hint.id);
    fields.push(network,hint);
  }
  const reset=element("input");
  if(previous||networkDefault!=="offline"){
    reset.type="checkbox";reset.name="reset";reset.id="boot-reset-"+image.id;
    const label=element("label");label.htmlFor=reset.id;
    label.append(reset," 恢复系统默认规格");
    reset.addEventListener("change",()=>{cpu.input.disabled=ram.input.disabled=network.input.disabled=reset.checked;});
    fields.push(label);
  }
  const form=ctx.form(fields,"保存启动规格",async()=>{
    const mode=reset.checked?"offline":network.input.value;
    if(web&&mode==="public"&&mode!==networkDefault&&
      !await ctx.confirmAction("以后在控制台选择此版本时，会为有权限的用户预选开放公网。请先核实镜像内的账号和数据。","设为默认联网方式"))return;
    const onlyNetwork=web&&mode!==networkDefault&&!previous&&cpu.input.valueAsNumber===2&&ram.input.valueAsNumber===4;
    const next=reset.checked||onlyNetwork?null:{cpu_millis:cpu.input.valueAsNumber*1000,memory_mib:ram.input.valueAsNumber*1024};
    let saved;
    try{
      saved=await ctx.request(url+"/boot-defaults",{method:"PUT",body:{sha256:image.sha256,previous,boot_defaults:next,
        ...(web?{network_change:{previous:networkDefault,next:mode}}:{})}});
    }catch(e){
      if(e.status===409)throw new Error("镜像或启动规格已变化，请刷新后重试。");
      if(e.status===400||e.status===422)throw new Error("请检查 CPU 核数和内存，内存应按 0.25 GiB 递增。");
      throw e;
    }
    ctx.check(saved.id===image.id&&saved.sha256===image.sha256&&(!web||saved.network_default===mode)&&(next?
      saved.boot_defaults?.cpu_millis===next.cpu_millis&&saved.boot_defaults?.memory_mib===next.memory_mib:
      saved.boot_defaults===null),"未确认启动规格，请刷新核对。");
    await ctx.panels.close();
    await ctx.refresh();
    ctx.notice(reset.checked?"已恢复系统默认规格":"已保存此版本的启动规格");
  });
  ctx.openPanel("设置启动规格",form);
}

export async function imageManager(ctx){
  const {button,request,refresh,notice,confirmAction,uuid}=ctx;
  const wrap=group("box wb-stack qemu-images");
  const title=element("h2","QEMU 系统镜像");
  const guide=element("details","","agent-advanced");
  guide.append(element("summary","如何准备系统盘"),element("p","先关闭虚拟机，准备单个独立的 QCOW2 或 RAW 系统盘。在本机运行以下命令可以离线检查，文件不会上传。"),
    element("code","goldenhoop qemu inspect system.qcow2"));
  try{
    const res=await fetch(new URL("console/clients/manifest.json",ctx.root),{credentials:"omit",cache:"no-store",referrerPolicy:"no-referrer",redirect:"error",signal:AbortSignal.timeout(4500)});
    if(res.ok){
      const digest=(await res.json())["windows-guest-x86_64"]?.sha256;
      if(/^[a-f0-9]{64}$/.test(digest||"")){
        const guest=element("a","下载 Windows 客体服务","skill-link");
        guest.href=new URL("console/clients/windows-guest-x86_64",ctx.root).href;
        guest.download="goldenhoop-agent.exe";
        guide.append(element("p","只有需要命令和文件功能的 Windows 虚拟机才需要这个服务。请核对摘要，仅在虚拟机内配置。"),
          group("actions",guest,ctx.copyButton("复制服务摘要",digest)));
      }
    }
  }catch{
    guide.append(element("small","当前无法检查客体服务下载。"));
  }
  if(ctx.health.qemu!==1){
    wrap.append(title,element("p","尚未接入 QEMU。管理员配置 KubeVirt、CDI 和专用存储后，可导入自己的系统盘。"),guide);
    return wrap;
  }
  const data=await request(api);
  const create=button("导入系统盘",()=>upload(ctx,data),"primary");
  create.disabled=!!data.problem||!data.upload_enabled;
  const grouped=!!ctx.flow?.teams;
  const bulk=grouped?button("分配镜像到项目",()=>ctx.flow.teams.images.link(),"team-share"):null;
  wrap.append(group("section-title",title,group("actions",bulk,create)),
    element("small",limits(data)),
    element("small",data.problem?"暂不可导入 · "+data.problem:"支持 QCOW2 和 RAW。每次导入生成独立版本。完成试用和检查后，可按项目分配。"));
  const profile={optimized:"Windows 加速已就绪 · 将使用兼容节点的虚拟时钟和中断优化。",
    standard:"Windows 使用标准虚拟硬件。",
    unavailable:"没有节点满足 Windows 加速要求，暂时只能导入 Linux 系统盘。"}[data.windows_profile];
  if(profile)wrap.append(element("small",profile));
  wrap.append(guide);
  const storage=element("details",null,"wb-fold");
  storage.append(element("summary",data.disk_tasks?"系统盘复制已配置":"如何启用工作盘和个人快照"),
    group("wb-stack",element("small","需要专用 KubeVirt 命名空间、可写的登记卷和文件系统类型的持久卷。"),
      element("small",data.disk_tasks?"复制任务使用已固定的镜像，通过 Kubernetes 调度。请在任务中心核对实际运行节点和结果。":"请管理员在共享部署的 Helm 配置中启用 shared.diskCopy，设置命名空间、服务账号和安装 ID，并核对准入规则及网络策略。"),
      element("small","工作盘和快照会额外占用磁盘空间。只有管理员或获准创建快照的成员才能创建独立工作盘。")));
  wrap.append(storage);
  const tasks=data.disk_tasks?await loadTasks(ctx):[];
  const progress=taskList(ctx,tasks,"images");
  if(progress)wrap.append(progress);
  if(!data.items.length)wrap.append(element("p","还没有系统镜像。准备一份完整的 QEMU 系统盘即可开始。"));
  const search=finder("搜索平台镜像","系统、版本、项目或镜像 ID");
  const scope=select("可见范围",[["all","全部范围"],["limited","已分配项目"],["trial","仅管理员"],["public","全站可用"],["inactive","已停用"]]);
  const filtered=[],feedback=element("small");feedback.setAttribute("role","status");
  const draw=()=>{
    let n=0;
    for(const [entry,im,refs,members] of filtered){
      const ok=({all:true,limited:refs.length>0,trial:im.admin_only&&!refs.length&&!members,public:im.phase==="published",inactive:im.phase==="retired"})[scope.input.value];
      entry.hidden=!ok||!matchesEnvironment(search.input.value,im.spec.name,im.image_version,im.id,...refs.map(v=>v.name));
      if(!entry.hidden)n++;
    }
    feedback.textContent="显示 "+n+" / "+filtered.length+" 个版本";
  };
  if(grouped&&data.items.length){
    search.input.oninput=scope.input.onchange=draw;
    wrap.append(group("sandbox-toolbar platform-filters",search.label,scope.label,feedback));
  }
  const launch=async config=>{
    if(ctx.flow?.teamId()){
      if(!await confirmAction("平台试用在管理员的个人空间进行，当前项目的授权和默认规格不变。","在个人空间试用"))return;
      await ctx.flow.switchSpace(ctx.flow.home.personal,"images");
    }
    return ctx.launch("develop",config);
  };
  for(const im of data.items){
    const url=api+"/"+uuid(im.id);
    const actions=group("actions");
    const pending=operational.has(im.phase);
    if(pending)wrap.dataset.live="true";
    const members=data.assigned_users?.[im.id]||0;
    const refs=data.projects?.[im.id]||[];
    const version=tasks.find(j=>j.action==="save_version"&&j.result_id===im.id&&j.phase==="ready");
    const state=element("span",im.admin_only&&ctx.flow?.teams?(refs.length?refs.length+" 个项目":members?"个人授权":"仅管理员"):im.admin_only?(members?"已指定 "+members+" 人":"仅管理员"):phases[im.phase]||"待核实","badge "+(pending?"waiting in-progress":im.phase==="published"?"good":im.phase==="failed"?"bad":"waiting"));
    const text=group("wb-stack",group("actions",element("strong",im.spec.name),state),
      group("image-meta",element("strong",versionText(im)),element("small","镜像 ID "+im.id.slice(0,8))),
      element("small",sourceLabel(im)+" · "+date(im.created_at)),
      element("small","已接收 "+bytes(im.received)+" / "+bytes(im.spec.bytes)+(im.virtual_bytes?" · 虚拟容量 "+bytes(im.virtual_bytes):"")));
    if(version){
      const parent=data.items.find(t=>t.id===version.image);
      text.append(element("small","从配置草稿保存 · 来源 "+(parent?.image_version||"版本未标注")+" · ID "+version.image.slice(0,8)));
    }
    if(!im.image_version&&im.sha256&&["review","published","retired"].includes(im.phase)){
      actions.append(button("补录版本号",()=>labelVersion(ctx,im,url)));
    }
    if(im.phase==="uploading"){
      const meter=element("progress");
      meter.setAttribute("aria-label",im.spec.name+" 已确认的上传进度");
      meter.max=im.spec.bytes;meter.value=im.received;text.append(meter);
    }
    if(im.phase==="booting")text.append(element("small",im.spec.managed?"等待系统启动和客体服务响应。":"等待虚拟机运行并验证显示连接。"));
    if(im.phase==="review"&&!im.admin_only)text.append(element("small",im.spec.managed?"客体服务已响应。请另行核对登录和所需应用。":"显示通道已验证，系统启动和登录仍需在桌面中确认。"));
    if(im.detail)text.append(element("small",im.detail,"error"));
    if(im.sha256)text.append(group("actions",element("code","SHA-256 "+im.sha256.slice(0,16)+"…"),ctx.copyButton("复制摘要",im.sha256)));
    async function op(action,question,label,message){
      if(question&&!await confirmAction(question,label))return;
      const value=action==="cancel"?await ctx.remove(url):await ctx.post(url+"/"+action,{sha256:im.sha256,...(action==="publish"?{confirmed_clean_sha256:im.sha256}:{})});
      ctx.check(value.id===im.id,"镜像身份不匹配，请刷新。");
      await refresh();notice(message);
    }
    if(im.phase==="uploading")actions.append(button("继续上传",()=>upload(ctx,data,im)));
    if(im.phase==="failed")actions.append(button("重试验证",()=>op("verify",null,null,"已重新提交校验")));
    if(["review","retired"].includes(im.phase)&&!im.spec.managed&&!im.admin_only)
      actions.append(button("仅管理员试用",()=>op("admin-review","允许管理员创建临时桌面。默认离线，申请时可查看可用的联网方式。其他成员和 API 密钥均不可使用，原始上传分片将释放。","开启试用","已开启管理员试用"),"primary"));
    if(["review","retired"].includes(im.phase)&&!im.admin_only&&!version)
      actions.append(button("向全部成员发布",()=>op("publish","所有有创建权限的成员均可使用。若只授权给部分用户，请先选择「仅管理员试用」。请确认已清除个人数据、密钥和自动登录信息，且已处理机器身份。","确认全部发布","模板已发布")));
    if(im.phase==="retired"){
      actions.append(button("删除已停用版本",()=>op("purge","永久删除「"+im.spec.name+"」及其系统盘？请先删除依赖此版本的工作盘和个人快照。此操作不可撤销。","永久删除此版本","已删除停用版本"),"danger"));
    }
    if(im.phase==="published"||im.admin_only){
      const boot=data.boot_defaults?.[im.id]??null;
      const networkDefault=data.network_defaults?.[im.id]??"offline";
      const web=!im.spec.managed&&data.desktop_web===true;
      const bootText=boot?"默认启动 · "+boot.cpu_millis/1000+" 核 · "+boot.memory_mib/1024+" GiB":"使用系统默认规格";
      text.append(group("image-meta",element("small",bootText+(web?" · "+netNames[networkDefault]:"")),
        button("设置启动规格",()=>editBootDefaults(ctx,im,url,boot,web,networkDefault))));
      if(im.admin_only) {
        const canSave=data.disk_tasks&&im.spec.os==="windows";
        text.append(element("small",canSave?"试用不保留更改。要预装软件，请创建配置草稿，关机后保存为新版本。":"临时试用不保留更改。请检查系统内容和授权后再向指定用户发布。"));
        if(canSave)actions.append(button("创建配置草稿",()=>launch({environment:"qemu-"+im.id.replaceAll("-",""),desktop:true,persistence:"machine",name:im.spec.name.slice(0,37)+" · 配置草稿 "+ctx.key().slice(0,5)}),"primary"));
        if(ctx.flow?.teams&&im.spec.os==="windows")actions.append(button("分配给项目",()=>ctx.flow.teams.images.link(null,im.id),"team-share"));
        actions.append(button(ctx.flow?.teams?"个人授权"+(members?" · "+members+" 人":""):members?"管理用户权限":"发布给指定用户",()=>assignments(ctx,im,canSave)));
      }
      const count=data.private_layers?.[im.id];
      text.append(element("small","临时实例共用一份只读基础盘，分别保存改动。"+(Number.isSafeInteger(count)?"当前有 "+count+" 个独立写入层。":"")));
      actions.append(button(im.admin_only?"创建试用桌面":"创建沙箱",()=>launch({environment:"qemu-"+im.id.replaceAll("-",""),desktop:true})));
      if(!members&&!refs.length)actions.append(button("停用",()=>op("retire","停用后仍保留磁盘，暂停从此版本创建或重新启动沙箱。","确认停用","已停止新分配")));
    }else if(!pending&&im.phase!=="retired"&&im.phase!=="cancelling"){
      actions.append(button("取消导入",()=>op("cancel","删除此次导入的分片和未发布的磁盘？","确认删除","导入记录已清理"),"danger"));
    }
    if(grouped){
      const info=element("details",null,"platform-image-meta");
      info.append(element("summary","启动规格与镜像详情"),group("wb-stack",...[...text.childNodes].slice(2)));
      const projects=group("actions");
      for(const ref of refs)projects.append(ref.state==="active"
        ?button(ref.name,async()=>{const t=await ctx.flow.teams.load(ref.id);ctx.flow.teams.images.grant(t,t.images.filter(v=>v.id===im.id))},"team-share")
        :element("small",ref.name+(ref.state==="archived"?" · 归档":" · 回收站")));
      if(refs.length)text.append(projects);
      text.append(info);
    }
    const entry=group("row qemu-image",text,actions);
    if(grouped)filtered.push([entry,im,refs,members]);
    wrap.append(entry);
  }
  if(grouped)draw();
  return wrap;
}
