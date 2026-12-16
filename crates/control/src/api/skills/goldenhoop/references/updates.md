# Skill 更新检查

已通过官方安装命令接入的客户端优先使用 `goldenhoop agent check`。CLI 和 MCP 共用同一份程序，Skill 的清单缓存与独立脚本共用。已有检查任务时继续复用，未设置常驻检查时随下次使用补查。只有用户同意后才能运行 `goldenhoop agent update`，完成后重新启动客户端并核对新摘要。手动安装的 Skill 使用以下命令。

使用客户端已信任的 GoldenHoop 服务根地址，保留协议、主机、端口和部署前缀。通过 `GOLDENHOOP_ENDPOINT` 配置地址，私有证书可用 `GOLDENHOOP_CA_FILE`。检查只访问同源的公开清单，不需要 API 密钥。

在已安装的技能目录内使用 Python 3.11 或更高版本。

| 使用场景 | 命令 |
| --- | --- |
| 开始一次任务，按到期时间检查 | `python -B scripts/updates.py` |
| 立即检查，即使刚刚查过 | `python -B scripts/updates.py --force` |
| 设置本次周期为 12 小时 | `python -B scripts/updates.py --interval-hours 12` |
| 在已有受管理的前台进程中持续检查 | `python -B scripts/updates.py --watch --interval-hours 24` |

`--watch` 会占用当前进程，按 Ctrl+C 停止。运行时发生网络错误会在 5 分钟后重试。单次调用没有后台行为。未指定周期时读取 `GOLDENHOOP_SKILL_CHECK_HOURS`，默认 24 小时。

| 结果 | 后续操作 |
| --- | --- |
| `current`，退出码 0 | 清单内的文件和最近一次成功取得的清单一致。查看 `checked_now` 区分网络检查和本地比对。 |
| `different`，退出码 10 | 文件缺失或内容不符。可能有本地定制或首次比较缺少基线，先核对 `changed_files`。 |
| `update_available`，退出码 10 | 前后两次成功获取的服务端归档摘要不同，本地仍有差异。`remote_changed` 表示本次发现服务端变化。即使版本号没变也提示用户。 |
| `unavailable`，退出码 1 | 无法验证，保留上次成功时间，核对来源、证书与清单格式。 |

每个安装目录和每个服务前缀独立计时。检查记录位于用户状态目录的 goldenhoop 下，文件名由本地路径和服务根地址的摘要生成。记录只保存公开清单、检查时间和摘要，不写入 API 令牌或项目。无法写入状态时会返回 `cache_saved=false`，下次使用重新检查。

用户同意更新后，从同一受信地址重新读取清单和 bundle.tar，校验归档 SHA-256、相对路径、文件字节数和每个文件摘要。拒绝未知文件、重复条目、链接、路径穿越和过大的条目。先核对本地定制和用户选择的安装范围。保留自定义文件，不删除其他 Skill。更新完再使用 `--force` 检查。无法验证时继续保留现有文件。
