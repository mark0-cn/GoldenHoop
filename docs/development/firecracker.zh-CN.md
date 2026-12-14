# Firecracker 中断后，如何确认找回了原来的虚拟机？

[English](firecracker.md) · [单机安装](../firecracker-installation.zh-CN.md) · [在 Kubernetes 上部署](../kubernetes-firecracker.zh-CN.md)

管理进程重启后，最先要查的是原虚拟机是否还在运行。进程号可能被复用，原目录也可能已被重新创建。负责恢复的程序要把持久化记录与 Linux 内核当前报告的身份逐一比对，才能接管、发送信号或释放资源。

这篇说明供维护[原生驱动](../../crates/firecracker)、[来宾初始化程序](../../crates/guest-init)和[沙箱内 agent](../../crates/agent)的开发者使用。只想继续使用上次的桌面，可以直接看[休眠和恢复](../desktop.zh-CN.md#resume)。

<a name="installation-and-generation-identity"></a>

## 管理器重启时，要核对哪一代实例？

一次安装有持久化的所有者记录和私有挂载命名空间。沙箱的每一代运行实例都有自己的记录。恢复时需要把原来的命名空间、虚拟机、控制组（cgroup）、jailer 隔离目录以及卷租约对应到同一代实例。

| 看到的情况 | 处理方式 |
| --- | --- |
| 管理器崩溃或暂时无法连接 | 保留原记录。状态可以暂时是 `unknown`，等能观察到原实例后再判断。此时另起一代可能让两台虚拟机同时运行 |
| 找到了同名目录或相同 PID | 对照这一代的回执和当前内核对象，确认身份后再操作。[查看安装后的恢复过程](../firecracker-installation.zh-CN.md#how-the-installed-supervisor-recovers) |
| 准备永久停止这套服务 | 先确认原虚拟机已退出，挂载和租约都已回收，相关文件描述符已移除，最后才释放挂载命名空间 |
| 准备更换 supervisor | 先排空任务并核对版本兼容性。新配置发布成功后，还要单独检查原工作负载的数据是否完整。[升级管理程序](../firecracker-installation.zh-CN.md#upgrade-the-installed-supervisor) · [发行验收](release.zh-CN.md) |

<a name="guest-authority-and-capture"></a>

## 创建快照时，怎样确认来宾系统真的静止了？

暂停虚拟机监控程序（VMM）只能让虚拟 CPU 停下来。要判断文件系统是否一致、正在运行的任务能否继续，控制器还需要来宾系统提供证据。

1. 对照快照类型、源沙箱和实际启动的那一代实例。命令和会话的生命周期绑定在原来宾的任务范围内。
2. 检查任务冻结和文件系统静止的回执。回执里的本次启动身份、操作 ID 和实例代次都要匹配，现场的任务与文件系统状态也要一致。
3. 可变的虚拟机运行状态与发布后不可变的快照内容分开存放。捕获出错时，解冻或回收原实例，并确认结果。
4. 如果控制器在中途退出，重启后接着处理原捕获任务。替代虚拟机的内容无法证明旧任务已完成。独立根磁盘副本与模板引用的处理见[存储与回收](storage.zh-CN.md)。

<a name="memory-restoration-and-collection"></a>

## 恢复内存后，怎样确认旧实例已经释放？

恢复前，核对来宾配置、VMM 配置、不可变的快照内容，以及捕获时记录的来源与操作权限。通过公开接口恢复时，必须先按记录中的身份确认源实例已回收。恢复目标拥有独立的控制面身份和运行时身份。如果启动答复丢失，继续核对同一次恢复请求，避免再次创建目标。

只有本机实际完成一次来宾恢复并确认探测资源已释放，才能对外提供 `MemorySnapshot` 能力。创建和恢复的请求条件分别见[快照 API](../public-snapshot-api.zh-CN.md)和[恢复内存快照](../public-snapshot-restoration.zh-CN.md)。

验证对外提供的能力时，在真实 KVM 上观察原实例恢复和最终回收。单元测试、组件测试和单独调用管理器只能说明各自覆盖的部分。可对照[已保留的分阶段验收](verification.zh-CN.md#retained-acceptance-by-milestone)和[各项 Firecracker 检查](../../.github/workflows)。

<a name="does-a-desktop-survive-the-checkpoint"></a>

### 怎样证明桌面延续了原来的工作？

`desktop-continuation` 单独启动一个 `microvm-desktop` 来宾，同时运行两条命令。一条启动 X 显示服务和编辑器，在窗口中留下尚未保存的文本。另一条在内存里保存并打印一个随机值，每次启动还会往磁盘写一条记录。

回收源虚拟机后，测试重新连接这两次执行，读取并修改原来的编辑器窗口，核对随机值，并确认磁盘上只有一次启动记录。这样能发现「窗口重新打开了，但命令其实又跑了一次」的问题。

两轮休眠和恢复共涉及同一工作区的三代实例。测试对照浏览器输入、GTK 编辑缓冲区和 X11 指针位置，并让 Rust 与 Python 客户端并发请求休眠和恢复，逐代核实只创建了一台虚拟机。查看 CI 的 `firecracker-desktop` 附件，核对结果、实际观察值和最终清理状态。`memory-public` 只测命令续跑，模拟显示器返回的画面也无法证明这些桌面操作已通过。

开启桌面功能后，浏览器通过[需要认证的桌面网关](../control.zh-CN.md#desktop-workspace-bindings)连接。来宾没有网卡，worker 连接指定 VMM 的 Unix 套接字，来宾初始化程序核对当前代次后只向本机显示服务转发。宿主机无需监听 VNC 的 TCP 端口。公开调用示例见[桌面 SDK](../clients.zh-CN.md#desktop-sdk)。
