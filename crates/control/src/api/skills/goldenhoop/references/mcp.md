# MCP 与命令行

在客户端用 goldenhoop mcp --check 核对连接，goldenhoop mcp --config 输出不含令牌的接入配置。通过私有环境变量为 MCP 进程提供服务地址和密钥。MCP 工具清单会根据权限、已就绪运行时和客户端配置改变。工具列表发生变化后重新查询。

- capabilities 获取实时目录。environment_create 输入 environment、key。需连续命令时 session_open、session_write、session_read、session_close。sequence 从 1 开始，首次读取 after 为 0，之后用返回的 after。向 shell 发送命令需包含换行。输入送达不代表命令成功。
- 配置 GOLDENHOOP_TRANSFER_DIR 后才会显示二进制文件工具。在客户端准备专用目录，仅放任务文件。file_upload 输入 sandbox_id、local_path、path、upload_id（稳定 UUID），file_download 输入 sandbox_id、path、local_path。两个路径都为相对路径。单文件最多 16 MiB，下载不覆盖已有文件。文件校验后再交付。
- CLI 的 goldenhoop environment python --key <唯一请求键> 返回受理记录。用返回的操作和沙箱 ID 检查状态。详见 [HTTP 指南](http.md)。
- 当工具表里没有某项时，按授权检查 SDK 或 HTTP 是否支持。不能绕过权限、身份或网络限制。
