// Keep status inside the authenticated session. Never store tokens, command
// text, preview links or environment values in history or browser storage.
import {element,group,date} from "./ui.js";

export function operationCenter({openPanel,panels,button,notice,userMessage,confirmAction}) {
  const badge=document.getElementById("operationCount");
  const trigger=document.getElementById("operations");
  let entries=[], view, timer, session=0;
  const duration=e=>Math.floor(((e.ended||Date.now())-e.start)/1000)+" 秒";
  function update(){
    const busy=entries.filter(e=>!e.ended).length;
    const unread=entries.filter(e=>e.ended&&!e.seen).length;
    badge.hidden=!(busy||unread);
    badge.textContent=String(busy||unread);
    trigger.classList.toggle("in-progress",busy>0);
    trigger.setAttribute("aria-label","后台操作"+(busy?" · "+busy+" 项正在进行":unread?" · "+unread+" 条未读":""));
    if(view?.isConnected) {
      if(!entries.length)view.replaceChildren(element("p","本次登录后还没有操作记录。","empty"));
      for(const e of entries) {
        if(!e.node||e.node.parentNode!==view||e.rendered!==e.ended){
          const label=element("span",e.ended?e.error?"未完成":"已完成":"进行中","badge "+(e.ended?e.error?"bad":"good":"waiting in-progress"));
          const info=group("op-info",element("strong",e.title),element("small",date(e.start)),e.error?element("p",e.error,"failure-reason"):null);
          const tools=group("actions",label,element("small",duration(e),"op-clock"));
          if(e.ended&&!e.error&&e.open)tools.append(button("查看结果",async()=>{await panels.close();await e.open();}));
          if(e.ended&&e.error&&e.retry)tools.append(button("重试",async()=>{
            if(!await confirmAction("确认重试「"+e.title+"」？会复用原请求标识。","重试"))return;
            await panels.close();await e.retry();
          }));
          const node=group("op-entry",info,tools);
          if(e.node?.parentNode===view)e.node.replaceWith(node);else view.append(node);
          e.node=node;e.rendered=e.ended;
        }else if(!e.ended)e.node.querySelector(".op-clock").textContent=duration(e);
        if(e.ended)e.seen=true;
      }
    }
    if(!busy){clearInterval(timer);timer=null}
    else timer??=setInterval(update,1000);
  }
  async function run(title,task,options={}) {
    const stamp=session;
    const e={title,start:Date.now()};
    entries=[e,...entries.filter((x,i)=>!x.ended||i<29)];
    update();
    notice("正在"+title+"…",false,true);
    try {
      const result=await task();
      if(stamp!==session)throw new DOMException("连接已关闭","AbortError");
      if(options.open)e.open=()=>options.open(result);
      notice(options.success||title+"已完成");
      return result;
    } catch(error){
      e.error=userMessage(error);
      if(options.retry)e.retry=options.retry;
      if(stamp===session&&error.name!=="AbortError")notice(title+"未完成 · "+e.error,true);
      throw error;
    } finally {
      e.ended=Date.now();
      if(stamp===session)update();
    }
  }
  trigger.onclick=()=>{
    view=group("operation-feed");
    openPanel("后台操作",view);
    panels.onClose(()=>{view=null;update()});
    entries.forEach(e=>{e.seen=true});
    update();
  };
  return {run,clear(){session++;entries=[];view=null;clearInterval(timer);timer=null;update();}};
}
