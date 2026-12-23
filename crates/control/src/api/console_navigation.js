// One route tree for desktop, keyboard and narrow screens. Legacy deep links
// keep their resource and permissions even when they have no sidebar entry.
import {element,group} from "./ui.js";

const strokes={
  home:"M3 10l9-8 9 8v11h-7v-7h-4v7H3z",
  star:"M12 2l3 6 7 1-5 5 1 7-6-3-6 3 1-7-5-5 7-1z",
  people:"M14 21v-2a5 5 0 0 0-5-5H7a5 5 0 0 0-5 5v2M12 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0M16 4a4 4 0 0 1 0 7.6M22 21v-2a5 5 0 0 0-4-4.9",
  share:"M8 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0M22 5a3 3 0 1 1-6 0 3 3 0 0 1 6 0M22 19a3 3 0 1 1-6 0 3 3 0 0 1 6 0M8 11l8-5M8 13l8 5",
  search:"M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0zM15 15l6 6",
  windows:"M3 5l8-1v7H3z M13 3.8l8-1v8.2h-8z M3 13h8v7l-8-1z M13 13h8v8.2l-8-1z",
  next:"M5 12h14 M13 6l6 6-6 6",
  test:"M9 3h6 M10 3v7l-6 9q-1 2 1.5 2h13q2.5 0 1.5-2l-6-9V3M8 14h8",
  check:"M5 12l4 4 10-10",
  box:"M3 7l9-5 9 5v10l-9 5-9-5z M3 7l9 5 9-5 M12 12v10 M7.5 4.5l9 5",
  tasks:"M3 6l2 2 4-4 M12 6h9 M3 13l2 2 4-4 M12 13h9 M4 20h2 M12 20h9",
  folder:"M3 5a2 2 0 0 1 2-2h5l3 4h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z M3 10h19",
  layers:"M2 7l10-5 10 5-10 5z M2 12l10 5 10-5 M2 17l10 5 10-5",
  plug:"M9 2v5 M15 2v5 M6 7h12v4a6 6 0 0 1-12 0z M12 17v5",
  settings:"M4 6h4m4 0h8M4 12h10m4 0h2M4 18h4m4 0h8M8 4h4v4H8z M14 10h4v4h-4z M8 16h4v4H8z",
  refresh:"M21 4v6h-6 M3 20v-6h6 M5 8a8 8 0 0 1 15.5 2 M19 16a8 8 0 0 1-15.5-2",
  activity:"M2 12h5l3-8 4 16 3-8h5",
  help:"M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0 M9 9a3 3 0 1 1 5 2.3c-1.4 1.1-2 1.3-2 3 M12 18h.01",
  code:"M8 6l-6 6 6 6 M16 6l6 6-6 6 M14 3l-4 18",
  terminal:"M4 6l6 6-6 6 M13 18h7",
  import:"M12 15V2 M6 8l6-6 6 6 M3 14v5a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-5",
  desktop:"M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z M12 17v4 M7 21h10",
  globe:"M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0 M2 12h20 M12 2c-6 6-6 14 0 20 M12 2c6 6 6 14 0 20",
  file:"M5 2h9l5 5v15H5z M14 2v6h5 M8 12h8 M8 16h5",
  arrow:"M21 12H3 M10 5l-7 7 7 7",
  close:"M6 6l12 12 M6 18L18 6",
  more:"M4 12h.1 M12 12h.1 M20 12h.1", plus:"M12 4v16 M4 12h16",
  clock:"M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0 M12 6v6l4 2"
};
export function icon(kind) {
  const ns="http://www.w3.org/2000/svg";
  const picture=document.createElementNS(ns,"svg");
  const path=document.createElementNS(ns,"path");
  path.setAttribute("d",strokes[kind]||strokes.box);
  for(const [attr,value] of Object.entries({viewBox:"0 0 24 24",width:"18",height:"18",fill:"none",stroke:"currentColor",
    "stroke-width":kind==="more"?4:1.8,"stroke-linecap":"round","stroke-linejoin":"round","aria-hidden":"true"}))picture.setAttribute(attr,String(value));
  picture.append(path);
  return picture;
}
export function decorate() {
  for(const target of document.querySelectorAll("[data-icon]")){
    target.prepend(icon(target.dataset.icon));
    if(target.hasAttribute("aria-label"))target.title=target.getAttribute("aria-label");
  }
}

const titles={"team-home":"项目首页",team:"成员与权限",sandboxes:"沙箱",workspaces:"桌面",projects:"开发工作区",files:"存储",archives:"项目归档",snapshots:"恢复点",volumes:"持久卷",
  overview:"运行概览",jobs:"任务中心",evaluation:"Agent 评测",templates:"模板库",skill:"Agent 接入",keys:"API 密钥",
  users:"账号管理",cluster:"集群与节点",pools:"预热池",audit:"审计日志",settings:"实例设置",images:"镜像管理",connections:"服务凭据",network:"联网策略",client:"偏好设置",sandbox:"沙箱详情"};
