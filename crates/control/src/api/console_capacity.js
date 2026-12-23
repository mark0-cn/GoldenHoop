// Resource policy editor for one authenticated installation. Keep ceilings
// per scope and never turn a blank field into a zero during a round trip.
import {element,group,select,bytes,short,date} from "./ui.js";
import {imageCaption} from "./versions.js";

const endpoint="v1/resource-policy";
const groups=[
  ["计算资源",[
    ["sandboxes","运行实例","个"],["cpu_millis","CPU","核",1000],["memory_mib","内存","GiB",1024],
    ["pids","进程和线程","个"],["workspace_mib","单个工作目录","GiB",1024],["ttl_seconds","单次运行时长","秒",1,86400]
  ]],
  ["项目和版本",[
    ["workspaces","保留的工作区","个"],["archive_mib","项目归档总量","GiB",1024],["revision_mib","单个压缩版本","MiB",1,256],
    ["versions","每个项目或配置的历史版本","版",1,128],["checkpoints","沙箱快照和休眠点","份"],
    ["artifacts","保留的制品","个"],["presets","配置模板","个"],["connections","服务连接","个",1,null,"account"],
    ["native_templates","全站原生模板","个",1,null,"global"],["native_versions","未回收的原生版本","个",1,null,"global"]
  ]],
  ["Windows 系统盘",[
    ["working_disks","工作盘","块"],["snapshots","个人快照","份"],["disk_mib","磁盘虚拟容量合计","GiB",1024],
    ["copies","同时复制","项"],["recipients","每个镜像的授权人数","人",1,null,"operator"]
  ]],
  ["任务和连接",[
    ["executions","同时执行的命令","条"],["jobs","活动作业","个"],["viewers","桌面连接","路"],
    ["transfers","同时传输的文件","个"],["previews","有效预览链接","条"],
    ["contexts","代码上下文","个"],["code_runs","执行中的代码任务","项"]
  ]],
  ["批量创建和预热",[
    ["batch","单批申请","个",1,256,"operator"],["warm_pools","活动预热池","个",1,null,"operator"],["warm_idle","每池空闲目标","个",1,128,"operator"]
  ]]
];
const policyValue=(scope,key)=>scope?.[key];
const number=v=>new Intl.NumberFormat("zh-CN",{maximumFractionDigits:3}).format(v);
const split=(n,unit,scale=1)=>n==null?"按可用资源":number(n/scale)+" "+unit;
const names={base:"基础命令环境",desktop:"可休眠桌面",python:"Python",nodejs:"Node.js",rust:"Rust",office:"办公文档",browser:"浏览器自动化",vscode:"VS Code","ai-coding":"AI 编程","data-analysis":"数据分析"};
function usage(doc,kind,id){
  const raw=kind==="global"?doc.reserved:kind==="users"?doc.account_usage?.[id]:doc.template_usage?.[id];
  const file=kind==="global"?doc.projects:kind==="users"?doc.account_projects?.[id]:doc.template_projects?.[id];
  const disk=kind==="global"?doc.disks?.global:doc.disks?.[kind]?.[id];
  return {...raw,workspaces:file?.workspaces||0,archive_mib:Math.ceil((file?.archive_bytes||0)/1048576),...disk};
}

