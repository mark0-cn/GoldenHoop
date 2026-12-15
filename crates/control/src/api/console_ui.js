const date = value => value ? new Date(value).toLocaleString("zh-CN", {hour12: false}) : "—";
const bytes = size => size == null ? "—" : size >= 1024 ** 3
  ? (size / 1024 ** 3).toFixed(1) + " GiB" : (size / 1024 ** 2).toFixed(1) + " MiB";
const short = id => String(id).slice(0, 8);
export const labels = {
  stopped:"已停止",preparing:"准备环境",archiving:"归档中",expired:"已到期",saving:"保存中",opening:"启动中",
  running:"运行中", queued:"排队中", pending:"等待中", starting:"启动中", stopping:"停止中", terminated:"已终止",
  capturing:"保存中", collecting:"回收中", enrolling:"正在准备桌面",
  unavailable:"不可用", unknown:"未确认", failed:"失败", complete:"已回收", cancelled:"已取消",
  paused:"已暂停", pausing:"暂停中", active:"可用", hibernated:"已休眠", hibernating:"休眠中",
  resuming:"恢复中", discarding:"回收中", discarded:"已回收", succeeded:"成功", ready:"就绪",
  available:"可用", collected:"已回收", retired:"已停用", rejected:"已拒绝", applied:"已送达"
};

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function group(className, ...children) {
  const node = element("div", null, className);
  node.append(...children.filter(child => child != null));
  return node;
}

function badge(value) {
  const tone = ["unknown","unavailable","failed","rejected"].includes(value) ? "bad"
    : ["running","available","active","complete","ready","succeeded"].includes(value) ? "good"
    : ["queued","pending","hibernating","resuming","stopping","starting","pausing","discarding","collecting","capturing","enrolling","preparing","opening","saving","archiving"].includes(value) ? "waiting in-progress" : "";
  return element("span", labels[value] || value || "—", "badge " + tone);
}

function field(text, value = "", type = "text", attrs = {}) {
  const label = element("label", text);
  const input = element("input");
  Object.assign(input, { type, name:text, value, required:true, autocomplete:"off" }, attrs);
  label.append(input);
  return { label, input };
}

function select(text, options) {
  const label = element("label", text);
  const input = element("select");
  for (const [value, title] of options) input.add(new Option(title, value));
  input.name = text;
  input.setAttribute("aria-label",text);
  input.required = true;
  label.append(input);
  return { label, input };
}

function table(headers, rows, empty = "暂无记录") {
  if (!rows.length) return group("box empty", empty);
  const table = element("table");
  const header = table.createTHead().insertRow();
  for (const title of headers) {
    const th=element("th", title);
    th.scope="col";
    header.append(th);
  }
  const tbody = table.createTBody();
  for (const cells of rows) {
    const row = tbody.insertRow();
    cells.forEach((value, index) => {
      const cell = row.insertCell();
      cell.dataset.label = headers[index];
      cell.append(value ?? "—");
    });
  }
  return group("box table", table);
}

function identifier(id) {
  const node = element("code", short(id));
  node.title = id;
  return node;
}

export { badge, bytes, date, element, field, group, identifier, select, short, table };
