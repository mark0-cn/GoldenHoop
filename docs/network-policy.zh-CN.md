# 只允许沙箱访问指定地址

[English](network-policy.md) · [手册首页](README.zh-CN.md)

普通沙箱默认禁止出站访问。比如任务只需连接一台 HTTPS 服务，可以按目标 IP 和 TCP 端口放行。以下操作适用于公布了 `network_policy` 能力的服务。要给桌面工作区临时联网，请看[工作区指南](agent-workspaces.zh-CN.md)。

<a name="api-and-clients"></a>

## 查看并替换一条策略

在装了 `goldenhoop` 和 `jq` 的电脑上打开 Bash，先[连接服务](clients.zh-CN.md#connect)。令牌需要目标沙箱的 `read` 和 `network` 权限。请用一个测试沙箱练习，**提交的文件会替换整份用户策略**。

```bash
goldenhoop profiles
read -rp 'Sandbox ID: ' sandbox
goldenhoop network-policy "$sandbox" > before.json &&
  jq '{sandbox_id, revision, policy}' before.json
```

确认沙箱使用的运行环境是 `available`，能力里有 `network_policy`。`revision` 从 0 开始，表示用户策略的版本。先查看 `before.json` 中原有规则，确定可以替换，再输入管理员批准的 IPv4 地址。以下操作只申请放行 443 端口。

```bash
read -rp 'Approved IPv4 address: ' destination
jq -n --arg ip "$destination" '{
  default_action:"deny",
  rules:[{destination:$ip, ports:[443], action:"allow"}]
}' > policy.json
revision=$(jq -er '.revision' before.json) &&
  goldenhoop network-policy-set "$sandbox" --policy policy.json --expected-revision "$revision"
```

命令默认等待操作完成。确认 `operation.state` 为 `succeeded`，再让沙箱里的应用访问获准的服务。管理员和上级沙箱的限制也会生效。同一份策略中，拒绝规则优先。修改父沙箱的规则会触发相关子沙箱更新。

要恢复原策略，先再次查看当前版本，确认期间没有其他人修改，再从 `before.json` 取出原规则并按当前版本提交。

```bash
goldenhoop network-policy "$sandbox"
jq -e '.policy' before.json > restore.json
read -rp 'Reviewed current revision: ' current
goldenhoop network-policy-set "$sandbox" --policy restore.json --expected-revision "$current"
```

## 变更没生效时怎么查

| 现象 | 处理方法 |
| --- | --- |
| 版本冲突 | 重新读取策略，检查他人的变动，合并需要保留的规则后重新提交。 |
| 命令超时，或加了 `--no-wait` | 用 `goldenhoop operation` 加上命令打印的操作 ID 查进度。读取策略只能看到目标配置。网络中断后重试原请求时带上相同的 `--idempotency-key`。 |
| `invalid_state` | 等待沙箱完成受保护网络的初始化，再确认状态。 |
| `unsupported_capability` | 检查运行环境。启用此能力前创建的无网络沙箱需要新建，先保存工作成果。 |

创建时也可以给 `create` 或 `isolated-create` 加 `--network-policy policy.json`。HTTP 客户端用 `GET /v1/sandboxes/{id}/network-policy` 读取，用 `PUT` 提交 `expected_revision` 和 `policy`，请求头带 `Idempotency-Key`，正文最多 64 KiB。收到 HTTP 202 后继续查询操作。Rust 和 Python SDK 提供 `network_policy` 与 `set_network_policy`。

<a name="earlier-readiness-diagnosis"></a>

## 管理员如何确认服务支持网络策略

在服务器上为执行任务的后台服务配置 `--network-config FILE` 和 `--egress-controller-image sha256:<镜像ID>`。前者指定上游 DNS、管理员策略和允许的例外，后者使用可信的宿主机出口控制器镜像 ID。安装已绑定的管理员策略不能直接替换。

启动检查会实际创建受保护的沙箱、应用规则并回收资源。检查期间运行环境显示 `unavailable`。如果一直不可用，查看后台服务日志和[网络部署说明](network-policy.md#deployment)，检查镜像、DNS、资源余量和测试沙箱是否回收完成。
