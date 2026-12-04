"""Render the same manual benchmark measurements for Actions and public documentation."""

import argparse
import hashlib
import json
import math
import re
import statistics
import sys
from datetime import datetime, timedelta, timezone
from html import escape
from pathlib import Path


REPO = "https://github.com/mark0-cn/GoldenHoop"
READY = "verified_agent_ready_ms"
TESTS = Path(__file__).resolve().parents[1] / "tests"
SCENARIOS = {"burst": ("Burst", "成批创建"), "steady": ("Steady arrivals", "持续到达"),
             "agent": ("Agent session", "Agent 会话")}
ROLES = ("api", "worker")


def timestamp(value):
    date = datetime.fromisoformat(value)
    if date.tzinfo is None:
        raise ValueError("timestamp has no timezone")
    return date.astimezone(timezone.utc)


def nonnegative(value):
    return type(value) in (int, float) and math.isfinite(value) and value >= 0


def validate_published(report, run_id, attempt, commit=None):
    """Validate a report after the caller has verified the Actions run and artifact."""
    if not (report.get("schema_version") == 1 and report.get("workload_version") == 1
            and report.get("suite") == "manual_sandbox_benchmark"
            and report.get("mode") == "baseline" and report.get("profile") == "local-gvisor"
            and report.get("ref") == "refs/heads/main" and report.get("event") == "workflow_dispatch"
            and report.get("repository", "").lower() == "mark0-cn/goldenhoop"
            and report.get("result") == "passed" and report.get("cleanup") == "complete"
            and re.fullmatch("[0-9a-f]{40}", str(report.get("source_commit", "")))
            and (commit is None or report["source_commit"] == commit)
            and report.get("run_id") == int(run_id) and report.get("run_attempt") == int(attempt)):
        raise ValueError("not a successful baseline for this run, attempt and revision")
    if timestamp(report["finished_at"]) < timestamp(report["started_at"]):
        raise ValueError("baseline ended before it started")
    expected = {("burst", c, r, 40) for c in (1, 2, 4, 8) for r in range(1, 6)}
    expected.update(("steady", rate, 1, rate * 300) for rate in (1, 2, 4))
    expected.add(("agent", 1, 1, 50))
    for group in report["groups"]:
        counts = [group[k] for k in ("planned", "submitted", "not_submitted", "successes", "failures",
                                     "unconfirmed_collection")]
        planned, submitted, skipped, successes, failures, unconfirmed = counts
        if (any(type(n) is not int or n < 0 for n in counts) or group.get("scenario") not in SCENARIOS
                or submitted + skipped != planned or successes + failures != submitted
                or not successes or failures or unconfirmed or not nonnegative(group.get("throughput_per_second"))
                or not all(nonnegative(percentile(group, READY, rank)) for rank in ("p50", "p95"))):
            raise ValueError("inconsistent counters in successful benchmark")
        samples = group.get("samples")
        if (not isinstance(samples, list) or len(samples) != submitted
                or any(s.get("result") != "passed" or s.get("cleanup") != "complete" for s in samples)):
            raise ValueError("sample outcomes do not match successful baseline")
        if group["scenario"] == "agent" and any(
                len(s.get("steps", [])) != 10 or len({step["name"] for step in s["steps"]}) != 10
                or not all(nonnegative(step.get("elapsed_ms")) for step in s["steps"]) for s in samples):
            raise ValueError("incomplete Agent session")
        steady = group["scenario"] == "steady"
        if steady:
            within = group.get("completed_in_window")
            if (group.get("duration_seconds") != 300 or group.get("concurrency") != 4
                    or type(within) is not int or not 0 <= within <= successes
                    or group["throughput_per_second"] != round(within / 300, 4)):
                raise ValueError("inconsistent steady-arrival window")
        elif skipped:
            raise ValueError("incomplete batch")
        key = (group["scenario"], group["rate_per_second"] if steady else group["concurrency"],
               group["round"], planned)
        if key not in expected:
            raise ValueError("unexpected or duplicate baseline round")
        expected.remove(key)
    if expected:
        raise ValueError("incomplete baseline")


def read_history(root, now=None):
    if root is None:
        return []
    now = now or datetime.now(timezone.utc)
    latest = {}
    for directory in sorted(root.iterdir()):
        match = re.fullmatch(r"([1-9][0-9]*)-([1-9][0-9]*)", directory.name)
        if not match or not directory.is_dir():
            continue
        run, attempt = map(int, match.groups())
        report = json.loads((directory / "report.json").read_bytes())
        validate_published(report, run, attempt)
        end = timestamp(report["finished_at"])
        if now - timedelta(days=90) <= end <= now and (run not in latest or attempt > latest[run][0]):
            latest[run] = (attempt, end, report, directory)
    return [(r, d) for _, _, r, d in sorted(latest.values(), key=lambda item: item[1], reverse=True)[:12]]


