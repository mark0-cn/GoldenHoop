// API values stay separate from labels. Never submit a shortened ID or a suggestion
// belonging to another profile, and never interpret a historical tag as a live registry.
import { element, field, group, select, short } from "./ui.js";
import {imageCaption} from "./versions.js";
import {icon} from "./navigation.js";

// Keep display aliases for search only. The launch and test paths always
// use the exact authorized catalog entry, even for identical display names.
function searchText(value) {
  return String(value).normalize("NFKC").toLowerCase()
    .replace(/windows/g,"win")
    .replace(/(32|64)\s*位/g,(_,n)=>n==="32"?"x86":"x64")
    .replace(/[\s·._\-/()（）]+/g,"");
}
export function matchesEnvironment(query,...values) {
  const text=values.filter(v=>v!=null).map(searchText).join(" ");
  return query.trim().replace(/(32|64)\s+位/g,"$1位").split(/\s+/u).every(word=>text.includes(searchText(word)));
}
// A system label is just a display filter. Never derive an image ID,
// operating system or permission from the administrator's display name.
export function windowsGroups(options) {
  const names=new Map();
  for(const o of options){
    if(!o.qemu||o.os!=="windows")continue;
    const title=o.title||"";
    const label=title.includes("·")?title.split("·",1)[0].trim():"";
    if(label)names.set(o.name,label);
  }
  const labels=[...new Set(names.values())].sort((a,b)=>a.localeCompare(b,"zh-CN",{numeric:true}));
  const choices=labels.length>1?[["","全部系统"],...labels.map(label=>[label,label])]:[];
  return {choices,match:(o,value)=>!value||names.get(o.name)===value};
}
export function finder(label,placeholder,value="") {
  const view=field("",value,"search",{placeholder,required:false,spellcheck:false});
  view.input.setAttribute("aria-label",label);
  view.label.classList.add("quick-find");
  view.label.prepend(icon("search"));
  return view;
}

// Reuse the same options and counts when the toolbar fits only a select.
// Each layout exposes exactly one control for a given filter.
export function filters(ctx,label,tabs,initial,onSelect){
  const root=group("filter-strip");
  root.setAttribute("role","group");root.setAttribute("aria-label",label);
  const compact=select(label,[]);
  compact.label.className="compact-filter";
  compact.label.firstChild.remove();
  const apply=value=>{
    compact.input.value=value;
    for(const b of root.children)b.setAttribute("aria-pressed",String(b.dataset.filter===value));
  };
  const choose=value=>{apply(value);onSelect(value)};
  for(const [id,title,count] of tabs){
    const b=ctx.button(title,()=>choose(id),"filter-item");
    b.dataset.filter=id;
    if(count!=null)b.append(element("span",String(count)));
    root.append(b);
    compact.input.add(new Option(count==null?title:title+" ("+count+")",id));
  }
  compact.input.onchange=()=>choose(compact.input.value);
  apply(initial);
  return {node:group("filter-switch",root,compact.label),apply};
}

export const catalog = [
  ["python","Python · pip · uv"],["nodejs","Node.js · npm · pnpm"],["rust","Rust · Cargo"],
  ["browser","Chromium · Playwright"],["office","LibreOffice · PDF"],["ai-coding","Git · Node.js · Python · 编译工具"],
  ["data-analysis","Jupyter · Pandas · NumPy"],["vscode","code-server"]
];

export function runtimeName(id) {
  return ({"local-gvisor":"本机 · gVisor","local-firecracker":"本机 · Firecracker",
    "local-runc-dev":"本机 · 可信开发环境","kubernetes-gvisor":"集群 · gVisor",
    "kubernetes-kata":"集群 · Kata","kubernetes-firecracker":"集群 · Firecracker"})[id] || id;
}

export function imageName(value) {
  if (!value) return "未提供镜像";
  if (value.startsWith("prepared:")) return "已准备的镜像 · "+short(value.split(":")[1]);
  if (/^sha256:[a-f0-9]{64}$/.test(value)) return "镜像 " + value.slice(7,19);
  const [name, digest] = value.split("@sha256:");
  const label = name.endsWith("/goldenhoop-host-install-agent") ? "GoldenHoop 基础环境" : name;
  return digest ? label + " · " + digest.slice(0,12) : label;
}