export function estimateCards(catalog,nodes){
  const rows=catalog?.environments||[];
  const chosen=rows.find(x=>x.name==="python")||rows.find(x=>!x.qemu);
  const windows=rows.filter(x=>x.qemu&&x.os==="windows");
  const block=group("capacity-estimates");
  const desktop=nodes?.items?.map(n=>n.metrics?.desktop_available).filter(Number.isFinite);
  function add(title,info,maximum,detail){
    if(!info)return;
    const d=info.defaults||{};
    const count=Number.isFinite(info.default_slots)?Math.min(info.default_slots,maximum??Infinity):null;
    const card=group("box estimate-card",group("row",element("strong",title),element("span",count==null||!info.fresh?"待核实":count+" 台","estimate-number")),
      element("small",split(d.cpu_millis,"核",1000)+" · "+split(d.memory_mib,"GiB",1024)+(detail?" · "+detail:"")));
    block.append(card);
  }
  if(chosen)add(names[chosen.name]||chosen.name,chosen.capacity);
  if(rows.some(r=>r.hibernate)){
    add("可休眠桌面",catalog.desktop_capacity,desktop?.length?desktop.reduce((sum,n)=>sum+n,0):undefined,
      desktop?.length?"已核对桌面节点":"节点上限待核对");
  }
  for(const vm of windows)add(vm.title||"Windows 桌面",vm.capacity,undefined,vm.disk_capacity?"还可准备 "+vm.disk_capacity.working_disks+" 块工作盘":"临时桌面");
  if(!block.childElementCount)return null;
  return group("wb-stack",group("section-title",element("h2","按默认规格还能启动"),element("small","每项单独估算，共用同一份资源。")),block);
}

