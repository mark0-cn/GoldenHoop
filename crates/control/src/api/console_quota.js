import { element, group, table, field, bytes } from "./ui.js";

// The same 1 CPU / 1 GiB / 256 PID shape used by the cluster overview.
export function reservable({available}) {
  return Math.min(available.sandboxes, Math.floor(available.cpu_millis / 1000),
    Math.floor(available.memory_bytes / 2 ** 30), Math.floor(available.pids / 256));
}

export function quotaPanel(status, {button, form, openPanel, request, complete}) {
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
    openPanel("调整安装实例配额",
      element("small","请用安装时生成的管理员令牌登录。删除沙箱后，系统确认资源已释放，名额才会恢复。"),
      form(inputs, "保存配额", async () => {
        const next = Object.fromEntries(dimensions.map(([, name], i) => [name, inputs[i].input.valueAsNumber]));
        await request("v1/quota", {method:"PUT", body:{installation_id,expected_revision:revision,limits:next}});
        await complete("配额已更新");
      }));
  }
  return [
    group("row",element("h2","资源配额"),button("调整配额",edit)),
    table(["资源","已预留","剩余","上限"],dimensions.map(([title,name,key,format]) =>
      [title, format(used[key]), format(available[key]), String(limits[name]) + (name==="memory_gib" ? " GiB" : "")]))
  ];
}
