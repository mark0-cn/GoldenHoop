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
