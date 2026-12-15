import { badge, element, field, group, table } from "./ui.js";
import { check } from "./provision.js";

export function evaluation({ button, form, openPanel }) {
  const upload = field("打开评测目录中的 report.json","","file",{accept:".json,application/json"});
  const view = group("");
  const load = form([upload],"查看结果",async () => {
    const file = upload.input.files[0];
    check(file && file.size <= 32*1024*1024,"请选择 32 MiB 以内的报告。");
    const report = JSON.parse(await file.text());
    check(Array.isArray(report.trials) && report.trials.length > 0 && report.trials.length <= 256 &&
      report.total === report.trials.length && report.trials.every(t => typeof t.success === "boolean" &&
        (t.steps == null || Array.isArray(t.steps) && t.steps.length <= 512)), "评测报告格式无效。");
    const passed = report.trials.filter(t => t.success && t.cleanup_complete).length;
    view.replaceChildren(element("h2",report.task+" · "+passed+"/"+report.total+" 通过"),
      table(["Agent","模型","提示词版本","结果","耗时","操作数","回收","轨迹"],report.trials.map(t => [
        t.agent,t.model || "—",String(t.variant+1),badge(t.success && t.cleanup_complete ? "succeeded":"failed"),
        t.elapsed_ms == null ? "—" : t.elapsed_ms+" ms",String(t.operations ?? "—"),
        badge(t.cleanup_complete ? "complete":"unknown"),button("查看",() =>
          openPanel(t.directory,element("p",t.error || t.setup_error || t.cleanup_error || t.sha256 || ""),
            table(["步骤","工具","相对时间","结果"],(t.steps || []).map(s => [
              String(s.step),s.tool,s.elapsed_ms+" ms",badge(s.ok ? "succeeded":"failed")]))))
      ])));
  });
  return [group("box",element("h2","运行评测"),
    element("code","goldenhoop eval task.yaml --agent ./adapter --repeat 3 --parallel 2 --output results"),
    element("small","使用已登记的集群环境时加 --scheduled。报告只在此浏览器读取，训练记录保存在 results/training.jsonl。"),load),view];
}
