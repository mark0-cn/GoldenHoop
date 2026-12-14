const frame=document.querySelector("iframe"),text=document.querySelector("pre"),status=document.querySelector("[role=status]"),button=document.querySelector("button");
const match=/^#([a-f0-9-]{36})\/([a-f0-9-]{36}\/[a-f0-9]{64})$/.exec(location.hash);
history.replaceState(null,"",location.pathname);
async function show(){
  button.disabled=true;
  frame.hidden=text.hidden=true;
  frame.removeAttribute("srcdoc");
  text.textContent="";
  status.textContent="正在获取页面…";
  try {
    if(!match)throw new Error();
    const response=await fetch(new URL("../preview/"+match[1],location.href),{method:"POST",credentials:"omit",
      cache:"no-store",redirect:"error",referrerPolicy:"no-referrer",signal:AbortSignal.timeout(20000),headers:{"x-goldenhoop-preview":match[2]}});
    if(!response.ok)throw new Error();
    const data=await response.json();
    if(data.html){
      // Keep guest markup and even relative references away from the control origin.
      frame.srcdoc='<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; style-src \'unsafe-inline\'; img-src data:; form-action \'none\'; base-uri \'none\'">'+data.text;
      frame.hidden=false;
    }else{text.textContent=data.text;text.hidden=false;}
    status.textContent="只读首页 · 不运行网页脚本 · "+new Date().toLocaleTimeString("zh-CN");
  } catch {
    status.textContent="预览已到期、已撤销或服务不可用。请从控制台重新打开。";
  }finally{button.disabled=false;}
}
button.onclick=show;
show();
