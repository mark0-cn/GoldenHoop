// A stand-alone SDK link has no authority to issue another ticket.
// A console child obtains each replacement from the original logged-in tab.
const match=/^#ticket=([0-9a-f]{64})(?:&reply=([0-9a-f-]{36})(&tools=1)?)?$/.exec(location.hash);
history.replaceState(null,"",location.pathname);
const status=document.getElementById("status");
if(!match)status.textContent="请从沙箱列表重新打开桌面。";
else{
  const input=document.getElementById("inputMode"),host=document.getElementById("screen");
  const session=new AbortController();
  const reply=match[2]&&globalThis.BroadcastChannel?new BroadcastChannel("goldenhoop-login-"+match[2]):null;
  const socket=new URL("socket",location.href);
  socket.protocol=location.protocol==="https:"?"wss:":"ws:";
  let recorder,initial=match[1];
  match[1]=match[0]="";
  const connection=desktopConnection({host,input,status,retry:document.getElementById("reconnect"),
    signal:session.signal,viewer:new URL(location.href),exchange:new URL("exchange",location.href),socket,
    assets:new URL("../../../../../desktop-assets/novnc/core/rfb.js",location.href),renewable:!!reply,
    issue(signal){
      if(initial){const ticket=initial;initial=null;return ticket}
      return new Promise((resolve,reject)=>{
        const key=crypto.randomUUID();
        const timer=setTimeout(()=>finish("retry"),12000);
        function finish(value){
          clearTimeout(timer);reply.removeEventListener("message",receive);
          signal.removeEventListener("abort",abort);
          if(/^[0-9a-f]{64}$/.test(value))resolve(value);
          else reject(Object.assign(new Error(),{inactive:value==="inactive"}));
        }
        function receive({data}){if(data?.key===key)finish(data.value)}
        function abort(){finish("retry")}
        signal.addEventListener("abort",abort,{once:true});
        reply.addEventListener("message",receive);
        reply.postMessage({action:"reconnect",key});
      });
    },
    async connected(stream){
      try{
        const mod=await import("./recorder.js");
        if(!session.signal.aborted&&!input.disabled){
          if(!recorder)recorder=mod.setup(stream);
          else recorder.bind(stream);
        }
      }catch{document.getElementById("recordStatus").textContent="录像功能不可用"}
    }
  });
  if(reply&&match[3])import("../../../../../console/desktop_tools.js").then(({viewerTools})=>{
    if(!session.signal.aborted)viewerTools(match[2],host,input,connection.writable);
  }).catch(()=>{document.getElementById("recordStatus").textContent="桌面工具加载失败，请返回控制台重新打开。"});
  window.addEventListener("pagehide",()=>{
    session.abort();reply?.postMessage("closed");reply?.close();
  },{once:true});
  connection.show();
}
