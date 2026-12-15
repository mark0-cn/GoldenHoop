# 能力和权限

绑定单个运行实例的 MCP 先检查 tools/list，再用 sandbox_get 核对该实例，无需切换到 HTTP 或获取全局列表。其他客户端在任务开始时查询 GET v1/capabilities。报告含 schema_version、server_version、installation_id、global_access、administrator、permissions、environments、runtimes、actions。仅报告已获得的权限。只读账号不能创建实例。运行新命令任务通常需要 read、write、execute，已有沙箱可用 read 和 execute。上传还需要 write。限定资源的令牌不能列出全部资源，也不能使用其他工作区。

- permission_denied 表示权限不足。401 表示未登录、过期或撤销，403 表示权限或范围受限。
- quota_full 表示默认规格名额已满。允许等待、复用现有目标或领取已有就绪池，不能自动终止别人的任务。
- unsupported 或 runtime_unavailable 表示缺少能力或运行环境不可用。service_unavailable 表示没有可信的服务报告。
- 管理密钥、修改配额、删除持久资源、放宽网络必须有明确的任务授权。默认 MCP 不提供签发密钥和提高配额的工具。
- 统一入口的管理员审计用 GET v1/activity，并用返回的 next_before 作为下次 before。直接实例的 GET v1/audit 使用 after 和 through。
