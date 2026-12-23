# 项目文件、分发和测试

## 团队项目

- 工具清单包含 `project_team` 和 `project_catalog` 时，先用用户明确选定的团队项目 `space_id` 读取项目角色、状态和能启动的版本。团队项目、个人空间和沙箱固定 ID 各有用途。启动时将同一项目 ID 传入 `storage.space`，没有附件也须指定。遇到 403、404、项目归档或镜像缺失时停止写入，请用户核对项目权限。
- 项目版本权限按位表示。1 表示使用，2 表示快照，4 表示维护，8 表示再授权。使用权和快照权按项目及具体版本判断，平台配置和当前盘型还需支持目标操作。请勿代用户扩大授权、审批镜像或删除项目。
- 明确指定同事和项目后，用户可要求用 `test_submit` 把新建环境的人工测试或文件校验计划交给同事。传入 `space_id`、唯一的 `key` 和含 `plan_id`、`assignee` 的 `spec`。提交前核对账号、目标版本、文件、联网范围及输出。返回 `awaiting=true` 只表示等待领取。同事在控制台领取后才会按其权限启动。核对 `test_results` 的实际终态和逐项结果。
- 已配对到单个沙箱的客户端继续使用原有工具权限。没有团队工具时不要切换账号或猜测项目 ID。

## 文件与计划

1. 先按主指南确认固定项目和运行实例。检查 MCP 的实际工具列表，或者 SDK 的 `project_spaces` 和 `capabilities`。没有项目授权时不要换用管理员令牌。只读请求可以使用 `storage_list`，`spec` 首次传空对象，之后按 `next` 传 `after`。
2. 在已授权的开发环境编译。调用 `storage_import` 将输出保存到用户选定的项目。已配对模式的 `path` 相对项目目录，普通模式还要传明确的 `sandbox_id` 和相对工作区的路径。Windows 仅桌面环境只接受公共桌面上的原文件名。分发不添加前缀，也不会覆盖同名文件。请按收件清单核对实际名称。停止前需要保留的文件应存回项目，或由用户移动到 GH-Projects 盘。提供 `save_as`，需要构建版本时指定 `version` 和 `commit`。核对文件 ID、SHA-256 和大小。项目文件发布使用 `build_publish`，对应 SDK 的 `artifact_publish`。旧 MCP 的 `artifact_publish` 保存沙箱自身的制品。
3. 用户指定目标后，`storage_distribute` 向已有沙箱或新环境分发文件。配对模式只可送回当前实例。已存在的目标在任务结束时不会被回收。不要擅自改变网络、转授权限或创建计划外的实例。
4. 需要自动测试时用 `test_plan_create` 保存经审核的 `spec`。示例中 `FILE_UUID` 代表第 2 步的 Python 脚本版本。确认测试计划的默认目录、命令和输出文件名，项目成员能读取结果和日志。

```json
{
  "name": "Python regression",
  "inputs": ["FILE_UUID"],
  "targets": [{"kind": "template", "environment": "python", "network": "offline"}],
  "mode": "command",
  "argv": ["python3", "check.py"],
  "outputs": ["project/report.json"],
  "release_success": true,
  "hold_failure_seconds": 900
}
```

5. 用 `test_run` 传 `plan_id`，需要换包时用 `inputs` 指定完整替代清单。写操作都传同一个项目的 `space_id` 和本次请求的唯一 `key`。收到超时或未知结果时核实原记录并复用原键。取得 `run` 后用 `test_results` 查询 `spec.run`，可以传 `compare`。核实各项状态、输出、退出码和已请求的回收结果。只在用户授权时使用 `test_retry_failed`。
6. `manual` 等待人工结论，`handoff` 在命令失败后等待人工接管，`verify` 只校验文件。仅桌面的 Windows 没有命令能力。需要人工决策时把目标、步骤 ID 和待处理原因告诉用户。不得代替用户判定通过。恢复前说明本次快照以后的修改会丢失，先取得明确授权。管理入口在 **存储 → 快照管理**。工作盘快照恢复为新实例，原生快照只在原实例有效。
7. 项目空间授权和运行实例授权独立。任务和持久数据留在服务器。清理前核实资源归属，不要删除用户传入的环境或构建。流水线只使用计划专用的限时令牌，不要把令牌发到聊天或写入测试文件。
8. Windows 仅桌面环境的人工测试可在输出清单中明确指定 `@screen.png`。仅在用户明确选择截图且了解项目成员可见时使用。等待人工提交结论后核对归档，不要替用户提交结论或在未授权的桌面抓图。
