import { element, group, table, field, select, short, identifier, badge, bytes, date } from "./ui.js";
import { imageChoices } from "./choices.js";

export function projectCenter({request,post,remove,key,button,form,panels,complete,notice,confirmAction,
  images,profiles,operation,terminal,files,createSandbox,preview,jobs,copyButton,decode,check,development,refresh}) {
  const projectsPath="v1/projects";
  const volumePath=id=>"v1/volumes/"+id;
  const boxPath=id=>"v1/sandboxes/"+id;
  const usable=p=>p.availability==="available" && p.capabilities.includes("managed_volumes") && p.capabilities.includes("commands");
  const folder="/workspace/volumes/project";
  function share(box,network) {
    const online=["allowlist","public"].includes(network);
    const roles=online?[["read","查看者 · 只读"],["read,execute,network","执行者 · 执行和联网"],["read,write,execute,network","维护者 · 读写、执行和联网"]]:
      [["read","查看者 · 只读"],["read,execute","执行者 · 查看和执行命令"],["read,write,execute","维护者 · 读写与执行"]];
    const access=select("成员角色",roles);
    const lifetime=select("访问有效期",[["1","1 小时"],["8","8 小时"],["24","24 小时"]]);
    const hint=element("small","权限仅绑定本次运行实例。持有执行权限的成员可以通过程序修改项目文件。实例关闭后须重新授权。"+(online?
      "执行者和维护者获得联网权限，并可使用该沙箱已授权的服务凭据。请只邀请可信成员。":""));
    panels.open("邀请成员",form([hint,access,lifetime],"生成成员密钥",async()=>{
      const active=panels.guard();
      const response=await request("v1/api-keys",{method:"POST",body:{permissions:access.input.value.split(","),
        resources:{sandboxes:[box.id]},expires_at:new Date(Math.min(Date.parse(box.expires_at),Date.now()+3600000*Number(lifetime.input.value))).toISOString()}});
      if(!active())return;
      panels.open("成员密钥 · 仅显示一次",element("p","请通过安全渠道交给成员，在「API 密钥」中管理或撤销。"),
        group("row",identifier(response.key.id),copyButton("复制密钥",response.token)));
    }));
  }
  function repository(box) {
    const repo=field("HTTPS 仓库地址","","url",{placeholder:"https://github.com/owner/repo.git"});
    const dest=field("目标文件夹","repo","text",{pattern:"[a-zA-Z0-9_-]{1,48}",maxLength:48});
    const path=box.metadata?.["goldenhoop.project"]?folder:"/workspace";
    const tip=element("small","使用沙箱已有的 Git 和网络策略。离线或私有仓库可从已检出的本地目录导入，密钥留在客户端。");
    const cmd="goldenhoop workspace import "+box.id+" ."+(path==="/workspace"?"":" --destination volumes/project/repo");
    panels.open("导入 Git 仓库",form([repo,dest,tip,group("reference-block",element("code",cmd),copyButton("复制本地导入命令",cmd))],"从沙箱拉取",async()=>{
      const url=new URL(repo.input.value);
      check(url.protocol==="https:" && !url.username && !url.password && !url.search && !url.hash && !url.port &&
        !url.pathname.includes("%") && /^\/[\w.-]+(?:\/[\w.-]+)+$/.test(url.pathname),"请使用无密码、无令牌的 HTTPS 仓库地址。");
      const spec={title:"导入 "+url.hostname+url.pathname.slice(0,96),project:short(box.id),agent:"Git",
        command:{argv:["git","-c","credential.helper=","-c","http.followRedirects=false","clone","--depth","1","--",url.href,dest.input.value],cwd:path},
        runs:1,priority:3};
      const origin=panels.current();
      const job=await post(boxPath(box.id)+"/jobs",spec);
      await complete("已提交导入 · "+short(job.id),origin);location.hash="jobs";
    }));
  }
  const openKeys=new Map();
  async function openProject(p) {
    const active=panels.guard();
    const target=volumePath(p.id);
    if(!openKeys.has(p.id))openKeys.set(p.id,key());
    const receipt=await post(target+"/open",undefined,openKeys.get(p.id));
    notice("正在挂载项目盘并启动工作区…",false,true);
    await operation(receipt.operation);
    const box=await request(boxPath(receipt.sandbox.id));
    check(box.state==="running" && box.metadata?.["goldenhoop.project"]===p.id,"工作区尚未就绪，稍后刷新可继续查看。");
    openKeys.delete(p.id);
    if(active())await terminal(box);
    notice("已连接项目 · "+p.spec.name);
  }
  async function createProject(available,volumes) {
    const org=field("所属团队","默认团队","text",{maxLength:46});
    const name=field("项目名称","","text",{maxLength:48,placeholder:"例如：每周报表"});
    const choices=available.flatMap(p=>imageChoices(p,images(p)).map(i=>({...i,profile:p})));
    if(!choices.length){panels.open("缺少项目镜像",element("p","请先在支持持久卷的环境登记一个可用镜像。"));return;}
    const image=select("开发镜像",choices.map((c,i)=>[String(i),c.label+" · "+c.profile.id]));
    const volume=select("项目数据盘",[["new","新建独立数据盘"]]);
    const size=select("新盘容量",[["256","256 MiB"],["1024","1 GiB"],["4096","4 GiB"]]);
    const ttl=select("每次启动的有效期",[]);
    const update=()=>{
      const p=choices[Number(image.input.value)].profile;
      volume.input.replaceChildren(new Option("新建独立数据盘","new"));
      for(const v of volumes.filter(v=>v.profile===p.id && v.state==="ready"))
        volume.input.add(new Option("使用已有数据盘 · "+short(v.id)+" · "+bytes(v.capacity_bytes),v.id));
      ttl.input.replaceChildren();
      for(const t of [...new Set([600,1200,3600,p.max_ttl_seconds].filter(t=>t>0&&t<=p.max_ttl_seconds))])
        ttl.input.add(new Option(t>=60?Math.floor(t/60)+" 分钟":t+" 秒",String(t)));
      size.label.hidden=false;
    };
    image.input.onchange=update;volume.input.onchange=()=>{size.label.hidden=volume.input.value!=="new";};update();
    let requestKey=key(), prior="";
    const info=element("small","仅项目目录 "+folder+" 内的文件随数据盘保留。关闭计算实例后仍保留项目盘。");
    panels.open("新建持久项目",form([org,name,image,volume,size,ttl,info],"保存项目",async()=>{
      const origin=panels.current();
      const item=choices[Number(image.input.value)];
      const spec={name:name.input.value.trim(),organization:org.input.value.trim(),image:item.value,ttl_seconds:Number(ttl.input.value),
        cpu_millis:Math.min(1000,item.profile.max_resources.cpu_millis),memory_mib:Math.min(1024,Math.floor(item.profile.max_resources.memory_bytes/2**20))};
      check(spec.name && spec.organization,"请填写团队和项目名称。");
      let id=volume.input.value;
      if(id==="new"){
        const payload={profile:item.profile.id,capacity_bytes:Number(size.input.value)*2**20};
        if(prior && prior!==JSON.stringify(payload))requestKey=key();
        prior=JSON.stringify(payload);
        const disk=await post("v1/volumes",payload,requestKey);
        id=disk.id;
        if(!Array.from(volume.input.options).some(o=>o.value===id))volume.input.add(new Option("已申请 · "+short(id),id));
        volume.input.value=id;
        size.label.hidden=true;
      }
      info.textContent="正在准备数据盘 "+id+"。关闭面板后可使用已有数据盘继续。";
      for(let n=0;n<90;n++){
        if(origin!==panels.current())return;
        const disk=await request(volumePath(id));
        if(disk.state==="ready"){
          await post(volumePath(id)+"/project",spec);
          return complete("已保存项目 · "+spec.name,origin);
        }
        check(["pending","provisioning"].includes(disk.state),"数据盘暂时不可用，请检查存储服务。");
        await new Promise(resolve=>setTimeout(resolve,1000));
      }
      throw new Error("数据盘仍在准备中，请稍后重试，原盘将被复用。");
    }));
  }

  async function view(disksOnly=false){
    const available=profiles.filter(usable);
    let dev=[];
    if(development&&!disksOnly){
      const catalog=await request("v1/dev-workspaces").catch(e=>{if([403,404].includes(e.status))return null;throw e;});
      if(catalog)dev=developmentCenter({request,remove,button,form,panels,complete,notice,confirmAction,terminal,files,preview,copyButton,check,refresh},catalog);
      if(dev.length&&!available.length)return dev;
    }
    const [diskPage,page]=await Promise.all([request("v1/volumes?limit=50"),request(projectsPath+"?limit=50")]);
    const projects=page.items;
    const unassigned=diskPage.items.filter(v=>!projects.some(p=>p.id===v.id));
    const heading=group("section-title",element("div","数据盘保留项目文件。每次启动创建独立计算实例。"),
      available.length?button("＋ 新建项目",()=>createProject(available,unassigned),"primary"):null);
    const rows=projects.map(p=>{
      const tools=group("actions");
      if(p.active_sandbox){
        openKeys.delete(p.id);
        const load=async callback=>{
          const box=await request(boxPath(p.active_sandbox));
          check(box.state==="running","计算实例正在启动或关闭，稍后刷新。");
          return callback(box);
        };
        tools.append(button("终端",()=>load(terminal),"primary"),button("文件",()=>load(b=>files(b,"volumes/project"))),
          button("更多",()=>load(box=>panels.open(p.spec.name,element("p","持久目录 "+folder),
            group("actions",button("Git 导入",()=>repository(box)),button("提交任务",()=>jobs.submit(box)),button("邀请成员",()=>share(box)),
              button("关闭计算",async()=>{
                const origin=panels.current();
                if(!await confirmAction("关闭计算会删除临时文件。项目数据盘保留，确认关闭？","关闭计算"))return;
                await operation(await remove(boxPath(box.id)));
                await complete("已关闭计算，保留项目盘",origin);
              },"danger"))))));
      }else if(p.volume.state==="ready"){
        tools.append(button("启动工作区",()=>openProject(p),"primary"));
      }
      return [group("box-name",element("strong",p.spec.name),element("small",p.spec.organization+" · "+short(p.id))),
        group("box-name",badge(p.volume.state),element("small",bytes(p.volume.capacity_bytes))),
        p.active_sandbox?identifier(p.active_sandbox):"未运行",
        group("box-name",element("span",p.sessions+" 次启动"),element("small",(p.cpu_millis_seconds/3600000).toFixed(2)+" 核时 · "+(p.memory_mib_seconds/3686400).toFixed(2)+" GiB 时")),tools];
    });
    const content=group("project-table",table(["团队 / 项目","数据盘","计算实例","累计预留","操作"],rows,
      available.length?"还没有持久项目。选择镜像与数据盘，首次启动时会自动挂载。":"本服务没有已就绪的持久卷环境。请在集群上配置存储类和节点挂载服务，或使用已启用持久卷的运行环境。"));
    content.dataset.live="true";
    return [...dev,heading,content,element("small","累计预留根据运行记录估算，不代表实际 CPU 使用量或账单。")];
  }
  async function fileCenter(){
    const boxes=(await request("v1/sandbox-overview")).items.filter(b=>b.state==="running");
    const rows=boxes.map(b=>[identifier(b.id),b.desktop?"云电脑":b.profile,date(b.expires_at),
      group("actions",button("浏览文件",()=>files(b)),button("导入仓库",()=>repository(b)),
        button("新建任务",()=>jobs.submit(b)),...(b.profile.includes("gvisor")?[button("服务预览",()=>preview(b))]:[]))]);
    const artifacts=await request("v1/artifacts?limit=50").catch(e=>{if([403,404,422].includes(e.status))return null;throw e;});
    const saved=artifacts?.items.filter(a=>a.state==="available")||[];
    return [group("section-title",element("h2","最近运行的工作区"),button("创建沙箱",()=>createSandbox(),"primary")),
      table(["工作区","运行环境","到期时间","操作"],rows,"暂无运行中的工作区。"),
      group("section-title",element("h2","已保存的结果文件")),
      table(["结果","来源","大小","操作"],saved.map(a=>[a.name||a.path||identifier(a.id),identifier(a.sandbox_id),bytes(a.size_bytes??a.size),
        button("下载",async()=>{
          const r=await request("v1/artifacts/"+a.id+"/content",{stream:true});
          const blob=await r.blob();
          const digest=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",await blob.arrayBuffer())),v=>v.toString(16).padStart(2,"0")).join("");
          check(digest===a.sha256&&blob.size===a.size_bytes,"结果文件校验失败。");const link=element("a");link.download=a.name||a.id;link.href=URL.createObjectURL(blob);
          link.click();setTimeout(()=>URL.revokeObjectURL(link.href),30000);
        })]),"当前没有可下载的结果文件。")];
  }
  async function copyFile(box,path){
    const other=(await request("v1/sandbox-overview")).items.filter(b=>b.state==="running" && b.id!==box.id);
    check(other.length,"请先启动另一个工作区。");
    const target=select("目标工作区",other.map(b=>[b.id,short(b.id)+" · "+b.profile]));
    const name=field("保存到目标工作区根目录",path.split("/").pop());
    panels.open("跨工作区复制",form([target,name,element("small","文件会通过本浏览器传输并核对内容，单次上限 16 MiB。")],"确认复制",async()=>{
      const origin=panels.current();
      check(!/[\/\\]/.test(name.input.value) && ![".",".."].includes(name.input.value),"请填写单个文件名。");
      const dest=boxPath(target.input.value);
      const existing=await request(dest+"/directories?path=.");
      if(existing.some(e=>e.path.split("/").pop()===name.input.value)&&!await confirmAction("目标文件已存在，覆盖？","覆盖"))return;
      const source=await request(boxPath(box.id)+"/files?"+new URLSearchParams({path}));
      await request(dest+"/files",{method:"PUT",body:{path:name.input.value,data_base64:source.data_base64}});
      const copied=await request(dest+"/files?"+new URLSearchParams({path:name.input.value}));
      check(source.data_base64===copied.data_base64,"目标内容不同，请重新核对。");
      await complete("已复制并校验 · "+bytes(decode(copied.data_base64).length),origin);
    }));
  }
  async function startDevelopment(environment){
    const catalog=await request("v1/dev-workspaces");
    check(catalog.can_edit,"需要全局的读取、写入与执行权限。");
    developmentCenter({request,remove,button,form,panels,complete,notice,confirmAction,terminal,files,preview,copyButton,check,refresh},catalog,environment);
  }
  async function attachDisk(){
    const available=profiles.filter(usable);
    check(available.length,"没有支持持久卷的运行环境。");
    async function list(path){
      const all=[];let after;
      do{
        const page=await request(path+"?limit=100"+(after?"&after="+encodeURIComponent(after):""));
        all.push(...page.items);
        check(!page.next_cursor||!after||page.next_cursor>after,"未能核实数据盘清单。");
        after=page.next_cursor;
      }while(after);
      return all;
    }
    const [disks,projects]=await Promise.all([list("v1/volumes"),list(projectsPath)]);
    return createProject(available,disks.filter(v=>!projects.some(p=>p.id===v.id||p.volume_id===v.id)));
  }
  return {view,fileCenter,copyFile,repository,share,startDevelopment,openProject,attachDisk,volumeView:()=>view(true)};
}

