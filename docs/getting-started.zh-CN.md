# 第一次使用 GoldenHoop

[English](getting-started.md) · [手册首页](README.zh-CN.md)

你可以在浏览器里运行第一条命令，下载一个文件，最后把试用的沙箱删掉。已经有服务时，请向管理员要地址、令牌和可用的镜像名称。

**正在用 v0.1.0-beta.3？** 这一版选 **2 普通沙箱**，需要事先准备 Docker 和 gVisor，安装后用 [Python 或 Rust 验证](quickstart.zh-CN.md#managed-service)。下文的网页控制台适用于提供此功能的新版服务。

| 你现在有什么？ | 从哪一步开始？ |
| --- | --- |
| 一台空闲的 Linux 服务器 | [安装单机沙箱](#install) |
| 管理员给你的服务地址和令牌 | [打开控制台](#console) |
| 想在 Windows 上打开一台 Linux 云电脑 | [连接可休眠桌面](desktop.zh-CN.md) |
| 想让程序或 AI 助手操作沙箱 | [选择 SDK 或命令行](clients.zh-CN.md) · [连接 MCP](agent-workspaces.zh-CN.md#接入-mcp) |

<a name="install"></a>

## 1. 在 Linux 服务器上安装

先[核对下载版本](download.zh-CN.md)。如果你下载的版本还没有网页控制台，可以[试用包含控制台的开发版](download.zh-CN.md#development)。服务器需要 Linux x86-64 和管理员权限。普通沙箱可以在没有 KVM 的机器上运行。

1. 在**服务器**上启动向导，选 **单机沙箱**。Ubuntu 22.04 和 24.04 联网时，向导可以安装缺少的 Docker、Compose 和 gVisor。
2. 看一遍将要安装的软件、端口和数据目录。已有 Docker 服务时，特别留意向导是否需要修改配置并重新加载 Docker。确认后开始安装。
3. 等向导报告沙箱能正常写文件、执行命令、读回内容和释放资源。记下控制台地址和令牌文件位置。如果检查失败，按[运行时排查](troubleshooting.zh-CN.md#runtime)处理。

准备装到集群或内网？先看[其他安装方式](interactive-installation.zh-CN.md#start-installer)。

<a name="console"></a>

## 2. 在自己的电脑上打开控制台

浏览器和服务在同一台机器上时，直接打开安装结果里的控制台地址。管理员给了 HTTPS 地址时，在服务根地址后加 `/console/`。

如果你在 Windows 上，服务器给出的地址却是 `127.0.0.1`，这个地址指向**服务器自己**。在 Windows PowerShell 里运行下面的命令。把 `user@linux-host` 换成你登录服务器用的用户名和主机名。

```powershell
ssh -N -L 127.0.0.1:18080:127.0.0.1:18080 -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 user@linux-host
```

登录后保持这个窗口打开。命令一直等待是正常的。在这台 Windows 电脑的浏览器里打开 [http://127.0.0.1:18080/console/](http://127.0.0.1:18080/console/)。

在「实例 API 令牌」一栏粘贴令牌，点 **连接实例**。自己安装的单机沙箱，管理员可以在服务器的 `/var/lib/goldenhoop-installer/docker/.env` 找到 `GOLDENHOOP_API_TOKEN`。只取等号右侧的值。多人使用时，[为其他人单独发放密钥](operations.zh-CN.md#tokens)。

看到「运行概览」就说明已经连上。示例使用演示数据。用 **当前沙箱** 和 **运行中** 筛选任务。遇到失败时选 **需关注**，查看失败原因和执行日志。刷新网页后要重新输入令牌。

![控制台的运行概览和右上角的创建沙箱按钮](site/console-overview.png)

<a name="first-sandbox"></a>

## 3. 创建一个沙箱

刚按上面步骤安装好，可以直接复用安装时验证过的镜像。它决定了沙箱里有哪些程序。

有以下两种方法，任选一种。

- 在左侧点 **镜像与模板**，找到「使用过的镜像」。在运行时为 `local-gvisor` 的验证镜像旁点 **再次使用**。
- 如果是管理员提供的服务，可以直接点 **创建沙箱**。选择管理员指定的运行时，填入管理员给的镜像名称或完整的 `sha256:…`。可选项取决于这台服务器。

留意有效期。填 `600` 表示最多运行 10 分钟。确认资源用量在页面给出的范围内，点 **创建并等待就绪**。

![创建沙箱时选择运行时、镜像、CPU、内存和有效期](site/console-create.png)

创建窗口的截图使用可信代码演示环境，所以显示的是 `local-runc-dev`。按本文安装的单机沙箱应使用 `local-gvisor`。

进入 **沙箱**，找到刚创建的那一行。等状态变成「运行中」，记下它的 ID。若列表为空或创建失败，先查[镜像与运行时](troubleshooting.zh-CN.md#runtime)。

## 4. 运行命令，下载文件

在这个沙箱旁点 **终端**，粘贴下面这一行，点 **执行**。示例要求镜像带有 `/bin/sh` 和 `cat`。

```sh
echo ready > /workspace/hello.txt && cat /workspace/hello.txt
```

![终端执行命令并显示 ready](site/console-terminal.png)

看到单独一行 `ready` 后，关闭终端，点 **文件**。下载 `hello.txt`，在自己的电脑上打开，内容应该也是 `ready`。

## 5. 释放沙箱

确认文件已经下载，点这个沙箱的 **更多 → 终止** 并确认。进入 **沙箱**，刷新列表，点沙箱 ID 查看 `state` 和 `cleanup`。分别显示 `terminated` 和 `complete` 时，这次试用就结束了。关闭浏览器只会断开连接，沙箱会运行到主动终止或到期。

下次想让服务替你保留文件，可以[保存任务结果](artifacts.zh-CN.md)。想把这次操作写进程序，可以[用代码运行同一个任务](clients.zh-CN.md)。
