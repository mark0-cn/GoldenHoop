import { element, group, table, field, select, short, identifier, badge, bytes, date } from "./ui.js";
import { imageChoices } from "./choices.js";

export function projectCenter({request,post,remove,key,button,form,panels,complete,notice,confirmAction,
  images,profiles,operation,terminal,files,createSandbox,preview,jobs,copyButton,decode,check}) {
  const projectsPath="v1/projects";
  const volumePath=id=>"v1/volumes/"+id;
  const boxPath=id=>"v1/sandboxes/"+id;
  const usable=p=>p.availability==="available" && p.capabilities.includes("managed_volumes") && p.capabilities.includes("commands");
  const folder="/workspace/volumes/project";
  function share(box) {
    const access=select("成员角色",[["read","查看者 · 只读"],["read,execute","执行者 · 查看和执行命令"],["read,write,execute","维护者 · 读写与执行"]]);
    const lifetime=select("访问有效期",[["1","1 小时"],["8","8 小时"],["24","24 小时"]]);
    const hint=element("small","权限仅绑定本次计算实例。持有执行权限的成员可以通过程序修改项目文件。实例关闭后须重新授权。");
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

  async function view(){
    const available=profiles.filter(usable);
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
    return [heading,content,element("small","累计预留根据运行记录估算，不代表实际 CPU 使用量或账单。")];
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
  return {view,fileCenter,copyFile,repository,share};
}
