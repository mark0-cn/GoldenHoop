import { element, group, field, bytes } from "./ui.js";

// The same 1 CPU / 1 GiB / 256 PID shape used by the cluster overview.
export function reservable({available}) {
  return Math.min(available.sandboxes, Math.floor(available.cpu_millis / 1000),
    Math.floor(available.memory_bytes / 2 ** 30), Math.floor(available.pids / 256));
}

export function quotaPanel(status, {button, form, openPanel, request, complete, title, manage, afterSave}) {
  const {limits, used, available, revision, installation_id} = status;
  const dimensions = [
    ["沙箱数", "max_sandboxes", "sandboxes", String],
    ["CPU 核数", "cpu_cores", "cpu_millis", v => String(v / 1000)],
    ["内存", "memory_gib", "memory_bytes", bytes],
    ["进程数", "max_pids", "pids", String]
  ];
  function edit() {
    const inputs = dimensions.map(([label, name, key, format]) => {
      const unit = name==="cpu_cores" ? 1000 : name==="memory_gib" ? 2**30 : 1;
      const min=Math.max(1, Math.ceil(used[key]/unit));
      const input=field(name==="memory_gib"?"内存（GiB）":label,limits[name],"number",
        {min,max:4294967295,step:1,inputMode:"numeric"});
      const hint=element("small","已分配 "+format(used[key])+(name==="cpu_cores"?" 核":""));
      hint.id="quota-"+name;
      input.input.setAttribute("aria-describedby",hint.id);
      return {...input, hint};
    });
    const fields=group("quota-fields",...inputs.map(i=>group("quota-field",i.label,i.hint)));
    let editor;
    const save=form([fields],"保存配额",async ()=>{
      const next = Object.fromEntries(dimensions.map(([,name],i)=>[name,inputs[i].input.valueAsNumber]));
      let result;
      try {
        result=await request("v1/quota",{method:"PUT",body:{installation_id,expected_revision:revision,limits:next}});
      } catch (error) {
        if (error.status===409) throw new Error("配额已变更，请返回并刷新后再调整。");
        throw error;
      }
      if (result?.installation_id!==installation_id || !dimensions.every(([,name])=>result.limits?.[name]===next[name])) {
        throw new Error("保存结果尚未确认，请返回并刷新查看。");
      }
      if (afterSave) await afterSave(result,editor);
      else await complete("配额已更新",editor);
    });
    editor=openPanel(title?"调整配额 · "+title:"调整安装实例配额",
      element("small","配额不能低于已分配量。沙箱回收完成后，资源会自动释放。"),save);
  }
  const rows = dimensions.map(([title, name, key, format]) => {
    const exact=status.exact_limits;
    const limit=exact?(name==="cpu_cores"&&exact.cpu_millis!=null?String(exact.cpu_millis/1000):
      name==="memory_gib"&&exact.memory_mib!=null?bytes(exact.memory_mib*1048576):
      String(exact[key]??limits[name])+(name==="memory_gib"?" GiB":"")):String(limits[name])+(name==="memory_gib"?" GiB":"");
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
