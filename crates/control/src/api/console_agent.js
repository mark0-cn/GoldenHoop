// Connection instructions are derived from the current origin. Never copy bearer tokens.
import {element,group,short} from "./ui.js";
import {checkAdvice} from "./skill.js";
import {tabControl} from "./navigation.js";

const channels=[["skill","Skill"],["codex","Codex"],["claude","Claude Code"],["mcp","MCP"],["python","Python"],["rust","Rust"],["ts","TypeScript"],["cli","CLI"]];
export function agentConnect(ctx,record){
  const {button,copyButton,openPanel,root,access}=ctx;
  const sid=record?.box?.id;
  const wid=record?.binding?.id;
  const skill=new URL("skills/goldenhoop/SKILL.md",new URL(".",location.href)).href;
  const prompt="请帮我安装并启用 GoldenHoop Skill（"+skill+"）。从清单验证完整技能包，使用已单独配置的凭据连接 "+root.href+"。"+
    (wid?"目标沙箱的固定 ID 为 "+wid+"。请先确认当前运行实例，遇到 ID 变化时停止并核对。":"")+
    (sid?"本次运行实例 ID 为 "+sid+"。只操作此实例。":"")+
    "先做只读自检。所有项目编辑、装包、编译和测试都在远端执行。连接失败时停止并说明。未经确认不改变联网范围、不发布内容。"+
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
  const grant=access?.administrator&&sid?
    button("签发仅限本实例的密钥",()=>ctx.center().share(record.box,record.network)):null;
  return group("wb-stack",identity,controls.tabs,anchor,keyHint,grant?group("actions",grant):null);
}
