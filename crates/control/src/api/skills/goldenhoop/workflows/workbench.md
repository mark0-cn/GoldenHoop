# 统一沙箱

1. 已配对项目按 [MCP 说明](../references/mcp.md)使用 sandbox_connect，确认返回的身份和授权后直接使用项目工具。绑定单个运行实例的 MCP 按工具清单里的 `sandbox_id` 调用 `sandbox_get`，核对 ID 和 running 状态。用户同时指定固定 ID 时还需用 `sandbox_binding` 传入 logical_id 和限定的 sandbox_id 核实绑定。无法核实时停止。不绕道查询全局信息。其他客户端先核对 `capabilities`，有全局授权时再读取 `sandbox_catalog` 和 `sandbox_inventory`。
2. 使用普通客户端且已有固定 ID 时用 `sandbox_binding`，参数名为 `logical_id`。停止的文件项目通过 `sandbox_lifecycle` 提交 open，已休眠桌面用 resume。传入最近一次读到的 generation 和 sandbox_id。异步唤醒需要等到 running，并确认新一代运行实例。发现用户指定的实例发生变化时先核对授权。
3. 需要新建时，用 `sandbox_launch` 的 spec 指定 environment、persistence、desktop、network 和普通变量，另给唯一 key。沿用原始请求重试。只选择 ready 的环境。开启图形显示需要 desktop 能力，已运行的兼容沙箱用 display，操作后的 sandbox_id 必须不变。memory 需要 desktop=true 和目录中当前版本的 hibernate=true。基础 Linux 桌面要求离线。Windows 仅使用账号和模板允许的联网方式。普通图形环境用 files 保存项目和缓存。
4. 配对 MCP 的文件工具直接使用相对 project_root 的路径，例如 `src/main.rs`。原始文件 API 和普通 MCP 的路径相对 `/workspace`，操作 `/workspace/project` 中的同一文件时传 `project/src/main.rs`。可休眠基础桌面的默认工作目录为 `/workspace`。用 `sandbox_exec` 运行参数数组，连续任务用 session_open 等会话工具。确认命令终态、退出码和制品内容。启动命令是用户授权的代码，不能自动执行仓库提供的初始化钩子。
5. `sandbox_variables` 需要 logical_id 和包含 generation、sandbox_id、expected_revision、variables 的 spec。只更新普通值。任务值优先于沙箱值和模板默认值。已有进程继续使用原值。敏感凭据由用户在服务端授权和绑定，客户端只能使用代理地址。不得打印令牌。
6. 保留文件的项目可用 save 保存版本，用户要求释放时用 close 保存并停止。保留状态的桌面用 hibernate，等待 hibernated。仅在有对应权限时执行。受限 MCP 无权保存整个项目时请明确说明，并提示所有者点击保存版本。遇到 409 重新读取绑定和状态，不把旧动作转发给替换后的实例。

可用 [HTTP](../references/http.md)、[Python](../references/python-sdk.md)、[Rust](../references/rust-sdk.md) 或 [TypeScript](../references/typescript-sdk.md) 访问同一资源。

## QEMU 环境

- 先查 `environment_list` 或 `sandbox_catalog`。只选择已发布且 ready 的确切环境版本。没有可用版本就停止，不能代用户导入或发布磁盘，也不能切换成 Linux 容器。
- 仅桌面镜像要求 desktop=true。按用户意图选择 temporary、project_disk=true 时的 files、hibernate=true 时的 memory 或服务明确支持的 machine。files 只保留 GH-Projects 独立盘，系统盘和公共桌面会重置。workspace_mib 指定盘容量，省略时默认 16 GiB。memory 在到期前用 sandbox_lifecycle 提交 hibernate，核实状态为 hibernated、sandbox_id 为空。待用户授权 resume 后核对原固定 ID、新的 generation 和运行 ID。仅桌面环境不提供通用命令或任意路径文件工具。managed=true 的 Windows 可选 files，使用项目相对路径操作，终端选 powershell.exe。不要把本机路径或 Linux shell 命令当成 Windows 命令。
- 读取本次绑定的 `vm_status`。虚拟机 `machine=running` 和显示 `display=verified` 都不能证明用户已经登录。需要执行命令时，等待运行状态为 running、`guest=agent_ready`，并检查授权和目标程序。仅有 `guest_agent_connected` 表示 QEMU 客体代理在线。缺少状态时重新核实，重启后丢弃旧的就绪信息，不重复提交创建请求。
- 受管环境的 files 在释放前核对项目版本和制品。machine 保留系统盘，不保存运行中的内存。restart 会中断工作，先取得用户确认，再核对同一代实例和系统就绪状态。