export function boxName(b) {
  return short(b.id) + " · " + imageName(b.image) + " · " + runtimeName(b.profile);
}

export function optionList(label, choices, {manual = "手动输入", hint = "", search = "搜索"} = {}) {
  const list = select(label, []);
  list.input.required = true;
  const filter = field(search,"","search",{required:false});
  const custom = field(manual,"","text",{spellcheck:false});
  const explanation = element("small");
  const wrapper = group("picker", filter.label, list.label, custom.label, explanation);
  let items = [];
  function reveal() {
    const entered = list.input.value === "manual";
    custom.input.disabled = custom.label.hidden = !entered;
    const selected = items.find(row => row.value === list.input.value);
    explanation.textContent = entered ? hint : (selected?.note || "");
    explanation.hidden = !explanation.textContent;
    list.input.title = selected?.value || "";
  }
  function render(preferred) {
    const query = filter.input.value.toLowerCase().trim();
    const matches = items.filter(item => [item.label,item.value,item.note].join(" ").toLowerCase().includes(query));
    const options = matches.map(item => new Option(item.label,item.value));
    if (query && !matches.length) options.push(new Option("没有匹配项，请调整搜索条件",""));
    if (manual) options.push(new Option(manual,"manual"));
    list.input.replaceChildren(...options);
    if (options.some(o => o.value === preferred)) list.input.value = preferred;
    if (query && !matches.length) list.input.value = "";
    reveal();
  }
  function reset(next, preferred) {
    items = next;
    custom.input.value = filter.input.value = "";
    filter.input.disabled = filter.label.hidden = items.length < 7;
    render(preferred);
  }
  filter.input.oninput = () => render(list.input.value);
  list.input.onchange = reveal;
  reset(choices);
  return {label:wrapper, input:list.input, reset,
    value:() => list.input.value === "manual" ? custom.input.value.trim() : list.input.value};
}

export function usableImage(p, value, pool = false) {
  if (!value || /\s/.test(value)) return false;
  if(p.id.startsWith("kubernetes-qemu"))return /^qemu-[0-9a-f]{32}@sha256:[0-9a-f]{64}$/.test(value);
  if (p.id.startsWith("kubernetes-") && p.id !== "kubernetes-firecracker") {
    return /^[^@\s]+@sha256:[0-9a-f]{64}$/.test(value);
  }
  if (p.id === "local-firecracker" && !pool && /^prepared:[0-9a-f-]{36}:[0-9a-f-]{36}:[0-9a-f]{64}$/.test(value)) return true;
  return !(pool || p.id === "local-firecracker") || /^sha256:[0-9a-f]{64}$/.test(value);
}

export function imageChoices(p, {boxes, pools, desktop, preferred, pool = false, includeCatalog = false, approved = [], prepared = {},disks=[]}) {
  if(p.id.startsWith("kubernetes-qemu"))return disks.filter(d=>d.profile===p.id&&usableImage(p,d.image))
    .map(d=>({value:d.image,label:imageCaption(d),note:"仅使用此镜像版本，领取后独立写入。"}));
  const seen = new Map();
  function add(value, source, note) {
    if (!usableImage(p,value,pool) || seen.has(value)) return;
    const name = value === desktop?.image && p.id === "local-firecracker" ? "Firecracker 桌面基础镜像" : imageName(value);
    seen.set(value,{value,label:name + "  ·  " + source,note});
  }
  if (p.id === "local-firecracker") add(desktop?.image,"实例默认","实例已配置此镜像，图形桌面和命令环境共用资源。");
  if (pool && p.id === "local-firecracker") return [...seen.values()];
  for (const [id,value] of approved) {
    if (p.id === id) add(value,"安装已验证","来自本实例验收过的镜像记录，提交时会校验完整摘要。");
  }
  if (p.id==="local-gvisor" || p.id==="kubernetes-gvisor") {
    for (const [name,description] of catalog) {
      const value=prepared[name];
      if (usableImage(p,value,pool) && !seen.has(value) &&
          (p.id!=="local-gvisor" || value.startsWith("sha256:"))) {
        seen.set(value,{value,label:description+" · 已准备",note:"启动时将核对这套开发环境的固定镜像 ID。"});
      }
    }
  }
  if (preferred?.profile === p.id) add(preferred.image,"所选镜像","请确认该运行时仍可使用此镜像。");
  for (const record of pools) {
    const t = record.spec?.template;
    if (t?.profile === p.id && !record.retired_at && record.ready > 0) add(t.image,"预热就绪","来自当前已有就绪实例的预热池。");
  }
  for (const b of [...boxes].sort((a,b) => Date.parse(b.created_at)-Date.parse(a.created_at))) {
    if (b.profile !== p.id) continue;
    if (["running","paused"].includes(b.state)) add(b.image,"正在使用","当前实例中的沙箱已使用此镜像。");
    else if (b.state === "terminated" && b.observed_at && b.cleanup === "complete") {
      add(b.image,"曾使用","来自已回收的沙箱记录。镜像如已移除，请重新准备后再试。");
    }
  }
  if (!pool && includeCatalog && p.id === "local-gvisor") {
    for (const [name,description] of catalog) {
      if (!prepared[name]) add("goldenhoop-env/"+name+":1","需在本机准备",description+"。请先在执行主机运行 goldenhoop catalog build "+name+"。");
    }
  }
  return [...seen.values()];
}