def fmt(value, digits=2):
    if not nonnegative(value):
        return "—"
    return f"{value:.{digits}f}".rstrip("0").rstrip(".") if digits else str(round(value))


def field(value):
    return escape(str(value)) if value is not None else "—"


def table(headers, rows):
    return ("<table><thead><tr>" + "".join(f'<th scope="col">{h}</th>' for h in headers)
            + "</tr></thead><tbody>" + "".join("<tr>" + "".join(f"<td>{c}</td>" for c in row)
                                                + "</tr>" for row in rows) + "</tbody></table>")


def run_link(report):
    run, attempt = int(report["run_id"]), int(report["run_attempt"])
    return f'<a href="{REPO}/actions/runs/{run}/attempts/{attempt}">#{run} / {attempt}</a>'


def percentile(group, metric, rank):
    return group.get("latency_ms", {}).get(metric, {}).get(rank)


def details(report, zh):
    def lang(en, cn):
        return cn if zh else en
    groups = report.get("groups", [])
    head = [lang("Scenario · load", "场景 · 负载"), lang("Round", "轮次"), lang("Success / planned", "成功 / 计划"),
            lang("Failed / uncollected", "失败 / 未确认回收"), lang("Ready p50 / p95 (ms)", "就绪 p50 / p95 (ms)"),
            lang("Tasks/s", "任务/秒")]
    rows = []
    for g in groups:
        scenario = g["scenario"]
        unit = (fmt(g["rate_per_second"]) + "/s" if scenario == "steady" else "×" + fmt(g["concurrency"]))
        latencies = " / ".join(fmt(percentile(g, READY, p)) for p in ("p50", "p95"))
        rows.append([SCENARIOS[scenario][int(zh)] + " " + unit, field(g["round"]),
                     f'{field(g["successes"])} / {field(g["planned"])}',
                     f'{field(g["failures"])} / {field(g["unconfirmed_collection"])}',
                     latencies, fmt(g["throughput_per_second"])])
    html = [table(head, rows)]
    steady = [g for g in groups if g["scenario"] == "steady"]
    if steady:
        html.append(table([lang("Target/s", "目标/秒"), lang("Planned", "计划"), lang("Submitted", "实发"),
                           lang("Not submitted", "未投放"), lang("Finished in window", "窗口内成功"),
                           lang("Total successes", "最终成功"), lang("Drain (ms)", "收尾 (ms)")],
                          [[fmt(g.get(k)) for k in ("rate_per_second", "planned", "submitted", "not_submitted",
                                                    "completed_in_window", "successes", "drain_ms")] for g in steady]))
    for group in groups:
        if group["scenario"] == "agent":
            stats = group.get("latency_ms", {}).get("session_ms", {})
            html.append(lang("End-to-end Agent session: median ", "Agent 会话全程：中位数 ")
                        + fmt(stats.get("p50")) + " ms" + lang(", range ", "，范围 ")
                        + fmt(stats.get("min")) + "–" + fmt(stats.get("max")) + " ms.")
            steps = group.get("step_ms", {})
            if steps:
                html.append(table([lang("Agent operation", "Agent 操作"), lang("Median (ms)", "中位数 (ms)"),
                                   lang("Range (ms)", "范围 (ms)")],
                                  [[field(name), fmt(s.get("p50")), fmt(s.get("min")) + "–" + fmt(s.get("max"))]
                                   for name, s in steps.items()]))
    machine, versions = report.get("machine", {}), report.get("versions", {})
    html.append("<p>" + " · ".join(field(v) for v in [report.get("profile"), machine.get("cpu_model"),
                f'{machine.get("available_logical_cpus", "—")} vCPU', machine.get("kernel"),
                "Docker " + str(versions.get("docker", "—")), versions.get("gvisor")]) + "</p>")
    return "\n\n".join(html)


def burst4(report):
    groups = [g for g in report["groups"] if g["scenario"] == "burst" and g["concurrency"] == 4]
    ready = [percentile(g, READY, "p95") for g in groups]
    if not ready or not all(nonnegative(value) for value in ready):
        return None, None
    return statistics.median(ready), statistics.median(g["throughput_per_second"] for g in groups)


