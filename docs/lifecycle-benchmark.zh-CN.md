# 安装后的 gVisor 沙箱要多久才能开始工作？

[English](lifecycle-benchmark.md) · [手动压测和历史结果](performance.zh-CN.md)

从发出创建请求，到能在沙箱里读写文件，中间要等多久？看报告里的 **`verified_agent_ready_ms`**。在下方的[一次实测](#verified-run)中，串行创建请求的响应时间中位数约为 2 毫秒，第一次成功写入并读回文件的时间中位数约为 287 毫秒。从客户端出发，这两个时间点回答的是不同问题。

## 这次测试怎样运行？

单机安装工作流先构建并检查候选安装包，把 API 和后台服务（worker）安装为 systemd 服务。通过[单机安装验收](single-host-installation.zh-CN.md)后，测试程序使用同一套已安装的程序，通过公开 API 操作真实的 `local-gvisor` 沙箱。

开始计时前，服务器已加载镜像，两个服务也已经运行过一次沙箱。基准测试另做 2 次有记录的预热，再分别测量串行和并发两组，每组默认各 20 次。每次都新建沙箱，分配 1 个逻辑 CPU、256 MiB 内存和最多 128 个 PID。

每个客户端先写入 16 字节的随机值，读回并核对，然后运行一条 Python 命令修改文件。测试检查命令结果和修改后的内容，最后删除沙箱并核实资源已释放。工作负载不访问网络，也不从预热池领取沙箱。并发数限制的是同时进行的完整生命周期，包括查询和回收，各个创建请求的发出时间可以不同。[查看测试程序](../tests/single_host_benchmark_contract.py)

## 每个计时项都包含什么？

客户端使用单调时钟，每 120 毫秒轮询一次。前三项从同一次创建请求发出前起算，因此不能相加。

| 字段 | 计时结束的条件 |
| --- | --- |
| `create_ack_ms` | `POST /v1/sandboxes` 返回 HTTP 202，服务已受理请求 |
| `create_operation_ms` | 客户端观察到创建操作成功，沙箱状态为 `running` |
| `verified_agent_ready_ms` | 通过认证的来宾文件接口首次写入并读回正确内容 |
| `command_complete_ms` | 从提交命令前算起，直到观察到最终执行结果。退出状态和文件修改效果另行核对 |
| `collection_complete_ms` | 从提交删除请求前算起，直到 API 显示清理完成、原容器已消失，并且找不到具有原 PID 和启动时间的进程 |

命令执行后、回收前，测试还会对原容器采一次 `docker stats`，记录当时宿主机看到的 CPU、内存、I/O 和 PID 使用情况。单次采样无法给出来宾的峰值。内存和 PID 的统计口径见 [Docker 文档](https://docs.docker.com/reference/cli/docker/container/stats/)，不同生命周期计时边界的比较可参考 [OpenSandbox 的测量方法](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/architecture/fast-sandbox/performance.md)。

## 怎样读一份候选版本报告？

1. 在目标提交的发行验收中下载 `single-host-benchmark`。同一台执行机另有一份 `single-host-install` 功能验收记录。涉及单机安装的普通 PR 可能只运行较少的样本。
2. 先查看各组的 `failures` 和 `unconfirmed_collection`。失败和清理未确认的原始样本也保存在报告里，可按 `phase`、`error` 和 `cleanup_error` 定位。若回收仍未确认，先[检查原沙箱资源](troubleshooting.zh-CN.md#cleanup)。
3. 分开比较串行和并发。p50 和 p95 只取成功样本，将耗时升序排列，取样本数乘以 50% 或 95% 后向上取整对应的那一项。20 个成功样本的 p95 即第 19 项。
4. 引用结果时一并保留原始样本、源提交、安装包和镜像摘要、CPU、内存、系统与内核版本，以及 Docker 和 runsc 版本。用这组结果估算预载镜像下的单机延迟。拉取镜像所需时间、可持续吞吐量以及 Kubernetes 或 KVM 环境的性能需要单独测量。

<a name="verified-run"></a>

## 一次通过验收的实测

提交 `03c8fc1` 的执行机为 x86-64，提供 4 个 CPU 和 16.46 GB 内存，运行 Ubuntu 24.04.5、Linux `7.0.0-1018-aws`、Docker 28.0.4 和 runsc `release-20261123.2`。两次预热均通过，串行与并发各 20 次全部成功，所有原容器均已回收。[原始报告](../tests/fixtures/milestone-receipts/m6-installed-gvisor-benchmark-46633913057.json)

| 耗时（毫秒） | 串行 p50 / p95 | 4 个客户端并发 p50 / p95 |
| --- | ---: | ---: |
| 创建请求已受理 | 1.953 / 2.309 | 3.025 / 4.645 |
| 创建操作完成 | 249.875 / 251.322 | 257.101 / 267.109 |
| 首次文件读写核验成功 | 286.870 / 290.664 | 325.110 / 358.866 |
| 命令执行完成 | 370.729 / 493.542 | 384.177 / 500.106 |
| 确认资源释放 | 261.896 / 263.186 | 148.045 / 271.589 |