// Development projects keep revision history on the gateway. CSI projects
// continue to use their own attachment and collection lifecycle.
export function developmentCenter({request,remove,button,form,panels,complete,notice,confirmAction,
  terminal,files,preview,copyButton,check,refresh},catalog,initialEnvironment) {
  const base="v1/dev-workspaces";
  const labels={offline:"离线",allowlist:"默认白名单",public:"全部开放"};
  const names={"ai-coding":"综合开发 · Git / Python / Node / C++",rust:"Rust · Cargo",python:"Python · pip / uv",nodejs:"Node.js · npm / pnpm",vscode:"VS Code · 浏览器编辑器",browser:"浏览器自动化",office:"办公文档","data-analysis":"数据分析"};
  const path=w=>base+"/"+w.id;
  const call=(url,body={},method="POST")=>request(url,{method,body,key:crypto.randomUUID(),signal:AbortSignal.timeout(320000)});
  const stamp=val=>new Date(val).toLocaleString("zh-CN",{hour12:false});
  const details=(title,...nodes)=>{
    const item=element("details","","dev-details");
    item.append(element("summary",title),...nodes);
    return item;
  };
  function directory(){
    const filter=field("搜索域名或分类","","search",{placeholder:"例如 npm、GitHub、国内镜像",required:false});
    const pick=select("按用途查看",[["all","全部分类"],...Object.entries(catalog.source_groups).map(([name,hosts])=>[name,name+" · "+hosts.length])]);
    const list=group("dev-hosts");
    const msg=element("small");
    const draw=()=>{
      const q=filter.input.value.trim().toLowerCase();
      const rows=Object.entries(catalog.source_groups)
        .filter(([name])=>pick.input.value==="all"||name===pick.input.value)
        .flatMap(([name,hosts])=>hosts.filter(s=>!q||s.includes(q)||name.toLowerCase().includes(q)).map(host=>[name,host]));
      list.replaceChildren(...rows.map(([name,host])=>{const c=element("code",host);c.title=name;return c;}));
      msg.textContent=rows.length?"匹配 "+rows.length+" 个域名，共 "+catalog.allowlist.length+" 个。":"没有找到该域名。创建后可在「联网管理」添加。";
    };
    filter.input.oninput=pick.input.onchange=draw;
    filter.input.onkeydown=e=>{if(e.key==="Enter")e.preventDefault();};
    draw();
    return details("默认白名单 · "+catalog.allowlist.length+" 个域名",group("dev-fields",filter.label,pick.label),msg,list);
  }
  async function manageNetwork(w) {
    const url=path(w)+"/allowlist";
    let policy=await request(url);
    const host=field("添加域名","","text",{placeholder:"例如 packages.example.com",autoCapitalize:"none",spellcheck:false,maxLength:253});
    host.input.setAttribute("aria-label","添加域名");
    const hint=element("small","仅限当前工作区。使用完整的公网域名，不含协议、路径、端口或通配符。");
    const active=element("span",w.ready?"运行中 · 即时生效":"下次启动生效","badge good");
    const intro=group("row",element("strong",w.settings.name),active);
    const own=group("dev-sites");
    const recent=group("dev-sites");
    const stat=element("small");
    stat.setAttribute("role","status");
    const area=element("form",null,"dev-add");
    const add=element("button","添加并生效","primary");
    area.append(host.label,add);
    let changing=false;
    const desktop=w.vm?.desktop_web===true;
    const mode=select("桌面联网方式",[["offline","离线"],["allowlist","默认白名单"],["public","开放公网（受控代理）"]]);
    const tip=element("small");
    tip.id="network-mode-tip-"+w.id;
    mode.input.id="network-mode-"+w.id;
    mode.label.htmlFor=mode.input.id;
    mode.input.setAttribute("aria-describedby",tip.id);
    if(catalog.can_public===false)mode.input.querySelector('[value="public"]').disabled=true;
    const updateMode=button("应用联网方式",async()=>{
      if(changing||mode.input.value===policy.network||!policy.can_switch)return;
      const next=mode.input.value;
      if(next==="public"&&!await confirmAction("桌面上的程序将可以访问公网网站。请确认系统中没有需要隔离的数据。","开放公网"))return;
      changing=true;
      mode.input.disabled=updateMode.disabled=true;
      stat.textContent="正在更新联网方式…";
      try{
        const changed=await call(path(w)+"/desktop-network",{expected_revision:policy.revision,
          generation:policy.generation,sandbox_id:policy.sandbox_id,network:next},"PUT");
        check(changed.workspace_id===w.id&&changed.network===next,"未确认当前桌面的联网方式，请刷新。");
        policy=await request(url);
        w.settings.network=policy.network;
        render();
        stat.textContent=w.ready?"已更新联网方式。请重新打开网页。":"已保存，下次启动生效。";
        notice(stat.textContent);
        await refresh();
      }catch(error){
        stat.textContent=error.status===409?"桌面或联网设置已变化，请刷新后重试。":"未能更新，请核对权限和网络服务。";
        throw new Error(stat.textContent);
      }finally{
        changing=false;
        mode.input.disabled=!policy.can_switch;
        updateMode.disabled=mode.input.disabled||mode.input.value===policy.network;
      }
    });
    const testUrl="http://network.goldenhoop.test/";
    const diagnosis=details("网页打不开时如何检查",
      element("p","在桌面里的浏览器打开下面的地址。能看到联网方式，说明已接通网关。该页面不访问外部网站。"),
      group("row",element("code",testUrl),copyButton("复制检查地址",testUrl)),
      element("small","先检查「最近拦截」。若浏览器提示证书不受信任，请核对系统时间、浏览器和系统根证书，不要忽略证书警告。"));
    const modeBlock=group("dev-section",group("row",mode.label,updateMode),tip,diagnosis);
    const listBlock=group("wb-stack",group("dev-edit",area,hint),
      group("dev-section",element("strong",desktop?"桌面白名单":"项目白名单"),own),
      group("dev-section",group("row",element("strong","最近拦截"),button("刷新记录",async()=>{
        policy=await request(url);render();notice("已更新拦截记录。");
      })),element("small","仅放行你信任的域名。"),recent),directory());
    const previewMode=()=>{
      updateMode.disabled=!policy.can_switch||mode.input.value===policy.network;
      tip.textContent=!policy.can_switch?(w.settings.machine?"当前未接入网卡。保存工作并停止桌面后，可在这里调整下次启动的联网方式。":"创建时未接入网卡。请使用同一镜像新建桌面并选择联网方式。"):
        mode.input.value==="offline"?"阻断桌面网页访问。已连接的网页需要重新打开。":
        mode.input.value==="public"?"允许访问公网 HTTPS 和部分 HTTP 网页，禁止直连 IP 和内网。":"仅允许白名单中的 HTTPS 域名。";
    };
    mode.input.addEventListener("change",previewMode);
    function render(){
      if(desktop){
        mode.input.value=policy.network;
        mode.input.disabled=!policy.can_switch;
        updateMode.hidden=!policy.can_switch;
        active.textContent=w.ready?(policy.network==="offline"?"当前离线":policy.network==="public"?"开放公网":"白名单联网"):"下次启动生效";
        listBlock.hidden=policy.network!=="allowlist";
        diagnosis.hidden=!w.ready||policy.network==="offline";
        previewMode();
      }
      own.replaceChildren(...policy.added.map(v=>group("row",element("code",v),button("移除",()=>edit(v,true),"danger"))));
      recent.replaceChildren(...policy.blocked.map(v=>group("row",element("code",v),button("允许此域名",()=>edit(v,false,true)))));
      if(!policy.added.length)own.append(element("small","尚未添加其他域名。"));
      if(!policy.blocked.length)recent.append(element("small","当前没有因白名单被拦截的域名。"));
    }
    async function edit(raw,drop=false,suggestion=false){
      if(changing)return;
      const v=raw.trim().toLowerCase().replace(/\.$/,"");
      check(v.includes(".")&&v.length<=253&&v.split(".").every(s=>/^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(s))&&!/^\d+(\.\d+)+$/.test(v),
        "请输入完整的公网域名，例如 packages.example.com。");
      if(!drop&&[...policy.added,...catalog.allowlist].includes(v)){
        stat.textContent=v+" 已在白名单中。";return;
      }
      if(suggestion&&!await confirmAction("请核对拦截记录。允许本项目的程序向 "+v+" 发送数据？","允许此域名"))return;
      if(drop&&!await confirmAction("移除 "+v+" 会断开该域名已有的代理连接。","移除域名"))return;
      changing=true;
      add.disabled=true;
      stat.textContent="正在更新联网权限…";
      try{
        policy=await call(url,{expected_revision:policy.revision,add:drop?[]:[v],remove:drop?[v]:[]},"PUT");
        host.input.value="";render();
        stat.textContent=(drop?"已移除 ":"已允许 ")+v+"。无需重启，重新发起请求即可。";
        notice(stat.textContent);
      }catch(error){
        stat.textContent=error.status===409?"规则已变化，请刷新后重试。":error.status===400?"域名格式不正确，或属于受保护的地址。":"未能保存，请核对权限。";
        throw new Error(stat.textContent);
      }finally{changing=false;add.disabled=false;}
    }
    area.onsubmit=async e=>{
      e.preventDefault();
      try{await edit(host.input.value);}catch(error){stat.textContent=error.message;notice(error.message,true);}
    };
    render();
    panels.open("联网管理",intro,...(desktop?[modeBlock]:[]),stat,listBlock);
  }
  function network(initial) {
    const choices=element("fieldset",null,"dev-network");
    choices.append(element("legend","联网权限"));
    const notes={
      offline:"仅使用项目文件和已缓存的依赖。",
      allowlist:"仅访问下方列出的软件源和代码仓库。",
      public:"允许访问任意公网网站，代码可能向外部发送数据。"
    };
    const cells=group("dev-radio");
    for(const [value,label] of Object.entries(labels)){
      const input=element("input");
      const denied=value!=="offline"&&!catalog.can_network||value==="public"&&catalog.can_public===false;
      Object.assign(input,{type:"radio",name:"dev-network",value,checked:initial===value&&!denied,disabled:denied});
      const card=element("label");
      card.append(input,group("",element("strong",label),element("small",notes[value])));
      cells.append(card);
    }
    const note=element("small");
    const allow=directory();
    const value=()=>cells.querySelector("input:checked").value;
    const update=()=>{
      allow.hidden=value()!=="allowlist";
      note.textContent=!catalog.can_network?"此密钥没有网络管理权限。":
        value()==="offline"?"依赖尚未缓存时，可选「默认白名单」。":
        "通过代理访问 HTTPS 443"+(value()==="public"?" 和 HTTP 80 的 GET、HEAD 请求":"")+"。不开放内网和宿主机，工具需支持代理。";
    };
    choices.append(cells,note,allow);
    cells.onchange=update;update();
    return {choices,value};
  }
  async function open(w,origin){
    notice(w.version?"正在恢复文件和缓存…":"正在启动远程开发环境…",false,true);
    const active=await call(path(w)+"/open");
    check(active.ready&&active.sandbox,"工作区尚未准备好。");
    await complete("已打开 "+active.settings.name+"，可连接终端或复制 Agent 指令。",origin);
    if(initialEnvironment&&location.hash!=="#projects")location.hash="projects";
    return active;
  }
  async function settings(w){
    const current=panels.guard();
    const approved=catalog.resource_policy?await request("v1/sandboxes/catalog"):null;
    if(!current())return;
    const values=w?.settings;
    const name=field("项目名称",values?.name||"","text",{maxLength:60,readOnly:!!w,placeholder:"例如 my-api"});
    const env=select("开发环境",catalog.environments.map(n=>[n,names[n]||n]));
    env.input.setAttribute("aria-label","开发环境");
    env.input.value=values?.environment||(catalog.environments.includes(initialEnvironment)?initialEnvironment:null)||(catalog.environments.includes("ai-coding")?"ai-coding":catalog.environments[0]);
    const net=network(values?.network||"offline");
    const ttl=select("单次运行时长",[[28800,"8 小时"],[86400,"24 小时"],[3600,"1 小时"],[1200,"20 分钟"]]);
    if(values){
      if(![...ttl.input.options].some(o=>Number(o.value)===values.ttl_seconds))ttl.input.add(new Option(values.ttl_seconds+" 秒",String(values.ttl_seconds)));
      ttl.input.value=String(values.ttl_seconds);
    }
    const cpu=field("CPU 核数",String((values?.cpu_millis||2000)/1000),"number",{step:0.25,min:0.25,max:8});
    const mem=field("内存（GiB）",String((values?.memory_mib||2048)/1024),"number",{step:0.25,min:0.25,max:16});
    const vars=element("textarea");
    vars.rows=3;vars.setAttribute("aria-label","环境变量");vars.placeholder="NODE_ENV=development";
    vars.value=Object.entries(values?.variables||{}).map(([k,v])=>k+"="+v).join("\n");
    const more=details("资源与环境变量",group("quota-fields",cpu.label,mem.label),element("small","每行填写 NAME=value，配置会明文保存在项目中。请勿填写令牌、密码等秘密。"),vars);
    const tip=element("small");
    const updateHint=()=>{
      const limits=approved?.environments.find(o=>o.name===env.input.value)?.capacity?.limits;
      cpu.input.max=String((limits?.cpu_millis??8000)/1000);
      mem.input.max=String((limits?.memory_mib??16384)/1024);
      for(const opt of ttl.input.options)opt.disabled=Number(opt.value)>(limits?.ttl_seconds??86400);
      if(ttl.input.selectedOptions[0]?.disabled&&limits?.ttl_seconds>=120){
        const value=String(limits.ttl_seconds);
        if(![...ttl.input.options].some(o=>o.value===value))ttl.input.add(new Option(value+" 秒",value));
        ttl.input.value=value;
      }
      const directory=Math.max((w?.retained_workspace_mib||0)/1024,Math.min(mem.input.valueAsNumber/2,4));
      tip.textContent=(Number.isFinite(directory)?"预计工作目录 "+bytes(directory*2**30)+"。":"")+"代码放在 /workspace/project。到期前点击「保存并关闭」保留代码和缓存。";
    };
    env.input.addEventListener("change",updateHint);
    mem.input.addEventListener("input",updateHint);updateHint();
    panels.open(w?"工作区设置":"新建开发工作区",form([name,group("dev-fields",env.label,ttl.label),net.choices,more,tip],w?"保存设置":"创建并打开",async()=>{
      const origin=panels.current();
      const variables=Object.create(null);
      for(const line of vars.value.split("\n").filter(v=>v.trim())){
        const split=line.indexOf("="),k=line.slice(0,split);
        check(split>0&&/^[a-zA-Z_][a-zA-Z0-9_]*$/.test(k)&&!(k in variables),"请检查环境变量名，每个名称只能出现一次。");
        check(!/TOKEN|SECRET|PASSWORD|PRIVATE_KEY|API_KEY|PROXY|^GOLDENHOOP_/i.test(k),"请勿输入密钥或代理设置。");
        variables[k]=line.slice(split+1);
      }
      check(name.input.value.trim(),"请填写项目名称。");
      const spec={...values,name:name.input.value.trim(),environment:env.input.value,network:net.value(),ttl_seconds:Number(ttl.input.value),cpu_millis:Math.round(cpu.input.valueAsNumber*1000),memory_mib:Math.round(mem.input.valueAsNumber*1024),variables};
      const result=await call(w?path(w):base,spec,w?"PUT":"POST");
      if(w)await complete("设置已保存，下次打开时生效。",origin);
      else await open(result,origin);
    }));
  }
  function brief(w) {
    const url=new URL("skills/goldenhoop/SKILL.md",new URL(".",location.href)).href;
    return "请使用 GoldenHoop Skill（"+url+"）的远程开发模式。用已配置的凭据连接当前服务，打开工作区 "+w.id+"（"+w.settings.name+"）。"+
      "代码放在 /workspace/project。所有编辑、装包、编译、运行和测试都在工作区操作。禁止在本机执行项目命令，服务不可用时停止并说明。不要修改联网策略。"+
      "结束时保存工作区，报告版本、测试结果和变动文件。";
  }
  async function expand(w) {
    const current=panels.guard();
    const fmt=size=>size%1024===0?(size/1024)+" GiB":size+" MiB";
    const observe=()=>call(path(w)+"/resize",{sandbox_id:w.sandbox});
    const state=await observe().catch(e=>{
      if([403,404,405,422,503].includes(e.status))return null;
      throw e;
    });
    if(!current())return;
    const measured=state?.workspace_mib??w.workspace_mib;
    const limit=state?.maximum_mib??0;
    const catalogInfo=catalog.resource_policy?await request("v1/sandboxes/catalog"):null;
    if(!current())return;
    const offer=catalogInfo?.environments?.find(e=>e.name===w.settings.environment)?.capacity;
    const ceiling=Math.min(offer?.limits?.memory_mib??8192,offer?.remaining?.memory_mib??Infinity,(offer?.limits?.workspace_mib??Infinity)*2);
    const growth=new Set([ceiling]);
    for(let size=512;size<ceiling;size*=2)growth.add(size);
    const choices=[...growth].sort((a,b)=>a-b).filter(v=>v>w.settings.memory_mib&&v/2>measured)
      .map(v=>[String(v),"工作目录 "+fmt(Math.floor(v/2))+" · 内存 "+fmt(v)]);
    const parts=[group("row",element("strong",w.settings.name),element("small","工作目录 "+fmt(measured)+" · 内存 "+fmt(w.settings.memory_mib)))];
    const pending=state&&state.requested_mib>measured;
    if(state&&limit>measured){
      const sizes=[...new Set([Math.ceil(measured*1.25/64)*64,Math.ceil(measured*1.5/64)*64,limit])].filter(n=>n>measured&&n<=limit);
      const capacity=select("扩容后的工作目录",(pending?[state.requested_mib]:sizes).map(v=>[String(v),fmt(v)]));
      capacity.input.setAttribute("aria-label","扩容后的工作目录");
      capacity.input.disabled=!!pending;
      const info=element("p","保留沙箱、进程和终端。目录占用计入现有内存，写满可能导致程序内存不足。");
      const progress=element("small",pending?"已提交，请核实节点上的实际容量。":"在线扩容上限 "+fmt(limit)+"，只支持增大。");
      progress.setAttribute("role","status");
      parts.push(group("dev-section",element("strong","在线扩容"),form([info,capacity,progress],pending?"检查进度":"立即扩容",async()=>{
        const origin=panels.current(), size=Number(capacity.input.value);
        const active=panels.guard();
        let result=pending?await observe():await call(path(w)+"/resize",{sandbox_id:w.sandbox,workspace_mib:size});
        for(let i=0;i<50&&active();i++){
          check(result.sandbox_id===w.sandbox&&result.requested_mib===size,"工作区或扩容目标已变化，请刷新。");
          if(result.workspace_mib===size){
            await complete("工作目录已在线扩至 "+fmt(size)+"，原沙箱继续运行。",origin);
            return;
          }
          progress.textContent="等待节点生效 · 当前 "+fmt(result.workspace_mib)+" → "+fmt(size);
          await new Promise(done=>setTimeout(done,800));
          if(!active())return;
          result=await observe();
        }
        if(active())throw new Error("扩容已提交，但节点尚未确认新容量。原沙箱仍保留，请稍后重新检查。");
      })));
    }else parts.push(element("p",state?"已达到现有内存允许的在线扩容上限。":"当前节点没有确认支持在线扩容。请核对 Kubernetes 1.37、功能开关和节点服务。"));
    if(choices.length){
      const capacity=select("切换后的容量",choices);
      const warning=element("p","先结束任务并关闭终端。保存项目和缓存后切换到更大实例，新沙箱 ID 会变化，原进程会结束。");
      const extra=element("small","需要额外的沙箱和内存配额。单份压缩归档上限 256 MiB。");
      const restart=details("增加沙箱内存（需要重开）",form([warning,capacity,extra],"保存并重开",async()=>{
        const origin=panels.current();
        notice("正在保存并校验项目，准备更大的工作区…",false,true);
        const result=await call(path(w)+"/expand",{sandbox_id:w.sandbox,memory_mib:Number(capacity.input.value),confirm_restart:true});
        check(result.ready&&result.sandbox!==w.sandbox&&result.workspace_mib>=Number(capacity.input.value)/2,"尚未核实新实例容量，请刷新查看工作区。");
        await complete("已重开，当前工作目录 "+fmt(result.workspace_mib)+"。",origin);
      }));
      restart.open=!state||limit<=measured;
      parts.push(restart);
    }
    panels.open("扩大工作目录",...parts);
  }
  async function editor(w) {
    const tab=window.open("about:blank","_blank");
    check(tab,"请允许打开新标签页。");
    tab.opener=null;
    const box="v1/sandboxes/"+w.sandbox;
    const key="goldenhoop.dev.editor."+w.sandbox;
    let job=sessionStorage.getItem(key);
    try{
      notice("正在启动浏览器编辑器…",false,true);
      if(job){
        const last=await request("v1/executions/"+job);
        if(!["pending","running"].includes(last.state))job=null;
      }
      if(!job){
        const r=await call(box+"/sessions",{command:{argv:["code-server","--bind-addr","127.0.0.1:8787","--auth","none","--disable-telemetry","--disable-update-check","--user-data-dir","/workspace/.dev-cache/code","--extensions-dir","/workspace/.dev-cache/extensions","/workspace/project"],timeout_seconds:Math.max(30,Math.min(86400,Math.floor((Date.parse(w.expires_at)-Date.now())/1000)-5))}});
        job=r.execution.id;sessionStorage.setItem(key,job);
      }
      let ready=false;
      for(let attempt=0;attempt<36;attempt++){
        const run=await request("v1/executions/"+job);
        check(run.sandbox_id===w.sandbox&&["running","pending"].includes(run.state),"编辑器未能启动，请查看执行日志。");
        if(run.state==="running"&&(await call(box+"/preview",{action:"ports"})).ports.includes(8787)){ready=true;break;}
        await new Promise(done=>setTimeout(done,700));
      }
      check(ready,"编辑器尚未就绪。请先关闭其他终端再试。");
      const link=await call(box+"/interactive-previews",{port:8787,ttl_seconds:600});
      const url=new URL(link.url);
      check(url.protocol==="https:"&&url.hostname===location.hostname&&Number(url.port)>=1024&&url.origin!==location.origin&&url.pathname==="/_goldenhoop/open"&&!url.username&&!url.password,"编辑器链接无效。");
      tab.location.replace(url.href);notice("已打开编辑器，连接有效期 10 分钟。");await refresh();
    }catch(error){tab.close();throw error;}
  }
  async function stopEditor(w) {
    const key="goldenhoop.dev.editor."+w.sandbox, id=sessionStorage.getItem(key);
    if(!id)return;
    const job=await request("v1/executions/"+id);
    check(job.sandbox_id===w.sandbox,"编辑器身份改变。");
    if(["running","pending"].includes(job.state)){
      await request("v1/executions/"+id+"/cancel",{method:"POST"});
      for(let i=0;i<35;i++){
        const status=await request("v1/executions/"+id);
        if(status.cleanup==="complete")break;
        await new Promise(resolve=>setTimeout(resolve,400));
      }
      check((await request("v1/executions/"+id)).cleanup==="complete","编辑器停止中，请稍后重试。");
    }
    sessionStorage.removeItem(key);notice("编辑器已停止。");await refresh();
  }
  async function save(w,close){
    const origin=panels.current();
    notice(close?"正在校验并保存项目，完成后关闭计算…":"正在保存项目和缓存…",false,true);
    const result=await call(path(w)+(close?"/close":"/save"),{sandbox_id:w.sandbox});
    await complete("已保存版本 "+result.version+(close?"，计算已关闭。":"。"),origin);
  }
  async function versions(w){
    const view=await request(path(w));
    const rows=view.versions.map(v=>{
      const current=v.version===w.version;
      const label="版本 "+v.version;
      const restore=button("恢复",async()=>{
        const origin=panels.current();
        if(!await confirmAction("下次启动将使用"+label+"中的代码和缓存。","恢复版本"))return;
        await call(path(w)+"/restore",{version:v.version,expected_version:w.version});
        await complete("已切换到"+label+"。",origin);
      });
      return [label,stamp(v.created_at),bytes(v.bytes),current?"当前":(w.sandbox?"先关闭计算":restore)];
    });
    panels.open("保存记录 · "+w.settings.name,element("p","保留最近三个版本，每个压缩包最多 256 MiB。恢复版本只切换文件和缓存。"),
      table(["版本","保存时间","占用","操作"],rows,"尚未保存。打开工作区后点击「保存版本」。"));
  }
  async function tools(w){
    const settingsJson=JSON.stringify({mcpServers:{goldenhoop:{command:"goldenhoop",args:["--endpoint",new URL("../",new URL(".",location.href)).href,"mcp","--workspace",w.id]}}},null,2);
    const items=group("sandbox-options",copyButton("复制给 Agent",brief(w)),copyButton("复制专用 MCP 配置",settingsJson),copyButton("复制工作区 ID",w.id),button("保存记录",()=>versions(w)));

    if(!w.sandbox)items.append(button("工作区设置",()=>settings(w)),button("删除工作区",async()=>{
      const origin=panels.current();
      if(!await confirmAction("将永久删除 "+w.settings.name+" 的全部保存版本，无法撤销。","删除工作区"))return;
      await remove(path(w));await complete("工作区已删除。",origin);
    },"danger"));
    else{
      if(w.ready)items.append(button("保存版本",()=>save(w,false)),button("预览应用",async()=>preview({...await request("v1/sandboxes/"+w.sandbox),devWorkspace:true})));
      items.append(button("放弃未保存更改",async()=>{
        const origin=panels.current();
        if(!await confirmAction("将终止本次工作区并丢弃最近一次保存后的所有修改。","放弃修改"))return;
        await call(path(w)+"/abandon",{sandbox_id:w.sandbox,discard_unsaved:true});await complete("已关闭本次计算。",origin);
      },"danger"));
    }
    const text=element("p",w.sandbox?"请先停止应用并关闭终端。增删域名可在「联网管理」直接操作。切换联网模式请先保存并关闭。新命令可使用刚保存的环境变量。":"工作区按保存版本重开，原机上的进程不会保留。");
    panels.open("开发工作区 · "+w.settings.name,text,items);
  }
  if(initialEnvironment===false)return {settings,open,expand,manageNetwork,editor,stopEditor,save,versions,tools,brief};
  if(initialEnvironment){settings();return [];}
  const heading=group("section-title",group("",element("h2","远程开发"),element("small","开发工具和编译产物留在沙箱。最近三个保存版本可在新实例中恢复。")),
    catalog.can_edit?button("＋ 新建开发工作区",()=>settings(),"primary"):null);
  const cards=catalog.items.map(w=>{
    const s=w.settings,live=w.ready&&w.sandbox;
    const box=()=>request("v1/sandboxes/"+w.sandbox);
    const actions=group("actions");
    if(live)actions.append(button("终端",async()=>terminal(await box()),"terminal-action"),button("文件",async()=>files(await box(),"project")),button("保存并关闭",()=>save(w,true)));
    else actions.append(button(w.sandbox?"继续启动":"打开工作区",()=>open(w,panels.current()),"terminal-action"));
    if(live&&s.environment==="vscode"){
      actions.prepend(button("打开 VS Code",()=>editor(w),"primary"));
      if(sessionStorage.getItem("goldenhoop.dev.editor."+w.sandbox))actions.append(button("停止编辑器",()=>stopEditor(w)));
    }
    if(live)actions.append(button("扩容",()=>expand(w)));
    if(s.network==="allowlist"&&catalog.can_network)actions.append(button("联网管理",()=>manageNetwork(w)));
    actions.append(button("更多",()=>tools(w)));
    const state=live?badge("running"):w.sandbox?badge("starting"):element("span","已关闭","badge");
    return group("box dev-card",group("row",element("strong",s.name),state),
      element("small",(names[s.environment]||s.environment)+" · "+s.cpu_millis/1000+" 核 · "+s.memory_mib/1024+" GiB 内存"+(live&&w.workspace_mib?" · 目录 "+bytes(w.workspace_mib*1048576):"")),
      group("dev-status",element("span",labels[s.network],"dev-net "+s.network),element("small",w.version?"版本 "+w.version+" · "+stamp(w.saved_at):"未保存")),
      w.expires_at?element("small","本次到期 "+stamp(w.expires_at)):null,actions);
  });
  const content=cards.length?group("dev-grid",...cards):group("box empty",element("strong","开始第一个远程项目"),element("p","选择开发环境和联网范围，打开终端或复制指令交给 Agent。"));
  return [heading,content];
}
