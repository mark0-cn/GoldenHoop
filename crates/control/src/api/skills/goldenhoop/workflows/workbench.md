# 统一沙箱

1. 已配对项目按 [MCP 说明](../references/mcp.md)使用 sandbox_connect，确认返回的身份和授权后直接使用项目工具。绑定单个运行实例的 MCP 按工具清单里的 `sandbox_id` 调用 `sandbox_get`，核对 ID 和 running 状态。用户同时指定固定 ID 时还需用 `sandbox_binding` 传入 logical_id 和限定的 sandbox_id 核实绑定。无法核实时停止。不绕道查询全局信息。其他客户端先核对 `capabilities`，有全局授权时再读取 `sandbox_catalog` 和 `sandbox_inventory`。
2. 使用普通客户端且已有固定 ID 时用 `sandbox_binding`，参数名为 `logical_id`。停止的文件项目通过 `sandbox_lifecycle` 提交 open，已休眠桌面用 resume。传入最近一次读到的 generation 和 sandbox_id。异步唤醒需要等到 running，并确认新一代运行实例。发现用户指定的实例发生变化时先核对授权。
3. 需要新建时，用 `sandbox_launch` 的 spec 指定 environment、persistence、desktop、network 和普通变量，另给唯一 key。沿用原始请求重试。只选择 ready 的环境。开启图形显示需要 desktop 能力，已运行的兼容沙箱用 display，操作后的 sandbox_id 必须不变。memory 仅适用于标有 hibernate 的离线基础桌面。普通图形环境用 files 保存项目和缓存。
4. 配对 MCP 的文件工具直接使用相对 project_root 的路径，例如 `src/main.rs`。原始文件 API 和普通 MCP 的路径相对 `/workspace`，操作 `/workspace/project` 中的同一文件时传 `project/src/main.rs`。可休眠基础桌面的默认工作目录为 `/workspace`。用 `sandbox_exec` 运行参数数组，连续任务用 session_open 等会话工具。确认命令终态、退出码和制品内容。启动命令是用户授权的代码，不能自动执行仓库提供的初始化钩子。
5. `sandbox_variables` 需要 logical_id 和包含 generation、sandbox_id、expected_revision、variables 的 spec。只更新普通值。任务值优先于沙箱值和模板默认值。已有进程继续使用原值。敏感凭据由用户在服务端授权和绑定，客户端只能使用代理地址。不得打印令牌。
6. 保留文件的项目可用 save 保存版本，用户要求释放时用 close 保存并停止。保留状态的桌面用 hibernate，等待 hibernated。仅在有对应权限时执行。受限 MCP 无权保存整个项目时请明确说明，并提示所有者点击保存版本。遇到 409 重新读取绑定和状态，不把旧动作转发给替换后的实例。

可用 [HTTP](../references/http.md)、[Python](../references/python-sdk.md)、[Rust](../references/rust-sdk.md) 或 [TypeScript](../references/typescript-sdk.md) 访问同一资源。