def comparable_key(report):
    machine, versions = report.get("machine", {}), report.get("versions", {})
    values = [report.get("workload_version"), report.get("profile"), machine.get("architecture"),
              machine.get("cpu_model"), machine.get("available_logical_cpus"), machine.get("physical_memory_bytes"),
              machine.get("kernel"), machine.get("runner_image"), machine.get("runner_image_version"),
              versions.get("docker"), versions.get("gvisor"), json.dumps(report.get("measurement"), sort_keys=True)
              if report.get("measurement") else None]
    return tuple(values) if all(values) else None


def regression(reports):
    current = reports[0]
    key = comparable_key(current)
    previous = [burst4(r) for r in reports[1:] if key and comparable_key(r) == key]
    previous = [pair for pair in previous if None not in pair][:3]
    ready, rate = burst4(current)
    if len(previous) != 3 or ready is None:
        return "insufficient"
    ref_ready, ref_rate = map(statistics.median, zip(*previous))
    if (ready - ref_ready >= 50 and ready >= ref_ready * 1.2) or (ref_rate > 0 and rate <= ref_rate * .8):
        return "review"
    return "normal"


def verified_graphs(report, directory):
    """Do not display a previous run's graph or trust an arbitrary SVG from a report."""
    profile = report.get("profiling") or {}
    status = profile.get("status")
    if status not in ("ok", "partial"):
        return {}
    if (profile.get("scenario") not in SCENARIOS or profile.get("source_commit") != report.get("source_commit")
            or not re.fullmatch(r"[a-f0-9]{64}", str(report.get("binary_sha256", "")))
            or report["binary_sha256"] != profile.get("binary_sha256")
            or any(str(profile.get(k)) != str(report[k]) for k in ("run_id", "run_attempt"))):
        return {}
    profiles = profile.get("profiles")
    errors = profile.get("errors", {})
    if (not isinstance(profiles, dict) or not isinstance(errors, dict)
            or set(profiles) | set(errors) != set(ROLES) or set(profiles) & set(errors)
            or len(profiles) != (2 if status == "ok" else 1)
            or profile.get("replay_succeeded") is not True
            or not all(isinstance(reason, str) and reason.strip() for reason in errors.values())):
        return {}
    graphs, builds = {}, set()
    for role in ROLES:
        name = f"{role}.svg"
        path = directory / name
        if role not in profiles:
            # A claimed failure must not leave a graph from another attempt alongside the report.
            if path.exists() or path.is_symlink():
                return {}
            continue
        meta = profiles[role]
        if (not isinstance(meta, dict) or meta.get("file") != name or not path.is_file() or path.is_symlink()
                or path.stat().st_size > 8 * 1024 * 1024 or not isinstance(meta.get("build_id"), str)):
            return {}
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != meta.get("sha256"):
            return {}
        # The producer and publisher use the same allowlist for SVG tags, attributes and provenance.
        if str(TESTS) not in sys.path:
            sys.path.insert(0, str(TESTS))
        from manual_benchmark_profile import validate_svg
        try:
            validate_svg(data, role=role, scenario=profile["scenario"], commit=report["source_commit"],
                         run_id=str(report["run_id"]), run_attempt=str(report["run_attempt"]),
                         build_id=meta.get("build_id"))
        except ValueError:
            return {}
        graphs[role] = data
        builds.add(meta["build_id"])
    return graphs if len(builds) == 1 else {}


def profile_text(report, graphs, zh):
    profile = report.get("profiling") or {}
    status = profile.get("status")
    if status == "disabled" or not profile:
        return "本次未采样。" if zh else "CPU profiling was off for this run."
    unknown = "采样文件未通过校验" if zh else "profile files could not be verified"
    unavailable = "无可用火焰图：" if zh else "Flame graphs unavailable: "
    errors = profile.get("errors", {})
    if not graphs and status != "unavailable":
        return unavailable + unknown
    stats = []
    for role in ROLES:
        if role not in graphs:
            if isinstance(errors, dict) and isinstance(errors.get(role), str) and errors[role].strip():
                reason = field(errors[role])
                stats.append(f"{role}：未生成（{reason}）" if zh else f"{role}: unavailable ({reason})")
            continue
        data = profile["profiles"][role]
        n = field(data.get("samples"))
        lost, unknown = field(data.get("lost_samples")), field(data.get("unknown_leaf_samples"))
        interval = fmt(data.get("duration_seconds"))
        stats.append(f"{role}: {n} 个样本，{interval} 秒，丢失 {lost}，未知叶帧 {unknown}" if zh
                     else f"{role}: {n} samples in {interval} s, {lost} lost, {unknown} unknown leaf frames")
    if not graphs:
        if profile.get("reason"):
            stats.insert(0, field(profile["reason"]))
        return unavailable + (" · ".join(stats) or unknown)
    return SCENARIOS[profile["scenario"]][int(zh)] + " · " + " · ".join(stats)