export async function manageResources(ctx){
  const {request,openPanel,button,panels,confirmAction,complete}=ctx;
  const guard=panels.guard();
  let doc=await request(endpoint);
  if(!guard())return;
  if(doc.installation_id!==ctx.installation||!doc.policy)throw new Error("安装实例已变化，请重新登录。");
  const source=structuredClone(doc.policy);
  const draft=structuredClone(source);
  const scope=select("设置范围",[["global","全局"],["users","指定用户"],["templates","指定模板"]]);
  const target=select("选择对象",[]);
  const summary=group("policy-source");
  const fields=group("policy-groups");
  const guidance=element("p",null,"policy-note");
  const changes=element("small");
  changes.setAttribute("role","status");
  const action=group("row");
  const invalid=new Map();
  let focus="global",id="";
  const bag=()=>focus==="global"?draft.global:(draft[focus][id]??={});
  const compact=()=>{
    const p=structuredClone(draft);
    for(const k of ["users","templates"])for(const [i,rules] of Object.entries(p[k]))if(!Object.keys(rules).length)delete p[k][i];
    return p;
  };
  const setCount=()=>{
    const p=compact();
    let total=0;
    function diff(a={},b={}){for(const key of new Set([...Object.keys(a),...Object.keys(b)]))if(a[key]!==b[key])total++}
    diff(source.global,p.global);
    for(const k of ["users","templates"])for(const v of new Set([...Object.keys(source[k]),...Object.keys(p[k])]))diff(source[k][v],p[k][v]);
    changes.textContent=total?"有 "+total+" 项待保存 · 切换范围不会丢失修改":"未修改";
    return total;
  };
  const fresh=doc.fresh&&doc.observation;
  const observed=doc.observation;
  summary.append(group("row",element("strong",fresh?"自动计算已启用":"暂时无法核实节点余量"),
    element("small",observed?date(observed.sampled_at*1000):"尚无节点样本")),
    element("small",fresh?observed.nodes+" 个可调度节点 · 计算预算 "+split(doc.automatic.cpu_millis,"核",1000)+" / "+split(doc.automatic.memory_mib,"GiB",1024)+
      (observed.storage_known?" · 可用存储 "+split(observed.free_mib,"GiB",1024):" · 存储余量未知"):"没有可靠样本时保留已有实例。请先到集群与节点检查采集状态。"));
  if(observed?.storage){
    const disk=observed.storage;
    summary.append(element("small","数据库申请 "+split(disk.postgres_mib,"GiB",1024)+" · 数据库实际占用 "+split(observed.database_mib,"GiB",1024)+" · 对象存储申请 "+split(disk.object_mib,"GiB",1024)),
      element("small",disk.shared_local_path?"这些卷共用节点文件系统。申请量用于调度，实际还可写入的容量随磁盘余量变化。":"归档和制品预算已预留数据库日志与存储维护空间。"));
  }
  function render(){
    fields.replaceChildren();action.replaceChildren();invalid.clear();
    const data=bag();
    const live=usage(doc,focus,id);
    guidance.textContent="留空"+(focus==="global"?"使用自动值":"继承全局上限")+"，填 0 暂停新增。用户和模板限制同时生效，以较小的剩余额度为准。降低上限不会停止现有实例。";
    for(const [label,items] of groups){
      const section=element("details",null,"policy-section");
      const grid=group("policy-grid");
      const title=element("summary",label);section.append(title,grid);
      let modified=0;
      for(const [key,name,unit,scale=1,max=4294967295,restriction] of items){
        if((restriction==="global"&&focus!=="global")||(restriction==="operator"&&focus==="users")||(restriction==="account"&&focus==="templates"))continue;
        if(focus==="templates"&&label==="Windows 系统盘"&&!id.startsWith("qemu-"))continue;
        if(key==="workspace_mib"&&focus==="templates"&&(id==="desktop"||id.startsWith("qemu-")))continue;
        if(data[key]!=null)modified++;
        const inherited=[doc.automatic[key],focus!=="global"?policyValue(draft.global,key):undefined].filter(Number.isFinite);
        const base=inherited.length?Math.min(...inherited):null;
        const f=element("div",null,"policy-field"),cap=element("label",name+"（"+unit+"）"),hint=element("small"),error=element("small",null,"policy-field-error");
        const input=element("input");input.id="limit-"+key;cap.htmlFor=input.id;hint.id=input.id+"-help";error.id=input.id+"-error";
        Object.assign(input,{type:"number",name:key,min:"0",max:String((max??4294967295)/scale),step:scale===1?"1":"any",placeholder:base==null?"自动":String(Number((base/scale).toFixed(3)))});
        input.setAttribute("aria-describedby",hint.id+" "+error.id);
        error.setAttribute("aria-live","polite");
        input.value=data[key]==null?"":String(data[key]/scale);
        function describe(){
          const used=live[key];
          const effective=data[key]==null?base:Math.min(base??Infinity,data[key]);
          hint.textContent=(used==null?"":"已用 "+split(used,unit,scale)+" · ")+(effective==null?"按可用资源":(data[key]==null?(focus==="global"?"自动 ":"继承 "):"实际上限 ")+split(effective,unit,scale));
          hint.classList.toggle("policy-clamped",data[key]!=null&&data[key]>effective||used!=null&&effective!=null&&used>effective);
        }
        function validate(){
          input.setCustomValidity("");
          const raw=input.valueAsNumber*scale;
          const n=Math.round(raw);
          const bad=input.validity.badInput||!input.validity.valid||input.value!==""&&(!Number.isSafeInteger(n)||Math.abs(raw-n)>1e-7);
          const msg=bad?(scale===1?"请输入 0 至 "+number(max??4294967295)+" 的整数。":scale===1000?"核数请填写非负数，最多三位小数。":"请填写非负数，容量需为整 MiB。"):"";
          input.setCustomValidity(msg);input.setAttribute("aria-invalid",String(bad));error.textContent=msg;
          if(bad){invalid.set(key,input);return;}
          invalid.delete(key);
          if(input.value==="")delete data[key];else data[key]=n;
          describe();setCount();
        }
        input.addEventListener("input",validate);
        input.addEventListener("blur",validate);
        input.addEventListener("invalid",()=>{section.open=true;validate()});
        describe();f.append(cap,hint,input,error);grid.append(f);
      }
      if(grid.childElementCount){
        if(modified)title.append(element("small"," · 已设 "+modified+" 项"));
        section.open=fields.childElementCount===0;fields.append(section);
      }
    }
    const reset=button("清除此范围的上限",async()=>{
      if(!Object.keys(data).length)return;
      if(!await confirmAction("清除当前范围的所有手动上限？保存后生效，其他范围保持原设置。","清除上限"))return;
      for(const key of Object.keys(data))delete data[key];render();
    });
    action.append(changes,reset);
    if(focus==="users"&&doc.users.find(u=>u.id===id)?.enabled===false)action.append(button("查看并回收资源",()=>retired(ctx,id)));
    setCount();
  }
  function switchScope(changing){
    if(invalid.size){
      scope.input.value=focus;target.input.value=id;
      const first=invalid.values().next().value;
      first.closest("details").open=true;first.reportValidity();
      return;
    }
    focus=scope.input.value;
    if(changing){
      const choices=focus==="users"?[[doc.installation_id,"引导管理员"],...doc.users.map(u=>[u.id,u.email+(!u.enabled?" · 已停用":"")])]:
        focus==="templates"?doc.templates.map(t=>[t.id,t.id.startsWith("qemu-")?imageCaption(t):(names[t.id]||t.name)]):[];
      target.input.replaceChildren(...choices.map(([i,title])=>new Option(title,i)));
      target.input.disabled=target.label.hidden=focus==="global";
    }
    id=target.input.value;
    render();
  }
  scope.input.onchange=()=>switchScope(true);
  target.input.onchange=()=>switchScope(false);
  switchScope(true);
  let frame;
  const editor=ctx.form([summary,group("policy-picker",scope.label,target.label),guidance,action,fields],"保存策略",async()=>{
    if(invalid.size||!editor.reportValidity())return;
    if(!setCount()){ctx.notice("没有需要保存的更改");return;}
    const policy=compact();
    const hadZero=Object.values(policy.global).includes(0)||[...Object.values(policy.users),...Object.values(policy.templates)].some(r=>Object.values(r).includes(0));
    if(hadZero&&!await confirmAction("策略中有上限为 0 的项目。生效后会暂停对应范围的新申请，已有资源继续保留。","确认保存"))return;
    let next;
    try{
      next=await request(endpoint,{method:"PUT",body:{installation_id:doc.installation_id,expected_revision:doc.revision,policy}});
    }catch(e){
      if(e.status===409)throw new Error("另一位管理员已保存更改。请关闭面板，重新打开后核对最新策略。");
      if(e.status===400)throw new Error("用户、模板或上限已变化。请核对对象和数值后重试。");
      throw e;
    }
    if(next?.installation_id!==doc.installation_id||next.revision!==doc.revision+1)throw new Error("尚未确认保存结果，请重新打开面板查看。");
    await complete("资源策略已保存，新申请立即生效",frame);
  });
  editor.classList.add("policy-editor");
  frame=openPanel("资源策略",editor);
}

