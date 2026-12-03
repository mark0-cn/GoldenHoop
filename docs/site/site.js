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
}

const menu = document.querySelector(".doc-menu");
if (menu) {
  const narrow = matchMedia("(max-width: 48rem)");
  const update = () => { menu.open = !narrow.matches; };
  narrow.addEventListener("change", update);
  update();
}
