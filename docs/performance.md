# Sandbox performance

[简体中文](performance.zh-CN.md)

How long does a new sandbox take to become usable? How many tasks actually finish when requests keep arriving? This benchmark exercises the public API of a single Linux host running `local-gvisor` and SQLite, with the agent image already loaded. The results describe that fixture, not a production capacity limit.

## Results

<!-- benchmark-results -->

The [live dashboard](https://mark0-cn.github.io/GoldenHoop/docs/performance.html) shows up to 12 successful manual baselines from the past 90 days. Each point is the median of five rounds at four concurrent clients: one series for per-round readiness p95, another for lifecycle throughput. Disconnected points indicate different host or runtime conditions. Open a run to download the original JSON with all samples and cleanup observations.

## Run a measurement

In [Checks and documentation](https://github.com/mark0-cn/GoldenHoop/actions/workflows/ci.yml), select **Run workflow** on `main`. Choose **quick** to inspect one run in Actions or **baseline** to update this dashboard. One installation serves all scenarios. Normal PRs, scheduled checks and releases do not start this suite.

| Scenario | Quick | Baseline |
| --- | --- | --- |
| Burst of complete lifecycles | 40 each at 1, 2 and 4 concurrent clients | Five rounds of 40 at 1, 2, 4 and 8 clients |
| Steady arrivals | 1 task/s for 60 seconds | 1, 2 and 4 tasks/s for five minutes each |
| Offline Agent task | 10 independent sessions of 10 steps | 50 independent sessions of the same 10 steps |

Readiness ends after a real file write and verified read through the sandbox API. Latency percentiles use successful samples. Always read them alongside failures and unconfirmed cleanup. Burst throughput counts successful, fully collected lifecycles per wall-clock second. For steady arrivals, the throughput numerator counts only tasks finished within the submission window; a full client queue counts as **not submitted**. Tasks finished while draining appear separately in the final success count. One Agent session runs all ten steps on one sandbox, including a code edit and test, and counts as one task.

## Compare runs and investigate CPU use

Compare the latest run with the median of the last three comparable baselines. A readiness p95 increase of both 20% and at least 50 ms, or a throughput decrease of 20%, is a prompt to investigate. These thresholds do not gate merges. For a release-to-release claim, run the revisions on equivalent hardware; a comparison of shared runners cannot establish causation.

To investigate a particular workload, select its optional flame graph when launching the benchmark. After the timed run, CI replays that workload for up to 120 seconds while sampling API and worker CPU separately. Frame width represents a share of that process's user-space CPU samples, not time waiting on Docker or SQLite. Graphs are tied to the run and commit shown; unavailable diagnostics do not alter the official timing. The [release acceptance benchmark](lifecycle-benchmark.md) is a separate measurement.

To inspect steady arrivals for the first time, select **quick + steady** on `main`. Read **CPU profile** in the Actions summary, then open **Artifacts → benchmark-quick-…** to download whichever of `api.svg` and `worker.svg` were generated. Choose **baseline** when you also want the results on the English and Chinese performance pages.

Each process must pass its own quality checks. For example, if more than half the API samples have unknown leaf frames, you can still open a qualifying worker graph. The summary names the affected process. In the same artifact, `report.json` lists empty stacks, unmapped addresses, missing function names and other causes under `profiling.diagnostics` for processes that failed the quality checks. A process or binary identity mismatch invalidates the entire capture. Raw stacks are never uploaded, so a graph cannot be recovered from an old run.