const admin=["overview","users","cluster","pools","images","network","connections","audit","settings"];
export function navigation(route,capabilities,health,emailLogin=false) {
  const isAdmin=capabilities?.administrator===true;
  const main=route.split("/")[0];
  const old=!health.shared_control;
  const name=main==="test-runs"&&health.workflow?main:main in titles&&Object.hasOwn(titles,main) ? (!old&&["projects","workspaces"].includes(main)?"sandboxes":main):"sandboxes";
  const groups=[
    ["sandboxes",["sandboxes","sandbox","workspaces"]],
    ["jobs",["jobs","test-runs","evaluation"]],
    ["files",["files","snapshots","archives","volumes","projects"]],
    ["templates",health.teams===1?["templates","images"]:["templates"]],
    ["team-home",["team-home"]],
    ["team",["team"]],
    ["skill",["skill","keys"]],
    ["overview",admin]
  ];
  const [side,tabs]=groups.find(([,pages])=>pages.includes(name))||["",[]];
  const sections=document.getElementById("sections");
  const menu=document.getElementById("navigation");
  menu.querySelector("#adminNav").hidden=!isAdmin;
  menu.querySelector("a[href='#jobs']").hidden=!!capabilities?.personal&&!health.workflow;
  menu.querySelector("a[href='#skill']").hidden=!!capabilities?.personal;
  menu.querySelector("#toolsLabel").hidden=!!capabilities?.personal;
  const templates=menu.querySelector("a[href='#templates']");
  if(templates)templates.lastChild.textContent=health.teams===1?"环境库":"模板库";
  for(const link of menu.querySelectorAll("a")) {
    if(link.hash.split("/")[0]==="#"+side)link.setAttribute("aria-current","page");
    else link.removeAttribute("aria-current");
  }
  const heading=document.getElementById("heading");
  heading.textContent=side==="templates"&&health.teams===1?"环境库":side==="files"&&health.workflow?"存储":name==="test-runs"?"任务中心":titles[name];
  const sectionsList=tabs.filter(k=>{
    if(k==="users")return isAdmin&&emailLogin;
    if(k==="test-runs")return !!health.workflow&&!capabilities?.personal;
    if(k==="evaluation"&&capabilities?.personal)return false;
    if(k==="snapshots"&&capabilities?.personal&&!health.workflow)return false;
    if(k==="connections"||k==="network")return !old;
    if(k==="projects")return old;
    if(k==="keys")return isAdmin;
    if(k==="volumes")return capabilities?.actions?.some(a=>a.id==="volume"&&a.authorized&&a.profiles.length);
    if(k==="archives")return !old&&(capabilities?.global_access||capabilities?.personal);
    if(k==="images")return !old&&isAdmin&&(health.teams!==1||side==="templates");
    return true;
  });
  sections.hidden=sectionsList.length<2||side==="sandboxes"||(side==="overview"&&!isAdmin);
  // Keep the same links and keyboard focus during background refreshes.
  const fingerprint=JSON.stringify([sections.hidden,sectionsList,!!health.workflow]);
  if(sections.dataset.links!==fingerprint){
    sections.dataset.links=fingerprint;
    sections.replaceChildren();
    if(!sections.hidden)for(const k of sectionsList){
      const text=({templates:"项目与基础环境",images:health.teams===1?"平台镜像":"镜像管理",jobs:health.workflow?"沙箱任务":"全部任务","test-runs":"分发与测试",files:"文件与制品",snapshots:health.workflow?"快照管理":"恢复点",skill:"接入指南",overview:"监控与配额"})[k]||titles[k];
      const a=element("a",text);
      a.href="#"+k;
      sections.append(a);
    }
  }
  for(const link of sections.children){
    if(link.hash==="#"+name)link.setAttribute("aria-current","page");
    else link.removeAttribute("aria-current");
  }
  const blocked=(["team","team-home"].includes(name)&&!health.workflow)||(name==="users"&&(!emailLogin||!isAdmin))||
    (capabilities?.administrator===false&&!isAdmin&&(admin.includes(name)||name==="keys"))||
    (!health.workflow&&name==="test-runs")||(capabilities?.personal&&["evaluation","skill","volumes",...(!health.workflow?["snapshots","jobs"]:[])].includes(name));
  return {name,blocked};
}

// Keyboard navigation never starts a terminal or a network request on focus.
export function tabControl(label,items,activate) {
  const tabs=group("workbench-tabs");
  tabs.setAttribute("role","tablist");tabs.setAttribute("aria-label",label);
  const buttons=[];
  const select=(id)=>{
    for(const button of buttons){
      const active=button.dataset.tab===id;
      button.setAttribute("aria-selected",String(active));
      button.tabIndex=active?0:-1;
    }
  };
  for(const [id,title] of items){
    const b=element("button",title);
    b.type="button";b.dataset.tab=id;b.setAttribute("role","tab");
    b.id="gh-tab-"+crypto.randomUUID();
    b.onclick=()=>{select(id);activate(id)};
    b.onkeydown=e=>{
      const i=buttons.indexOf(b);
      const next=({ArrowLeft:i-1,ArrowRight:i+1,Home:0,End:buttons.length-1})[e.key];
      if(next===undefined)return;
      e.preventDefault();
      buttons[(next+buttons.length)%buttons.length].focus();
    };
    buttons.push(b);tabs.append(b);
  }
  select(items[0][0]);
  function bind(id,panel){
    const b=buttons.find(item=>item.dataset.tab===id);
    panel.id=b.id+"-panel";panel.setAttribute("role","tabpanel");
    panel.setAttribute("aria-labelledby",b.id);b.setAttribute("aria-controls",panel.id);
  }
  return {tabs,buttons,bind,select};
}
