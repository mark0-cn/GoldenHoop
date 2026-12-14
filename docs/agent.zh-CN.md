# 沙箱里的命令由谁执行？

[English](agent.md) · [运行第一条命令](getting-started.zh-CN.md#first-sandbox) · [常见问题](troubleshooting.zh-CN.md)

你在控制台点「执行」，或用 SDK 提交一条命令后，服务器上的后台服务（worker）把任务交给沙箱里的 `goldenhoop-agent`。它负责启动程序、读写工作区文件、收集输出和清理子进程。给 AI 助手接入工具时，直接用 [MCP 或 SDK](agent-workspaces.zh-CN.md) 操作沙箱即可。

## 怎样知道命令真的成功了？

在已经[连接服务](clients.zh-CN.md#connect)的电脑上，找一个运行中的测试沙箱。下面的例子需要 CLI、Bash 和带 `/bin/echo` 的镜像。按提示输入沙箱 ID。

```bash
read -rp 'Sandbox ID: ' sandbox
goldenhoop exec "$sandbox" -- /bin/echo ready
```

正常情况下，你会看到 `ready`，命令的退出码为 0。需要程序判断结果时，可以使用 `exec --json`，同时检查执行状态、退出码和实际输出。网络中断时先[查询原来的执行](clients.zh-CN.md#outcomes-retries-and-observation)，远端程序可能还在运行。

- **管道、重定向为什么没生效？** `--` 后面的参数会原样交给程序。需要 shell 语法时，明确指定 `/bin/sh -c`，例如 `goldenhoop exec "$sandbox" -- /bin/sh -c 'pwd > /workspace/location.txt'`。
- **怎么保留上一次切换的目录？** 打开[终端会话](sessions.zh-CN.md)。在同一个终端里运行的命令可以共享当前目录和环境变量。普通管道可以关闭标准输入。使用伪终端（PTY）时可以调整窗口大小，标准输出和错误输出会合并。
- **怎么让几段代码共用变量？** 如果服务已启用[代码上下文](code-languages.zh-CN.md)，在同一个解释器中运行。解释器返回的成功或异常状态，要看本次代码运行的结果。
- **任务完成后文件放哪儿？** 沙箱内的工作目录是 `/workspace`。文件接口一次最多传输 16 MiB，列目录最多返回 1000 个条目。要长期保留的内容，请在终止沙箱前[下载或保存为结果文件](artifacts.zh-CN.md)。

## 同一时间能运行几条命令？

| 环境 | 命令如何运行 | 遇到等待时先检查 |
| --- | --- | --- |
| 本机 Docker 容器 | 同一沙箱内的普通命令和交互会话依次执行。不同沙箱可以并行。 | 是否已有一个终端或长时间运行的命令占用了这个沙箱。 |
| 使用独立任务组的 Firecracker 虚拟机 | 每条命令有单独的资源控制组，最多并行 4 条。 | 虚拟机是否通过了独立任务组检查，资源是否用满。 |
| 代码上下文 | 最多使用 4 个独立的解释器账号。每个解释器保留自己的变量，大家共享工作区和资源额度。 | 是否有已经用完却还没关闭的上下文。 |

如果两项任务需要完全独立的目录和进程，可以在支持的服务上使用[子沙箱](isolated-sessions.zh-CN.md)。

## 输出断了，或者输入没有回复

worker 会先把执行事件保存到沙箱之外，再通知 Agent 释放相应的缓存。重新连接时，从上次已读的位置续读。Agent 的输出缓存有大小限制，完整的历史记录应通过[执行结果和事件接口](control.zh-CN.md#execution-and-recovery)读取。

给终端发送输入时，保存每次输入的序号。只送达了部分内容时，结果可能显示 `unknown`。先按[输入序号查询处理情况](sessions.zh-CN.md#input-control)，避免把同一段内容输入两遍。

命令超时或被取消时，Agent 还要结束它启动的子进程。如果无法确认子进程都已停止，worker 会终止整个沙箱。保留沙箱 ID，查看[诊断记录](diagnostics.zh-CN.md#check-an-installation)和 `cleanup` 状态。

## 管理员需要了解的运行条件

普通命令使用 UID 和 GID 1000，清空附加用户组和继承的环境变量，只设置运行所需的基本变量。命令没有有效的 Linux 特权，运行时还会禁止程序通过执行文件获得新权限。

- **进程与文件**。运行环境需要独立的进程空间、只读根文件系统、专用的运行目录和工作区，并限制 CPU、内存和任务数。文件接口只在工作区内操作，写文件时原子替换，拒绝通过符号链接越界或导出硬链接。程序仍能按自身权限读取沙箱镜像里的系统文件。
- **通信**。本机 Docker 的 worker 通过受控的容器执行通道发送有大小限制的 JSON 请求。Agent 使用 `/run/goldenhoop` 下的 Unix 套接字，目录和套接字由 root 持有，权限分别为 `0700` 和 `0600`。无需开放 Agent 的 TCP 端口。Docker 管理套接字和平台令牌都留在服务器端。
- **服务权限**。受信任的管理进程只保留 `SETUID`、`SETGID`、`KILL`、`CHOWN`、`FOWNER`、`DAC_OVERRIDE`，用来切换身份、操作工作区文件和清理子进程。启动环境标记用于避免误在服务器上直接运行 Agent。真正的隔离由容器或虚拟机提供。
- **虚拟机任务**。启用独立任务组后，Agent 按每条命令的资源控制组清理进程。如果任务接口缺失或归属发生变化，会停止相应操作，避免影响使用同一账号运行的其他命令。

<a name="actual-backend-test"></a>

## 在测试服务器上检查 Agent

开发者可以在装有 Docker、Python 3 和构建工具的 Linux 测试服务器上，进入源码根目录运行以下命令。`goldenhoop-agent:test` 用作本次测试镜像标签，请在空闲的测试环境中使用。

```bash
docker build -f images/agent/Dockerfile -t goldenhoop-agent:test .
python3 -B tests/agent_contract.py --image goldenhoop-agent:test --runtime runc
```

上面的命令检查 runc 开发环境。要检查 gVisor，先在 Docker 中注册 `runsc`，再把最后一个参数改成 `runsc`。检查输出的 JSON 中的运行时、进程、文件、网络和清理结果。需要把结果保存到文件时，可给测试命令加 `--output` 和输出路径。更多测试条件见[运行环境和功能对照表](runtime-capabilities.zh-CN.md)。
