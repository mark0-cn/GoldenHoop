# 让沙箱调用需要凭据的外部服务

[English](credentials.md) · [设置网络访问](network-policy.zh-CN.md) · [管理 GoldenHoop 登录令牌](operations.zh-CN.md#tokens)

假设一个任务要向公司的报表服务提交数据。你可以让 GoldenHoop 只在发往指定地址、端口和路径的请求上加上访问令牌。这样，任务代码就能调用服务，外部服务的密钥仍由管理员保管。

**这一步需要实例管理员权限。** 如果只需要登录控制台或让程序调用 GoldenHoop，请改用[实例访问密钥](operations.zh-CN.md#tokens)。本页讲的是外部服务的凭据。

## 先检查服务是否支持

在[已连接 GoldenHoop 的电脑](clients.zh-CN.md#connect)上运行 `goldenhoop profiles`。选择 `available` 的本机 Docker 运行环境，查看 `capabilities` 里是否同时有 `network_policy` 和 `secret_injection`。

- 两项都有时，可以直接[给沙箱配置凭据](#bind)。
- 缺少 `network_policy` 时，先在执行任务的服务器上[配置网络控制器](network-policy.zh-CN.md#earlier-readiness-diagnosis)。
- 缺少 `secret_injection` 时，由服务器管理员按下节配置并检查服务。网络规则和凭据要分别设置，目标主机和端口还必须在网络允许范围内。

<a name="configure-the-worker"></a>

## 在服务器上启用凭据管理

以下示例使用本机 SQLite 数据库。API 和执行任务的后台服务（worker）是两个进程，使用相同的数据库和同一份加密密钥。请对照实际服务账号和安装目录调整路径。已有安装要继续使用原来的加密密钥。

### 1. 首次使用时生成密钥

在服务器的私有服务目录中，以服务账号运行一次。只有授权的服务账号可以读取密钥。备份时将密钥与数据库配套保存。

```bash
install -d -m 0700 /srv/goldenhoop/private
goldenhoopd vault-init /srv/goldenhoop/private/vault.key
```

### 2. 准备测试地址

把下面的示例保存为 `/srv/goldenhoop/private/credentials.json`。仅允许服务账号读写，权限为 `0600`。示例里的 IP 仅供说明。请替换为你管理的 HTTP 和 HTTPS 测试地址，并为这次检查单独生成一个临时令牌。

```json
{
  "exchanges": {},
  "upstream_ca_pem": [],
  "probe": {
    "http_url": "http://192.0.2.25:18080/credential-probe",
    "https_url": "https://192.0.2.25:18443/credential-probe",
    "credential": "fresh-probe-canary",
    "expected_body": "owned_receiver_accepted"
  }
}
```

两个测试地址都要验证 `Authorization: Bearer` 中的临时令牌，并返回与 `expected_body` 完全相同的内容。地址和端口必须已经得到网络策略允许。HTTPS 证书应能通过系统信任的根证书或 `upstream_ca_pem` 中提供的根证书验证。

### 3. 分别启动 API 和 worker

已有安装请将下面的参数合并到原有服务配置中。手动运行时用两个终端。先在 API 进程的环境中安全设置 `GOLDENHOOP_API_TOKEN`，再启动 API。

```bash
goldenhoopd --database /srv/goldenhoop/state.db \
  --credential-key-file /srv/goldenhoop/private/vault.key api
```

启动 worker 前，准备好 `network.json`，把 `GOLDENHOOP_AGENT_IMAGE` 和 `GOLDENHOOP_EGRESS_CONTROLLER_IMAGE` 分别设为本机已验证的 Agent 和网络控制器镜像 ID。镜像 ID 应包含完整的 `sha256:` 前缀和摘要。

```bash
goldenhoopd --database /srv/goldenhoop/state.db \
  --credential-key-file /srv/goldenhoop/private/vault.key worker \
  --agent-image "${GOLDENHOOP_AGENT_IMAGE:?set the verified agent image ID}" \
  --egress-controller-image "${GOLDENHOOP_EGRESS_CONTROLLER_IMAGE:?set the controller image ID}" \
  --network-config /srv/goldenhoop/private/network.json \
  --credential-config /srv/goldenhoop/private/credentials.json
```

等后台检查完成后，再运行 `goldenhoop profiles`。如果仍缺少 `secret_injection`，先检查测试地址能否访问、返回内容有没有多余换行，以及 HTTPS 证书是否匹配。测试未通过时，服务会停用这项功能。

<a name="bind"></a>

## 给一个沙箱配置凭据

用安装时生成的管理员令牌连接服务。选择一个允许访问目标服务的测试沙箱。在管理员自己的电脑上准备一个私有 JSON 文件，权限设为 `0600`。将示例里的域名、请求方法、路径前缀和密钥值换成实际值。密钥只写在这个私有文件里。

```json
{
  "expected_revision": 0,
  "binding": {
    "scheme": "https",
    "host": "api.example.com",
    "port": 443,
    "methods": ["POST"],
    "path_prefix": "/v1/",
    "injection": {"kind": "bearer"},
    "substitutions": []
  },
  "secret": {"kind": "literal", "value": "provider-value"}
}
```

这里仅允许向 `https://api.example.com:443/v1/` 下的路径发送 `POST` 请求。写入新配置时，`expected_revision` 填 0。如果 worker 的私有配置已经定义了凭据交换服务，也可把 `secret` 替换为 `{"kind":"exchange","resolver":"operator-provider-name"}`，用已登记的名称获取凭据。

在管理员电脑的 Bash 中执行以下命令。需要 Python 3 来生成唯一的绑定 ID。每次新建绑定时生成一次，修改现有绑定时沿用原 ID。

```bash
read -rp 'Sandbox ID: ' sandbox
read -rp 'Private JSON file: ' binding_file
binding=$(python3 -c 'import uuid; print(uuid.uuid4())')
goldenhoop credentials put "$sandbox" "$binding" "$binding_file"
goldenhoop credentials get "$sandbox" "$binding"
```

保存返回的绑定 ID。`put` 提交后可能先显示 `pending`。重复执行最后一条命令，等 `state` 变为 `active`，且 `applied_revision` 和 `revision` 相等。查询结果只包含配置和状态，密钥值不会显示。查看当前沙箱所有绑定可用 `goldenhoop credentials list "$sandbox"`。

## 验证 HTTPS 请求

在管理端运行 `goldenhoop credentials ca "$sandbox"`。返回的 `certificate_pem` 是这个沙箱的公开 CA 证书。让沙箱中发请求的程序信任这份证书，再向获准的路径发送测试请求。检查服务是否返回预期的业务结果。请确保外部服务不会在响应正文中回显凭据。

如果请求被拒绝，逐项核对域名、端口、方法和路径前缀。还要检查[沙箱的网络规则](network-policy.zh-CN.md#api-and-clients)。绑定生效后，同一受管端口上不符合规则的请求仍会被拒绝。

## 更换或撤销凭据

**更换**时先用 `credentials get` 查询当前的 `revision`，将它填到私有请求文件的 `expected_revision`。写入新的密钥值，用原来的沙箱 ID 和绑定 ID 再次执行 `credentials put`。等待新版本变为 `active` 并检查两个版本号一致。

**撤销**时，在刚才的终端执行以下命令。

```bash
goldenhoop credentials revoke "$sandbox" "$binding"
goldenhoop credentials get "$sandbox" "$binding"
```

`revoking` 表示系统仍在处理。等到 `state` 显示 `revoked`，且 `applied_revision` 与 `revision` 一致，才说明原来的绑定已经移除。如果一直显示 `pending`、`revoking` 或 `failed`，请先[检查 worker 和服务日志](troubleshooting.zh-CN.md#logs)。
