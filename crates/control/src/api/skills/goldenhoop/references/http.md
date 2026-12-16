# HTTP 调用

所有路径都相对已核实的服务根地址。向该地址发送 Authorization Bearer 头。提交 JSON 的 Content-Type 为 application/json。为支持重放的创建、命令和删除请求分别设置 Idempotency-Key。请求断开时使用原键查询或重试，避免对未知结果启动第二个任务。

- 批处理和预热分别使用 POST v1/environments/{名称}/sandbox-batches 与 POST v1/environments/{名称}/sandbox-pools，只传 {"replicas": 2}，不能指定节点或镜像。
- GET v1/capabilities，GET v1/profiles。统一入口 POST v1/environments/{名称}/sandboxes，请求体 {} 或只包含 cpu_millis、memory_bytes、ttl_seconds。GET v1/operations/{id} 和 GET v1/sandboxes/{id} 确认状态。
- POST v1/sandboxes/{id}/commands，传 {"argv":["python3","--version"],"timeout_seconds":30,"max_output_bytes":65536}。GET v1/executions/{id}/events?after=0 读取 SSE 的 stdout 和 stderr，解码事件 data.data 的 Base64。GET v1/executions/{id} 核对状态、退出码和清理。
- PUT v1/sandboxes/{id}/files 写入 {"path":"input.txt","data_base64":"aGk="}。GET v1/sandboxes/{id}/files?path=input.txt&max_bytes=1048576 下载。大文件使用 SDK 校验分块。
- DELETE v1/sandboxes/{id} 后等待操作成功和 cleanup=complete。GET v1/workspaces/{id}/desktop-state 可确认桌面代次。
- 各类结构化输入见 技能包中的 `openapi.json`。网关专用环境名、概览和审计入口需先查能力，不能把单实例路由当成无条件可用。

交互应用使用 POST v1/sandboxes/{id}/interactive-previews，传入 port 和 ttl_seconds（1 到 600）。GET 同一路径列出授权，DELETE 同一路径加 /{link} 撤销授权并关闭连接。
管理员确认后可在原机恢复之前 POST v1/snapshots/{id}/fork。请求体包含 acknowledge_private_state=true 和 ttl_seconds。原请求超时后使用相同幂等键查询，新增副本才换键。逐一轮询 operation.id 并核对 sandbox.id。

## 开发工作区

仅在统一入口报告 dev_workspace 时使用。GET v1/dev-workspaces 返回当前授权可用的工作区、环境和联网模式。设 P 为 v1/dev-workspaces/{workspace_id}。

1. POST P/open，请求体为 {}。返回的 id 必须与原工作区一致，ready 必须为 true。用返回的 sandbox 核对沙箱 running。重试继续使用相同工作区。
2. 使用上方文件和命令接口。文件 API 路径写 project/相对路径。命令 cwd 为 /workspace/project，普通命令也会自动切换到该目录。所有下载依照项目联网策略，禁止改用本机安装。
3. POST P/save 带 {"sandbox_id":"当前沙箱的 UUID"}，确认返回 version 大于零。用户明确结束工作后再 POST P/close，使用同一请求体，并检查原沙箱 cleanup 为 complete。保存失败时保留原环境。
4. GET P/allowlist 返回当前授权列表和最近拦截的域名。告知用户打开「开发工作区 → 联网管理」即可增加所需域名。不要替用户自动放行。
5. POST P/resize，传入 sandbox_id 可查询工作目录容量。用户明确同意在线扩容后，再传 workspace_mib 指定目标 MiB。不得超过 maximum_mib。轮询时只传原 sandbox_id，确认返回相同 ID 且 workspace_mib 和 requested_mib 都等于目标值。超时请报告未确认，不要擅自重开。

## 统一控制面

以下路径相对于用户选择的服务根地址，只在服务报告 `sandbox_launch` 后使用。所有写请求都要检查 HTTP 状态。除明确注明的接口外，发送 JSON。业务接口需要 Bearer，公开 Skill 清单不需要。

| 操作 | 请求 |
| --- | --- |
| 发现组合 | GET v1/sandboxes/catalog |
| 查询已登记的固定 ID、运行实例和设置版本 | GET v1/sandbox-inventory |
| 申请 | POST v1/sandboxes/launch，必须带唯一 Idempotency-Key，例如 `{"environment":"python","persistence":"files","desktop":true,"network":"offline"}` |
| 重新确认绑定 | GET v1/sandboxes/{固定 ID}/binding |
| 操作 | POST v1/sandboxes/{固定 ID}/lifecycle，提交 action、generation、sandbox_id。停止的沙箱传 null。 |
| 修改普通变量 | PUT v1/sandboxes/{固定 ID}/variables，提交 generation、sandbox_id、expected_revision 和完整 variables 映射。省略 connections 时保留现有凭据引用。 |
| 查询连接名称 | GET v1/sandbox-connections |
| 查询配置模板 | GET v1/sandbox-presets，指定版本历史时追加 /{模板 ID} |

固定 ID 只能用于上述管理操作以及保存项目的兼容接口。命令、任务、文件、终端和应用预览使用返回的当前 sandbox_id。桌面连接使用 desktop_workspace_id 和对应 generation。不要自行推算代数。出现超时或 409 先重新读取状态，禁止用替换后的 ID 重放旧请求。

## 已配对的 Agent

使用官方 MCP 或 SDK。POST v1/agent/connect 提交 logical_id、client 和 wake，指定运行实例时同时提交 sandbox_id 和 generation，且 wake 为 false。响应含 binding、policy、version 和 expires_at。POST v1/agent/save 传 logical_id、sandbox_id、generation 和 expected_version，带稳定的 Idempotency-Key。只对获明确保存权限的文件项目开放。授权失效、运行更换或版本冲突时停止并核对。不要复用控制台管理员令牌。
