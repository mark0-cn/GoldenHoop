# MCP 与命令行

## 配对工具

从沙箱的「连接 Agent」获取一次性配对提示。检查本机有无已注册的 GoldenHoop 工具。正常接入只需注册一次 `goldenhoop agent mcp`。每个客户端有自己的授权，可通过 `agent profiles` 查看，`agent use <名称>` 切换默认项目。切换后重新开启 MCP 会话。不要从正在进行的任务中切换目标。

| 工具 | 使用方法 |
| --- | --- |
| sandbox_connect | 无参数。核对 logical_id、sandbox_id、generation、agent_id、key_id、state、policy、expires_at 和 project_root。缺失、目标不符、未运行或已过期时立即停止，不能用预期值填补缺失字段。只允许明示授权的项目唤醒，普通实例密钥不能跟随新实例。 |
| files_list | 传 path，项目根目录使用点号。 |
| files_read_batch | 传 paths 数组，每次最多 64 个 UTF-8 文件。保存返回的 sha256。 |
| files_write_batch | 传 files 数组，每项包含 path、text。覆盖现有文件加 base_sha256。查看各文件的 verified 或 unchanged，部分失败先检查 uncertain_path。 |
| sandbox_exec | 传 argv 数组和本次唯一 key。检查 success、exit_code、cleanup、truncated 和 saved_version。自动保存失败时只重试保存。 |
| execution_start / execution_events | 异步启动返回 execution_id，按 after 游标续读。从 0 开始，断线后复用已确认的游标。确认终态后单独保存。 |
| workspace_save | 传 expected_version 和唯一 key。用原参数重试，已保存的版本不得重复提交。版本冲突时先核对其他 Agent 的更改。 |
| desktop_open / preview_open | 打开已启用的桌面，或用 port 请求交互式应用预览。预览入口限本人，禁止转发或写入日志。用完后用 preview_close 撤销。 |
| workspace_allowlist | 仅在维护者已获授权且用户明确要求时，传 add 和 remove 两个域名数组。 |

持续终端沿用 session_open、session_write、session_read、session_close。配对工具已经限定目标，不传 sandbox_id。命令次数预算按不同请求键计数，启动一个终端算一次，终端内的指令不单独计数。旧版工具以实际 tools/list 为准。用户要求仅远端执行时选择单独的受限启动方式，禁用本机项目操作。

## 动态分配

普通 MCP 在具备创建权限时可用 `environment_list` 读取真实环境名称，`sandbox_allocate` 使用同一份 spec 和 key 申请，不能根据名称猜测能力。用 `artifact_publish` 将当前文件保留在服务内。完成后，经过授权才能用 `sandbox_release` 或 `sandbox_restart`，传 logical_id、sandbox_id 和 generation。释放临时环境会丢失数据，请让用户在控制台确认。

配对工具限定当前项目，只有显式授权电源操作才提供重启和停止。此时按工具声明只传 generation，绝不能改用其他身份。重启请求受理只表示开始处理。操作后重新核对绑定和就绪状态。

## 手动接入

在客户端用 goldenhoop mcp --check 核对连接，goldenhoop mcp --config 输出不含令牌的接入配置。通过私有环境变量为 MCP 进程提供服务地址和密钥。MCP 工具清单会根据权限、已就绪运行时和客户端配置改变。工具列表发生变化后重新查询。

- capabilities 获取实时目录。environment_create 输入 environment、key。需连续命令时 session_open、session_write、session_read、session_close。sequence 从 1 开始，首次读取 after 为 0，之后用返回的 after。向 shell 发送命令需包含换行。输入送达不代表命令成功。
- 配置 GOLDENHOOP_TRANSFER_DIR 后才会显示二进制文件工具。在客户端准备专用目录，仅放任务文件。file_upload 输入 sandbox_id、local_path、path、upload_id（稳定 UUID），file_download 输入 sandbox_id、path、local_path。两个路径都为相对路径。单文件最多 16 MiB，下载不覆盖已有文件。文件校验后再交付。
- CLI 的 goldenhoop environment python --key <唯一请求键> 返回受理记录。用返回的操作和沙箱 ID 检查状态。详见 [HTTP 指南](http.md)。
- 当工具表里没有某项时，按授权检查 SDK 或 HTTP 是否支持。不能绕过权限、身份或网络限制。

任务工具使用 sandbox_id。job_submit 另需 key 和 spec，最小 spec 如 `{"title":"检查","project":"report","agent":"assistant","runs":1,"command":{"argv":["python","--version"]}}`。job_control 传入 job_id、key 和 `{"expected_revision":1,"action":"cancel"}`，操作只能是 cancel 或 retry。查看每次执行的执行 ID、最终状态、退出码。超时先查询，不能重复提交。

预览工具 preview_link 需要 sandbox_id 和监听端口 port，返回相对于已验证服务根地址的 relative_url。preview_revoke 使用 sandbox_id 与 link_id。未配置任务或项目工具时按本实例公布的 OpenAPI 和当前权限处理。

## 绑定一个开发工作区

使用 goldenhoop mcp --workspace WORKSPACE_ID --config 生成只含远程开发工具的 MCP 配置。令牌由运行环境提供。所有工具都校验 workspace_id 与启动参数一致。dev_open 打开或沿用原会话。dev_run 额外需要 argv 和 key，dev_read 需要 path，dev_write 需要 path 和 text。dev_save 和 dev_close 使用当前 sandbox_id。关闭前核对执行状态并征得用户同意。其他 MCP 或客户端内置的本地工具需由客户端策略单独限制。

dev_capacity 用 workspace_id 和 sandbox_id 查询节点实测容量。用户明确同意时，dev_resize 使用这两个 ID 和 workspace_mib（目标 MiB）进行在线扩容，保持原有内存预算。失败或超时后先用 dev_capacity 重新核实，不要擅自切换到重开模式。

## 统一沙箱

`goldenhoop sandbox catalog`、`goldenhoop sandbox list` 和 `goldenhoop sandbox binding <固定ID>` 是只读命令。核对目标后用 `goldenhoop sandbox launch python --keep files --desktop --key <本次唯一键>` 申请。文件项目停止前用 `goldenhoop sandbox apply <固定ID> close --generation <观察到的代数> --run <运行ID>`。不要持有旧标签页的操作参数重新提交。

`goldenhoop mcp --sandbox <运行ID>` 限制工具在当前实例内，不允许申请其他沙箱、访问宿主文件或自动跟随替换后的实例。先用 sandbox_get。与该实例相关的会话控制也会核对执行归属。服务端仍按当前密钥权限检查每次操作。需要跨运行保存时由所有者使用控制台或未限制到单个运行实例且拥有相应权限的客户端完成。