async function retired(ctx,id){
  const path=endpoint+"/disabled/"+id;
  const alive=ctx.panels.guard();
  const result=await ctx.request(path);
  if(!alive()||result.owner!==id)return;
  const list=group("wb-stack");
  async function remove(item,action){
    const retry=action==="retry_cleanup";
    if(!await ctx.confirmAction(retry?"继续上次中断的清理？":"永久删除 "+short(item.id)+" 及其关联数据？此操作无法撤销。",retry?"继续清理":"永久删除"))return;
    const r=await ctx.request(path,{method:"POST",body:{installation_id:ctx.installation,owner:id,target:item.id,action,generation:item.generation,version:item.version||0,confirm:true}});
    if(r.target!==item.id)throw new Error("回收结果无法确认。");
    await ctx.panels.back();
    ctx.notice(r.queued?"清理已加入队列，请稍后核对。":"资源已回收");
  }
  for(const w of result.workspaces){
    list.append(group("box row",group("wb-stack",element("strong",short(w.id)+" · "+(w.machine?"系统盘":names[w.environment]||"工作区")),element("small",bytes(w.archive_bytes)+" 归档 · 第 "+w.generation+" 次运行")),
      w.released?ctx.button("删除工作区",()=>remove(w,"delete_project"),"danger"):element("small","等待实例和关联任务释放")));
  }
  for(const p of result.snapshots){
    list.append(group("box row",element("strong",short(p.id)+" · "+bytes(p.bytes)),
      p.ready?ctx.button("删除快照",()=>remove(p,"delete_snapshot"),"danger"):p.retry_cleanup?ctx.button("继续清理",()=>remove(p,"retry_cleanup")):element("small","处理中")));
  }
  if(!list.childElementCount)list.append(element("p","该账号没有可以回收的工作区或快照。"));
  ctx.openPanel("停用账号的资源",element("p","这里仅显示资源标识和占用。系统会在删除前再次核对账号状态、归属和版本。"),list);
}
