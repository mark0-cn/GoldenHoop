// One transport per view. A disconnect can be followed by a late connect,
// a timeout and an online event. Only the current attempt can change the UI.
export function desktopConnection({host,status,input,retry,viewer,socket,exchange,assets,issue,signal,connected,ended,renewable=true,vm=false}) {
  let current=null,rfb=null,timer,watch,stable,attempt=0,stopped=false,started=false,control=true;
  const live=new AbortController();
  const peers=globalThis.BroadcastChannel?new BroadcastChannel("goldenhoop-focus-"+viewer.pathname):null;
  const valid=token=>!stopped&&current===token&&!token.signal.aborted;
  function sync(take=false) {
    if(!rfb||input.disabled)return;
    rfb.viewOnly=!control;
    input.textContent=control?"切换为只读":"接管操作";
    input.setAttribute("aria-pressed",String(control));
    if(take&&control){peers?.postMessage("focus");rfb.focus()}
  }
  if(peers)peers.onmessage=({data})=>{if(data==="focus"){control=false;sync()}};
  input.addEventListener("click",()=>{control=!control;sync(true)},{signal:live.signal});
  function reset(){
    clearTimeout(timer);clearTimeout(watch);clearTimeout(stable);
    const stream=rfb,token=current;
    rfb=current=null;input.disabled=true;
    token?.abort();
    if(stream){ended?.(stream);stream.disconnect()}
  }
  function stop(message){
    if(stopped)return;
    stopped=true;reset();live.abort();peers?.close();
    retry.hidden=true;
    if(message)status.textContent=message;
  }
  function schedule(token,message){
    if(!valid(token))return;
    if(!renewable){stop(message||"Disconnected · 连接已断开。请从原客户端获取新的桌面链接。");return}
    reset();
    retry.hidden=false;
    retry.textContent="立即重连";
    if(navigator.onLine===false){
      status.textContent="网络已断开，恢复后将自动重连。";return;
    }
    const delay=Math.min(30,2**Math.min(5,attempt++));
    status.textContent="桌面连接中断，"+delay+" 秒后自动重连…";
    timer=setTimeout(attach,delay*1000);
  }
  async function attach(){
    if(stopped||signal.aborted||current)return;
    started=true;
    const token=current=new AbortController();
    retry.hidden=true;input.disabled=true;
    status.textContent=attempt?"正在自动重连桌面…":"正在连接桌面…";
    watch=setTimeout(()=>schedule(token),30000);
    try{
      const {default:RFB}=await import(assets.href);
      if(!valid(token))return;
      const ticket=await issue(token.signal);
      if(!valid(token))return;
      if(!/^[a-f0-9]{64}$/.test(ticket))return stop("桌面授权已失效，请在控制台重新打开。");
      const res=await fetch(exchange,{method:"POST",credentials:"same-origin",redirect:"error",cache:"no-store",
        headers:{"Content-Type":"application/json"},body:JSON.stringify({ticket}),signal:token.signal});
      if(!valid(token))return;
      if(res.status!==204){
        if([403,404,410].includes(res.status))return stop("桌面已停止或访问权限已失效。");
        return schedule(token,"This desktop link was rejected. Open a new one from your SDK.");
      }
      // Keep noVNC's old DOM separate: late cleanup must not erase a new screen.
      const frame=document.createElement("div");
      frame.style.cssText="width:100%;height:100%;min-height:0;overflow:hidden";
      host.replaceChildren(frame);
      const stream=rfb=new RFB(frame,socket.href,{shared:true});
      stream.viewOnly=true;stream.scaleViewport=true;
      stream.addEventListener("connect",()=>{
        if(!valid(token))return;
        clearTimeout(watch);
        status.textContent=vm?"显示已连接":"Connected";
        input.disabled=false;
        sync(!attempt);
        stable=setTimeout(()=>{if(valid(token))attempt=0},10000);
        connected?.(stream);
      },{once:true});
      stream.addEventListener("disconnect",()=>schedule(token),{once:true});
      stream.addEventListener("securityfailure",()=>{
        if(valid(token))stop("桌面拒绝了连接，请检查访问权限。");
      },{once:true});
    }catch(error){
      if(!valid(token))return;
      if(error?.inactive||[401,403,404,410].includes(error.status)){
        stop("桌面已停止、更换或授权已失效，请返回沙箱列表。");return;
      }
      schedule(token,"Disconnected · Desktop assets or gateway unavailable.");
    }
  }
  retry.addEventListener("click",attach,{signal:live.signal});
  window.addEventListener("online",()=>{if(started&&!current){clearTimeout(timer);attach()}},{signal:live.signal});
  signal.addEventListener("abort",()=>stop(),{once:true,signal:live.signal});
  window.addEventListener("pagehide",()=>stop(),{once:true,signal:live.signal});
  return {show(){if(!started)attach();else if(rfb&&!input.disabled&&control)rfb.focus()},dispose:()=>stop(),
    writable:()=>!!rfb&&!input.disabled&&control};
}
