import { element, group, field, bytes } from "./ui.js";

// The same 1 CPU / 1 GiB / 256 PID shape used by the cluster overview.
export function reservable({available}) {
  return Math.min(available.sandboxes, Math.floor(available.cpu_millis / 1000),
    Math.floor(available.memory_bytes / 2 ** 30), Math.floor(available.pids / 256));
}

export function quotaPanel(status, {button, form, openPanel, request, complete, title, manage}) {
  const {limits, used, available, revision, installation_id} = status;
  const dimensions = [
    ["沙箱数", "max_sandboxes", "sandboxes", String],
    ["CPU 核数", "cpu_cores", "cpu_millis", v => String(v / 1000)],
    ["内存", "memory_gib", "memory_bytes", bytes],
    ["进程数", "max_pids", "pids", String]
  ];
  function edit() {
    const inputs = dimensions.map(([title, name]) =>
      field(name === "memory_gib" ? "内存（GiB）" : title, limits[name], "number",
        {min:1, max:4294967295, step:1}));
    openPanel(title?"调整配额 · "+title:"调整安装实例配额",
      element("small","请用安装时生成的管理员令牌登录。删除沙箱后，系统确认资源已释放，名额才会恢复。"),
      form(inputs, "保存配额", async () => {
        const next = Object.fromEntries(dimensions.map(([, name], i) => [name, inputs[i].input.valueAsNumber]));
        await request("v1/quota", {method:"PUT", body:{installation_id,expected_revision:revision,limits:next}});
        await complete("配额已更新");
      }));
  }
  const rows = dimensions.map(([title, name, key, format]) => {
    const limit = String(limits[name]) + (name === "memory_gib" ? " GiB" : "");
    const reserved = format(used[key]);
    const meter = element("progress");
    meter.max = used[key] + available[key] || 1;
    meter.value = used[key];
    meter.setAttribute("aria-label", title);
    meter.setAttribute("aria-valuetext", "已预留 " + reserved + "，剩余 " + format(available[key]));
    return group("quota-item", group("quota-label", element("span", title),
      element("strong", reserved + " / " + limit)), meter, element("small", "剩余 " + format(available[key])));
  });
  return group("box capacity", group("section-title", element("h2", title || (status.aggregate ? "全部服务 · 已分配 / 总配额" : "资源配额")),
    manage ? button("管理配额",manage) : status.aggregate ? element("small","选择单个服务可调整配额") : button("调整配额", edit)),
    group("quota-grid", ...rows));
}
