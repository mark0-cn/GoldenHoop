# 按现象排查问题

[English](troubleshooting.md) · [手册首页](README.zh-CN.md)

先找到出错的那一步。向导在 **Linux 服务器** 上运行，浏览器、SDK 和命令行可以在另一台电脑上使用。两台机器上的 `127.0.0.1` 各自指向本机。

| 现象 | 先看这里 |
| --- | --- |
| 找不到手册提到的菜单、向导提示缺少依赖 | [安装与版本](#install) |
| 网页打不开、令牌被拒绝 | [访问地址和权限](#connection) |
| 创建失败、镜像找不到、终端没输出 | [运行时和镜像](#runtime) |
| 桌面不可用、恢复不了 | [桌面和休眠](#desktop) |
| 节点已经 Ready，任务却无法运行 | [集群](#cluster) |
| 命令超时、删除后名额没恢复 | [查找原任务](#cleanup) |

<a name="install"></a>

## 安装菜单跟手册不一样

核对向导顶部的版本和[下载页](download.zh-CN.md)。发布版和开发版的菜单可能不同。只看到管理中心，通常说明这台机器已经安装过。选 **查看连接** 找到原服务，或选 **添加或移除组件 → 添加安装**。

- 提示依赖缺失时，按 **D** 查看当前安装方式需要哪些软件。比如普通沙箱用 `runsc`，桌面用 KVM，接入已有集群用 `kubectl`。
- 离线包校验失败时，确认安装器和离线包来自同一个版本。Ubuntu 系统依赖包还要匹配系统版本和部署方式。核对[离线清单](download.zh-CN.md#offline)后按 **S** 重选。
- 提示端口被占用时，在服务器上用 `sudo ss -lntp` 查监听进程。先确认是否已有服务在运行，再决定连接原服务还是调整部署位置。

### 下载中断

出现 `curl: (28)`、`(56)` 或 `(92)` 时先看文件名。若失败的是安装脚本或 `SHA256SUMS`，请重新运行[完整的下载和校验命令](download.zh-CN.md#installer)。若在下载组件时断线，选择 **修复后重试** 或重新运行同版向导。看到 **N** 时，可以[测速或添加镜像](interactive-installation.zh-CN.md#downloads)。按 **S** 可改用本地离线包。

<a name="connection"></a>

## 打不开控制台，或提示令牌错误

在服务器上选 **管理中心 → 查看连接**，确认端口。向导安装的普通沙箱通常是 `18080`，桌面是 `17892`。集群请使用安装结果中的地址。
在**服务器**上访问下面的地址，按实际情况换端口。这一步检查 API 进程能否响应。

```bash
curl -i --noproxy '*' http://127.0.0.1:18080/livez
```

看到 `204` 说明 API 有响应。若连接被拒绝，请先看[服务状态与日志](#logs)。旧版本没有这个接口时，可使用带令牌的 `/healthz` 或 `goldenhoop doctor`。

- 服务器能访问而 Windows 打不开时，检查 [SSH 转发窗口](getting-started.zh-CN.md#console)是否还在运行。若本地端口冲突，把 `-L` 后的第一个 `18080` 换成 `28080`，浏览器也改用 `http://127.0.0.1:28080/console/`。远端端口保持原值。
- 网页路径是 `/console/` 或 `/desktop/`。SDK 只填根地址。`401` 常见于令牌过期、复制了变量名或用了另一套服务的令牌。`403` 表示需要核对[密钥权限和使用范围](operations.zh-CN.md#tokens)。

<a name="runtime"></a>

## 能登录，但创建沙箱失败

在[配置好客户端](clients.zh-CN.md)的终端运行下面两条只读命令。

```bash
goldenhoop doctor
goldenhoop profiles
```

| 看到什么 | 怎么处理 |
| --- | --- |
| `worker_ready` 为 `false` | 负责启动沙箱的 worker 还没就绪。检查服务日志和数据库连接。 |
| 想用的运行时没有显示 `available` | 查看同一行的 `reason`。Docker 主机可运行 `sudo docker info --format '{{json .Runtimes}}'`，确认列出了 `runsc`。 |
| 找不到镜像 | 在控制台的 **镜像与模板 → 使用过的镜像** 里选择已验证的镜像。让管理员确认它仍在实际执行任务的主机上。 |
| 超出配额 | 查看[当前用量和上限](operations.zh-CN.md#quota)，检查是否还有正在释放的沙箱。集群还要检查节点可用容量。 |
| 终端没有输出 | 打开该沙箱的 **执行日志**。确认使用的镜像有 `/bin/sh` 和命令所需程序。命令可能仍在执行，先查原记录。 |

<a name="desktop"></a>

## 桌面打不开或恢复不了

在桌面服务器运行 `sudo /usr/local/bin/goldenhoop-desktop doctor`。首次安装时可按 **D** 查看系统版本、KVM 权限和磁盘空间。新装需为 `/opt` 留出 3 GiB、`/var/lib` 留出 12 GiB。

- **没有「创建云电脑」按钮**。先确认当前连接的是桌面实例。若只有 `kubernetes-gvisor`，请查找独立的[桌面地址和令牌](desktop.zh-CN.md#windows)。若有 `local-firecracker` 但缺少 `memory_snapshot`，说明休眠能力还未就绪。检查桌面运行环境和磁盘速度，查看 `sudo journalctl -u goldenhoop-desktop-worker -n 50`。
- **Windows 显示 `ERR_CONNECTION_REFUSED`**。先在桌面服务器运行 `curl --noproxy '*' -fsS -o /dev/null -w '%{http_code}' http://127.0.0.1:17892/desktop/`。若返回 `200`，在运行浏览器的电脑上重新建立 [SSH 转发](desktop.zh-CN.md#windows)，保持终端打开。
- **连接链接失效**。重新打开桌面操作页，输入原工作区 ID，点 **查看状态 → 连接桌面**。每条链接只能用一次。
- **一直显示正在休眠**。关闭所有观看这个桌面的标签页，检查磁盘空间和服务日志。用原工作区 ID 查询到「已休眠」后再恢复。
- **恢复后网站打不开**。先在[桌面联网设置](agent-workspaces.zh-CN.md#桌面联网和浏览器)里重新授权。恢复时工作区 ID 不变，运行桌面的沙箱已经换了。
- **不记得工作区 ID**。在桌面实例的控制台打开 **云电脑**，用已有列表查找。详见[休眠和恢复](desktop.zh-CN.md#resume)。

<a name="cluster"></a>

## 集群节点就绪，任务仍然失败

先核对 kubeconfig 和 context。在目标集群有读取权限的终端运行以下命令。

```bash
kubectl config current-context
kubectl get nodes -o wide
kubectl get runtimeclass
```

`Ready` 表示 Kubernetes 已接纳节点。再检查节点上负责运行沙箱的服务、到 worker 的双向 TLS 连接和运行时配置。gVisor 要核对 `runsc-loopback`，Kata 要核对虚拟化和网络插件，Firecracker 要核对节点池、KVM 和磁盘镜像。最后按[集群验证步骤](kubernetes-installation.zh-CN.md#verify-the-installation)完成一次文件读写和执行。

<a name="cleanup"></a>

## 断线后怎样确认任务和名额？

保留原沙箱 ID 和操作 ID。把下面的占位文字换成实际 ID。有操作 ID 再执行第二条。有诊断权限且运行时支持时，可执行第三条。

```bash
goldenhoop get SANDBOX_ID
goldenhoop doctor --sandbox SANDBOX_ID --operation OPERATION_ID
goldenhoop diagnostics SANDBOX_ID
```

- 命令等待超时后，远端可能还在执行。先[查这次执行的结果](clients.zh-CN.md#outcomes-retries-and-observation)。还没拿到 ID 时，用原来的请求和请求键重试。
- 删除后，系统确认资源已释放才会恢复名额。`cleanup` 显示 `complete` 表示处理完成。遇到 `unknown`，让 worker 继续访问原数据库和运行环境，以便核实资源是否还在。

<a name="logs"></a>

## 在哪里查看日志？

在服务器上打开 **管理中心 → 服务状态与日志**。也可以按安装方式选下面的一条，在服务器终端运行。

| 安装方式 | 查最近 80 行 |
| --- | --- |
| 向导安装的 Docker | `sudo docker compose -p goldenhoop-managed --project-directory /var/lib/goldenhoop-installer/docker logs --tail 80` |
| 本机桌面 | `sudo journalctl -u goldenhoop-desktop-api -u goldenhoop-desktop-worker -n 80` |
| 向导新建的 K3s 控制节点 | `sudo journalctl -u goldenhoop-k3s -n 80` |
| 手动安装的 systemd 服务 | `sudo journalctl -u goldenhoop-api -u goldenhoop-worker -n 80` |

需要长期监控或查看 CPU 和内存用量时，参见[服务诊断](diagnostics.zh-CN.md)。

需要请管理员帮忙时，提供版本、时间、安装方式、出错步骤和相关 ID。先遮住令牌、密码、私钥、加入文件内容和内部地址。