def summary(report, directory):
    title = f'## Manual sandbox benchmark · {field(report.get("mode"))} · {field(report.get("result"))}'
    if not report.get("groups"):
        return title + "\n\nNo measured groups completed. Check the job log for the failing step.\n"
    graphs = verified_graphs(report, directory)
    artifact = f'benchmark-{field(report["mode"])}-{int(report["run_id"])}-{int(report["run_attempt"])}'
    names = ", ".join(["report.json", *(f"{role}.svg" for role in graphs)])
    return (title + "\n\n" + run_link(report) + " · " + field(report.get("source_commit")) + " · cleanup: "
            + field(report.get("cleanup")) + "\n\n" + details(report, False) + "\n\n**CPU profile:** "
            + profile_text(report, graphs, False) + f'\n\n[Run artifacts]({REPO}/actions/runs/{int(report["run_id"])}'
            + f'#artifacts): <code>{artifact}</code> ({names}).\n')


def trend_chart(reports, column, label):
    series = [(timestamp(r["finished_at"]).timestamp(), burst4(r)[column], comparable_key(r)) for r in reversed(reports)]
    valid = [v for _, v, _ in series if v is not None]
    if not valid:
        return ""
    lo, hi = series[0][0], series[-1][0]
    peak = max(valid) or 1
    shapes, previous = [], None
    for t, value, key in series:
        if value is None:
            previous = None
            continue
        x = 8 + 284 * (t-lo)/(hi-lo) if hi > lo else 150
        y = 54 - 44 * value / peak
        if previous and key and key == previous[2]:
            shapes.append(f'<line x1="{previous[0]:.2f}" y1="{previous[1]:.2f}" x2="{x:.2f}" y2="{y:.2f}"/>')
        shapes.append(f'<circle cx="{x:.2f}" cy="{y:.2f}" r="3"><title>{fmt(value)}</title></circle>')
        previous = x, y, key
    return (f'<figure class="perf-trend"><figcaption>{label}</figcaption><svg viewBox="0 0 300 64" '
            'aria-hidden="true"><path d="M8 55H292"/>' + "".join(shapes) + "</svg></figure>")


def dashboard(entries, zh, graphs):
    def lang(en, cn):
        return cn if zh else en
    if not entries:
        return "<p>" + lang("No successful manual baseline in the past 90 days.",
                            "最近 90 天内还没有成功的手动基准。") + "</p>"
    reports = [r for r, _ in entries]
    latest = reports[0]
    notice = {
        "review": lang("Worth reviewing: latency or throughput crossed the advisory threshold.", "值得复核：延迟或吞吐越过了提示阈值。"),
        "insufficient": lang("Fewer than three comparable baselines.", "同条件历史基准不足三次，暂不比较。"),
        "normal": lang("Within the advisory thresholds.", "未触发回退提示。"),
    }[regression(reports)]
    graph = (trend_chart(reports, 0, lang("4 clients · ready p95 (ms)", "4 并发 · 就绪 p95 (ms)"))
             + trend_chart(reports, 1, lang("4 clients · completed tasks/s", "4 并发 · 完成任务数/秒")))
    rows = [[timestamp(r["finished_at"]).strftime("%Y-%m-%d %H:%M"), run_link(r),
             field(r["source_commit"][:12]), *(fmt(v) for v in burst4(r))] for r in reports]
    profile = profile_text(latest, graphs, zh)
    for role in graphs:
        href = f'../assets/benchmarks/{latest["run_id"]}-{latest["run_attempt"]}/{role}.svg'
        profile += f' · <a href="{href}">{role.upper()} SVG</a>'
    return ("<p>" + notice + '</p><div class="perf-trends">' + graph + "</div>"
            + table(["UTC", lang("Run / attempt", "运行 / 尝试"), lang("Revision", "提交"), "p95 (ms)",
                     lang("Tasks/s", "任务/秒")], rows)
            + "<h3>" + lang("Latest measurements", "最近一次测量") + "</h3>" + details(latest, zh)
            + "<h3>" + lang("CPU flame graphs", "CPU 火焰图") + "</h3><p>" + profile + "</p>")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["summary"])
    parser.add_argument("--input", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    with args.output.open("a", encoding="utf-8") as out:
        out.write(summary(json.loads(args.input.read_bytes()), args.input.parent))
