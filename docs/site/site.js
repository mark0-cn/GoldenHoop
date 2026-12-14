for (const button of document.querySelectorAll(".code-wrap")) {
  button.hidden = false;
  button.addEventListener("click", () => {
    const off = button.closest(".code-block").classList.toggle("no-wrap");
    button.setAttribute("aria-pressed", String(!off));
  });
}

for (const button of document.querySelectorAll(".code-copy")) {
  button.hidden = false;
  button.addEventListener("click", async () => {
    const block = button.closest(".code-block");
    const code = block.querySelector("code");
    const status = block.querySelector("[role='status']");
    status.textContent = "";
    try {
      await navigator.clipboard.writeText(code.textContent);
      status.textContent = button.dataset.copied;
    } catch {
      // Selecting rendered <pre> text can drop the last newline.
      const field = document.createElement("textarea");
      field.className = "code-manual";
      field.readOnly = true;
      field.value = code.textContent;
      field.setAttribute("aria-label", button.getAttribute("aria-label"));
      block.querySelector("pre").before(field);
      status.textContent = button.dataset.copyFailed;
      field.addEventListener("blur", () => { field.remove(); status.textContent = ""; }, { once: true });
      field.addEventListener("keydown", (event) => { if (event.key === "Escape") button.focus(); });
      field.focus();
      field.select();
    }
  });
}

for (const group of document.querySelectorAll("[data-sdk-tabs]")) {
  const tabs = [...group.querySelectorAll("[data-sdk-tab]")];
  const panels = tabs.map((tab) => document.getElementById(tab.hash.slice(1)));
  group.querySelector(".sdk-tab-list").setAttribute("role", "tablist");

  function select(index, focus = false) {
    for (const [i, tab] of tabs.entries()) {
      const active = i === index;
      tab.setAttribute("aria-selected", active);
      tab.tabIndex = active ? 0 : -1;
      panels[i].hidden = !active;
    }
    if (focus) tabs[index].focus();
  }

  tabs.forEach((tab, i) => {
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-controls", panels[i].id);
    panels[i].setAttribute("role", "tabpanel");
    panels[i].setAttribute("aria-labelledby", tab.id);
    tab.addEventListener("click", (event) => {
      event.preventDefault();
      select(i, true);
    });
    tab.addEventListener("keydown", (event) => {
      const next = {
        ArrowLeft: (i - 1 + tabs.length) % tabs.length,
        ArrowRight: (i + 1) % tabs.length,
        Home: 0,
        End: tabs.length - 1,
        " ": i,
      }[event.key];
      if (next === undefined) return;
      event.preventDefault();
      select(next, true);
    });
  });
  select(Math.max(0, tabs.findIndex((tab) => tab.hash === location.hash)));
  window.addEventListener("hashchange", () => {
    const index = tabs.findIndex(tab => tab.hash === location.hash);
    if (index >= 0) select(index);
  });
}

const menu = document.querySelector(".doc-menu");
if (menu) {
  const narrow = matchMedia("(max-width: 48rem)");
  const update = () => { menu.open = !narrow.matches; };
  narrow.addEventListener("change", update);
  update();
}

const outline = document.querySelector(".on-this-page details");
if (outline) {
  const wide = matchMedia("(min-width: 80rem)");
  const update = () => { outline.open = wide.matches; };
  wide.addEventListener("change", update);
  update();
  const sections = [...outline.querySelectorAll("a")].map(link => ({
    link, heading:document.getElementById(decodeURIComponent(link.hash.slice(1)))
  })).filter(section => section.heading);
  let selected;
  const track = () => {
    const item = sections.findLast(section => section.heading.getBoundingClientRect().top <= 80);
    if (selected === item) return;
    selected?.link.removeAttribute("aria-current");
    selected = item;
    selected?.link.setAttribute("aria-current", "location");
  };
  window.addEventListener("scroll", track, {passive:true});
  track();
}

