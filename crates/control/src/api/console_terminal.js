// The terminal owns exactly one server session. Reconnect event streams by
// sequence, but never guess whether a failed input write reached the shell.
import { Terminal } from "./xterm.mjs";
import { FitAddon } from "./addon-fit.mjs";
import { element, group, short } from "./ui.js";
import { check, uuid } from "./provision.js";

export async function openTerminal(box, {recipe, button, openPanel, streamEvents, post, request, until,
  capable, onClose, encode, remember, login, notice, embedded}) {
  const persistent = capable(box,"shell_sessions");
  const pty = persistent && capable(box,"pty");
  const host = group("term-screen");
  const status = element("span","连接中","term-state");
  const label = pty ? "交互终端" : persistent ? "持续 Shell" : "独立命令";
  const description = element("small",pty ? "直接输入命令，支持 Tab 补全、方向键和 Ctrl+C。" :
    persistent ? "同一 Shell 保留工作目录和变量。用上、下键查找历史命令。" :
    "此服务没有提供持续会话，每条命令单独执行。用上、下键查找历史命令。");
  if (recipe==="office") description.textContent="转换文档可使用 libreoffice -env:UserInstallation=file:///tmp/lo-profile --headless --convert-to pdf 文件名";
  if (recipe==="rust") description.textContent=box.profile==="local-gvisor"?
    "Cargo 的构建目录为 /tmp/cargo-target，可用 cargo run --offline 编译并运行。":
    "在工作目录中使用 cargo run --offline 编译并运行 Rust 项目。";
  const terminal = new Terminal({fontFamily:'Consolas, "Cascadia Mono", monospace',fontSize:15,lineHeight:1.18,
    scrollback:4000,cursorBlink:true,allowProposedApi:false,allowTransparency:false,
    theme:{background:"#10201f",foreground:"#e5f1ea",cursor:"#ffca54"},convertEol:!pty});
  const fit = new FitAddon();
  terminal.loadAddon(fit);
  const stop = new AbortController();
  const path = "v1/sandboxes/"+uuid(box.id);
  let sid, executing, closed=false, done=false, exited=false, seq=0, buffer="", timer;
  let line="", index=0, cursor=0, connected=false;
  const history=[];
  const context=() => {login.throwIfAborted(); stop.signal.throwIfAborted();};
  const write = data => {if (!closed) terminal.write(data);};
  const sink = {append:(...args) => args.forEach(write)};
  function failed(err) {
    if (closed || done) return;
    done=true;
    status.textContent="会话已暂停";
    write("\r\n"+err.message+"\r\n请重新打开终端。上一条输入不会自动重发。\r\n");
  }
  const queue=[];
  let sending=false;
  const receipts=new Set();
  const windowSize=box.profile.startsWith("kubernetes-")?1:3;
  function confirmReceipt(ack,current) {
    check(ack.execution_id===sid && ack.sequence===current,"会话回执与输入不匹配。");
    check(["pending","applied"].includes(ack.state),"服务器未能确认输入送达。");
    return ack.state==="applied";
  }
  async function confirmDelivery(first,current) {
    let ack=first;
    for (let wait=40;!closed && !done;wait=Math.min(wait*1.4,170)) {
      if (confirmReceipt(ack,current)) return;
      await new Promise(resolve=>setTimeout(resolve,wait));
      context();
      if (done) return;
      ack=await request("v1/sessions/"+sid+"/controls/"+current,{signal:stop.signal});
    }
  }
  async function sendNext() {
    if (sending || closed || done || receipts.size>=windowSize || !queue.length) return;
    sending=true;
    try {
      context();
      const action=queue.shift();
      const current=++seq;
      const accepted=await post("v1/sessions/"+sid+"/controls",{sequence:current,action});
      context();
      // The store accepts only contiguous sequences. Delivery may trail
      // admission. Coalesce queued keys while slower node routes catch up.
      if (!confirmReceipt(accepted,current)) {
        receipts.add(current);
        confirmDelivery(accepted,current).catch(failed).finally(()=>{
          receipts.delete(current);
          sendNext();
        });
      }
    } catch(err) {failed(err);}
    finally {
      sending=false;
      if (!done && !closed) sendNext();
    }
  }
  function control(action) {
    if (closed || done) return;
    const last=queue.at(-1);
    if (last?.kind==="resize" && action.kind==="resize") queue[queue.length-1]=action;
    else if (last?.kind==="write" && action.kind==="write" &&
             last.data_base64.length+action.data_base64.length<43000) {
      last.data_base64=btoa(atob(last.data_base64)+atob(action.data_base64));
    } else {
      if (queue.length>=32) return failed(new Error("输入速度超过处理能力，发送已暂停。"));
      queue.push(action);
    }
    sendNext();
  }
  function flush() {
    clearTimeout(timer);
    timer=undefined;
    if (!buffer || !sid || closed) return;
    const data=new TextEncoder().encode(buffer);
    buffer="";
    for (let i=0;i<data.length;i+=32768) control({kind:"write",data_base64:encode(data.subarray(i,i+32768))});
  }
  function interrupt() {
    if (pty) {buffer+="\x03";flush();}
    else if (executing) post("v1/executions/"+executing+"/cancel").catch(failed);
    else if (sid) post("v1/sessions/"+sid+"/cancel").catch(failed);
    else {line="";cursor=0;write("^C\r\n$ ");}
  }
  async function submit(value) {
    if (value.trim()) {
      history.push(value);
      if (history.length>100) history.shift();
    }
    index=history.length;
    line="";cursor=0;write("\r\n");
    if (sid) {
      buffer+=value+"\n";flush();
      return;
    }
    if (!value.trim()) {write("$ ");return;}
    status.textContent="执行中";
    executing="starting";
    try {
      const cmd=await post(path+"/commands",{argv:["/bin/sh","-c",value],cwd:box.metadata?.["goldenhoop.project"]?"/workspace/volumes/project":"/workspace"});
      context();
      check(cmd.sandbox_id===box.id,"命令不属于当前沙箱。");
      executing=uuid(cmd.id);
      remember(executing,box.id);
      await streamEvents(executing,sink,stop.signal);
    } finally {
      executing=null;
      if (!closed) {status.textContent="就绪";write("$ ");}
    }
  }
  function edit(data) {
    if (data==="\x03") {if (executing!=="starting") interrupt();return;}
    if (executing) return;
    if (data==="\r") {submit(line).catch(failed);return;}
    if (data==="\x1b[A" || data==="\x1b[B") {
      index=Math.max(0,Math.min(history.length,index+(data.endsWith("A") ? -1 : 1)));
      line=history[index]||"";cursor=line.length;
    } else if (data==="\x1b[D") cursor=Math.max(0,cursor-1);
    else if (data==="\x1b[C") cursor=Math.min(line.length,cursor+1);
    else if (data==="\x7f" && cursor>0) {line=line.slice(0,cursor-1)+line.slice(cursor);cursor--;}
    else if (data==="\x0c") terminal.clear();
    else if (!/[\x00-\x1f\x7f]/.test(data)) {
      line=line.slice(0,cursor)+data+line.slice(cursor);cursor+=data.length;
    }
    write("\r\x1b[2K$ "+line+(cursor===line.length?"":"\x1b["+(line.length-cursor)+"D"));
  }
  const modal=embedded?.container||document.getElementById("panel");
  if(embedded){openPanel=(_title,...nodes)=>modal.replaceChildren(...nodes);onClose=embedded.onClose;}
  const full=button("放大",() => {
    full.textContent=modal.classList.toggle("expanded") ? "还原" : "放大";
    terminal.focus();
  });
  openPanel(label+" · "+short(box.id),
    group("row",status,group("actions",button("清屏",() => {terminal.clear();terminal.focus();}),
      button("复制选中",async () => {
        const text=terminal.getSelection();
        if (!text) return notice("请先选中需要复制的内容。");
        await navigator.clipboard.writeText(text);
        notice("已复制选中内容");
        terminal.focus();
      }),full)),host,description);
  modal.classList.add("terminal-panel");
  terminal.open(host);
  embedded?.focus(()=>{if(!closed){fit.fit();terminal.focus();}});
  fit.fit();
  terminal.focus();
  const size=() => ({rows:Math.max(2,terminal.rows),columns:Math.max(10,terminal.cols)});
  let last=JSON.stringify(size());
  const observer=new ResizeObserver(() => {
    if (closed || !host.clientWidth) return;
    fit.fit();
    if (connected && pty && last!==JSON.stringify(size())) {
      last=JSON.stringify(size());flush();control({kind:"resize",size:size()});
    }
  });
  observer.observe(host);
  onClose(async () => {
    closed=true;
    clearTimeout(timer);stop.abort();observer.disconnect();
    terminal.dispose();modal.classList.remove("terminal-panel","expanded");
    if (!login.aborted && sid && !exited) await post("v1/sessions/"+sid+"/cancel");
  });
  terminal.onData(data => {
    if (!connected || closed || done) return;
    if (!pty) {edit(data);return;}
    buffer+=data;
    if (data.includes("\r") || data.includes("\x03") || buffer.length>=256) flush();
    else timer??=setTimeout(flush,12);
  });
  if(embedded?.isClosed()){terminal.dispose();stop.abort();observer.disconnect();return}
  if (!persistent) {
    write("\x1b[36m"+box.profile+"\x1b[0m · 独立命令模式\r\n$ ");
    connected=true;status.textContent="就绪";return;
  }
  const windows=box.profile==="kubernetes-qemu";
  const argv=windows?["powershell.exe","-NoLogo","-NoProfile"]:pty ? ["/bin/sh","-c","if [ -x /bin/bash ]; then exec /bin/bash --noprofile --norc -i; else exec /bin/sh -i; fi"] : ["/bin/sh"];
  const spec={command:{argv,timeout_seconds:600,env:windows?{}:{TERM:pty?"xterm-256color":"dumb",PS1:"$ ",HISTFILE:"/dev/null"}}};
  if (pty) spec.terminal=size();
  if(box.metadata?.["goldenhoop.project"])spec.command.cwd="/workspace/volumes/project";
  if (recipe==="rust" && box.profile==="local-gvisor") spec.command.env.CARGO_TARGET_DIR="/tmp/cargo-target";
  const result=await post(path+"/sessions",spec);
  login.throwIfAborted();
  check(result.execution.sandbox_id===box.id,"会话不属于当前沙箱。");
  sid=uuid(result.execution.id);
  if (closed) {await post("v1/sessions/"+sid+"/cancel");return;}
  remember(sid,box.id);
  if (!pty) write("$ ");
  streamEvents(sid,sink,stop.signal).then(() => {
    done=exited=true;
    if (!closed) status.textContent="已结束";
  }).catch(failed);
  await until(async () => {
    context();
    const job=await request("v1/executions/"+sid);
    if (job.state==="running") return true;
    check(["pending","queued"].includes(job.state),"Shell 已结束，请重新连接。");
    return false;
  });
  connected=true;status.textContent=pty?"已连接 · PTY":"已连接 · Shell";if(!embedded||embedded.isVisible())terminal.focus();
}