export function imagePicker(sources, {pool = false, preferred} = {}) {
  const list = optionList("镜像",[],{manual:"输入其他镜像", search:"搜索镜像名或摘要",
    hint:"输入管理员提供的完整镜像引用。服务会校验镜像，不会自动下载。"});
  const note = element("small","","picker-note");
  const more = element("details","","reference");
  const raw = element("code");
  more.append(element("summary","查看完整镜像引用"),raw);
  const refresh = () => {
    more.hidden = !list.input.value || list.input.value === "manual";
    more.open = false;
    raw.textContent = more.hidden ? "" : list.input.value;
  };
  list.label.addEventListener("input",refresh);
  list.label.addEventListener("change",refresh);
  function reset(p) {
    const rows = imageChoices(p,{...sources,pool,preferred,includeCatalog:true});
    if (rows.length && rows[0].label.endsWith("需在本机准备")) {
      rows.unshift({value:"",label:"请选择已在本机准备好的镜像",note:"只列出可构建的模板，尚未检测到使用记录。"});
    }
    list.reset(rows,preferred?.profile === p.id ? preferred.image : undefined);
    const manual = list.input.querySelector('option[value="manual"]');
    if (manual && (p.id.startsWith("kubernetes-qemu")||pool && p.id === "local-firecracker" && rows.length)) manual.remove();
    const missing = !rows.length;
    const instruction = p.id.startsWith("kubernetes-") && p.id !== "kubernetes-firecracker"
      ? "需使用集群批准的仓库/镜像@sha256:完整摘要。"
      : pool || p.id === "local-firecracker" ? "需使用完整的 sha256: 镜像 ID。" : "请先在执行主机准备镜像。";
    note.textContent = missing ? "没有可选的镜像记录。" + instruction : "";
    note.hidden = !missing;
    refresh();
  }
  return {label: group("image-picker",list.label,note,more),value:list.value,reset};
}

export function quantity(label, unit, presets, initial) {
  const menu = select(label,[]);
  const custom = field("自定义" + label + "（" + unit + "）","","number",{min:1,step:1});
  const value = () => menu.input.value === "custom" ? custom.input.valueAsNumber : Number(menu.input.value);
  function reveal() {
    custom.input.disabled = custom.label.hidden = menu.input.value !== "custom";
  }
  function limits(max,min=1) {
    const current = value() || initial;
    const suggested = Math.max(min, Math.min(current,max));
    custom.input.min = min;
    custom.input.max = max;
    custom.input.value = suggested;
    const visible = presets.filter(([v]) => v >= min && v <= max);
    menu.input.replaceChildren(...visible.map(([v,title]) => new Option(title,String(v))),
      new Option("自定义","custom"));
    menu.input.value = visible.some(([v]) => v === suggested) ? String(suggested) : "custom";
    reveal();
  }
  menu.input.onchange = reveal;
  return {label:group("picker",menu.label,custom.label),limits,value};
}

export const ttlChoices = [[60,"1 分钟"],[300,"5 分钟"],[600,"10 分钟"],[1200,"20 分钟"],
  [1800,"30 分钟"],[3600,"1 小时"],[7200,"2 小时"],[14400,"4 小时"],[86400,"1 天"]];