const chinese = document.documentElement.lang === "zh-CN";
const versions = document.querySelector(".versions");
if (versions) {
  document.addEventListener("click", event => {
    if (!versions.contains(event.target)) versions.open = false;
  });
  versions.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      versions.open = false;
      versions.querySelector("summary").focus();
    }
  });
}
if (new URLSearchParams(location.search).get("missing") === "topic") {
  document.getElementById("missing-topic").hidden = false;
}
// Preserve language-independent step anchors on paired articles.
for (const link of document.querySelectorAll("a[data-edition], a.locale")) {
  link.addEventListener("click", () => {
    if (link.search || !/^[#][a-z][a-z0-9-]*$/.test(location.hash)) return;
    if (link.pathname.split("/").pop().replace(".zh-CN", "") ===
        location.pathname.split("/").pop().replace(".zh-CN", "")) link.hash = location.hash;
  });
}

const search = document.getElementById("find-guide");
const opener = document.querySelector(".search-open");
const query = document.getElementById("query");
const statusLine = document.getElementById("find-status");
const matches = document.getElementById("matches");
const normalized = value => value.normalize("NFKC").toLowerCase();
let index;
let loading;

function resultsFor(value) {
  const words = normalized(value).split(/\s+/u).filter(Boolean);
  const results = [];
  for (const [path, title, sections] of index) {
    for (const [anchor, heading, text] of sections) {
      const fields = [heading, title, text].map(normalized);
      const locations = words.map(word => fields.findIndex(field => field.includes(word)));
      if (locations.includes(-1)) continue;
      const score = locations.reduce((sum, n) => sum + [8, 4, 1][n], 0);
      const offset = Math.max(0, fields[2].indexOf(words[0]) - 35);
      results.push({path, anchor, title, heading, excerpt:text.slice(offset, offset + 115), score});
    }
  }
  // Earlier releases have some English-only articles. Offer those after matches in Chinese.
  const preferred = item => chinese && item.path.endsWith(".zh-CN.html");
  return results.sort((left, right) => preferred(right) - preferred(left) || right.score - left.score);
}

function showResults() {
  const value = query.value.trim();
  matches.replaceChildren();
  if (!index) return;
  if (!value) {
    statusLine.textContent = chinese ? "可以搜索“离线安装”、命令或错误提示。" : "Search for a topic, a command or an error message.";
    return;
  }
  const results = resultsFor(value);
  statusLine.textContent = results.length
    ? (chinese ? "最相关的结果" : "Top matches")
    : (chinese ? "本版本没有相关内容，请缩短关键词或切换版本。" : "No matches in this version. Try fewer words or switch versions.");
  for (const result of results.slice(0, 18)) {
    const link = document.createElement("a");
    link.href = document.body.dataset.root + result.path + (result.anchor ? "#" + encodeURIComponent(result.anchor) : "");
    const name = document.createElement("strong");
    name.textContent = result.title === result.heading ? result.title : result.title + " / " + result.heading;
    const excerpt = document.createElement("span");
    excerpt.textContent = result.excerpt;
    link.append(name, excerpt);
    link.addEventListener("click", () => search.close());
    matches.append(link);
  }
}

async function openSearch() {
  if (!search.open) search.showModal();
  query.focus();
  query.select();
  if (!index) {
    statusLine.textContent = chinese ? "正在载入本版本手册…" : "Loading this version…";
    try {
      loading ??= fetch(document.body.dataset.search).then(response => {
        if (!response.ok) throw new Error("Index unavailable");
        return response.json();
      });
      index = await loading;
    } catch {
      loading = undefined;
      statusLine.textContent = chinese ? "搜索暂时不可用。请重试或从手册目录查找。" : "Search unavailable. Retry or use the guide directory.";
      return;
    }
  }
  showResults();
}
opener.hidden = false;
opener.addEventListener("click", openSearch);
search.querySelector(".find-close").addEventListener("click", () => search.close());
query.addEventListener("input", showResults);
search.addEventListener("keydown", event => {
  if (event.key === "Enter" && event.target === query) {
    event.preventDefault();
    matches.firstElementChild?.click();
  } else if (["ArrowUp","ArrowDown"].includes(event.key) && matches.children.length) {
    event.preventDefault();
    const items = [query, ...matches.children];
    const step = event.key === "ArrowDown" ? 1 : -1;
    items[(items.indexOf(event.target) + step + items.length) % items.length].focus();
  }
});
document.addEventListener("keydown", event => {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
    event.preventDefault();
    openSearch();
  }
});
if (/Mac/.test(navigator.platform)) opener.querySelector("kbd").textContent = "⌘ K";
for (const link of document.querySelectorAll(".topic a")) {
  const destination = new URL(link.href);
  if (destination.pathname === location.pathname && destination.hash === location.hash) {
    link.closest("details").open = true;
    link.setAttribute("aria-current", "page");
  }
}
