# 把沙箱任务分给多台服务器

[English](fleet.md) · [单机安装](interactive-installation.zh-CN.md#single-host) · [在 Kubernetes 上部署](helm.zh-CN.md)

你已经有两套或更多能独立运行沙箱的 GoldenHoop 服务，希望客户端只填写一个地址，可以在它们前面运行 `goldenhoopd fleet`。每套服务有自己的 API、后台执行进程（Worker）、配额和运行环境。网关给新沙箱选服务器，之后会将同一沙箱的操作发回原来的服务。

这项功能需要带 `fleet` 命令的开发版，网关和后端都要使用支持安装 ID 校验的版本。适合由同一团队管理的可信客户端。持有网关令牌的成员可以操作这个网关创建的所有沙箱。不同信任范围请分别配置网关、路由库和后端密钥。

## 准备服务器

1. 在每台服务器上[运行一次真实任务](getting-started.zh-CN.md#first-sandbox)。也可以把[一组互为主备的 Kubernetes 服务](helm.zh-CN.md)当作其中一套后端。指向这组服务的稳定访问地址。
2. 为每套后端准备专用密钥，范围覆盖该实例，授予读取、写入、执行和删除测试任务需要的权限。用密钥读取该服务的 `/healthz`、`/v1/profiles`、`/v1/quota` 和 `/v1/host-resources`，记录 `installation_id`。各套服务必须使用不同的安装 ID。
3. 准备网关主机上的私有目录。将后端密钥和网关登录令牌分别保存为独立文件，设置为运行网关的账号所有，权限 `0600`。给网关准备一个全新的路由数据库。只向客户端分发网关地址和网关令牌。

<a name="configuration"></a>

## 配置网关

把下面的示例保存为 `/etc/goldenhoop/fleet.json`，将两个安装 ID、地址和令牌文件路径换成实际值。文件权限也设为 `0600`。远程服务器要使用可信 HTTPS 地址。HTTP 仅接受回环 IP。每个地址都应指向 API 根目录。

```json
[
  {
    "installation_id": "10000000-0000-4000-8000-000000000001",
    "endpoint": "https://workers-a.example.org",
    "token_file": "/etc/goldenhoop/worker-a.token",
    "reserve_disk_bytes": 10737418240,
    "cached_images": ["debian:bookworm-slim"]
  },
  {
    "installation_id": "10000000-0000-4000-8000-000000000002",
    "endpoint": "https://workers-b.example.org",
    "token_file": "/etc/goldenhoop/worker-b.token"
  }
]
```

单个网关可配置 1 到 64 个后端。下面的命令使用 SQLite 保存分配记录。请预先创建数据目录，确保运行账号能写入。

```bash
goldenhoopd --database /var/lib/goldenhoop-fleet/routes.db fleet \
  --workers /etc/goldenhoop/fleet.json \
  --token-file /etc/goldenhoop/fleet.token \
  --bind 127.0.0.1:18090
```

多副本网关使用启用了 PostgreSQL 的程序，将 `--database /var/lib/goldenhoop-fleet/routes.db` 换成 `--postgres-url-file /etc/goldenhoop/fleet-db.url`。所有网关副本共用一套路由库、相同的安装 ID 清单和登录令牌。每套后端继续使用自己的数据库。对外提供服务时，在网关前配置 HTTPS 反向代理，保持事件流实时转发。

## 验证任务分配

1. 在网关主机上[配置客户端](clients.zh-CN.md#connect)，将 `GOLDENHOOP_ENDPOINT` 设为 `http://127.0.0.1:18090`。使用网关令牌运行 `goldenhoop profiles`。至少要有一种可用环境。
2. 使用[命令行入门示例](clients.zh-CN.md#cli)或现有 SDK 创建沙箱、读写文件、执行命令、查看输出并删除。记下创建请求键和沙箱 ID。重复发送相同请求时，应该得到原来的 ID。
3. 用网关令牌读取 `/metrics`。按 `installation` 查看 `goldenhoop_fleet_ready`、`goldenhoop_fleet_draining`、`goldenhoop_fleet_inflight` 和 `goldenhoop_fleet_free_sandboxes`。确认原服务上的沙箱清理为 `complete`。

网关提供普通沙箱创建、列表、查询、暂停、恢复、删除、命令及输出事件、文件、目录和诊断。桌面、预热池、快照、卷、网络授权和管理操作使用对应实例的地址。分页查询一次最多返回 100 条，请沿用返回的 `next_cursor`。

某台服务器失联时，默认列表查询会返回 503。要继续查看其余沙箱，使用 `GET /v1/sandboxes?partial=true`。查不到状态的沙箱 ID 会列在 `unavailable_ids` 中。即使这页 `items` 为空，也要保留 `partial=true`，把游标填入 `after` 继续查，直到 `next_cursor` 为 null。命令输出订阅和文件传输各有独立的并发上限，达到上限后仍能查询任务和回收进度。

<a name="placement"></a>

## 怎样选择服务器？

每轮并行采集运行环境、剩余配额和主机信息。采样过期、环境不可用、资源不足或标记了维护的后端会退出新任务分配。运行环境名称相同但隔离方式或部署类型不同会报错。余量、在途请求数、历史启动时间、访问延迟和 `cached_images` 中的镜像命中情况共同决定顺序。镜像提示由管理员维护，最终是否能创建沙箱由目标服务器再次检查。远程集群的 API 主机和执行节点可能不同，请在集群内另行[采集节点容量](agent-workspaces.zh-CN.md#集群容量)。

`reserve_disk_bytes` 可选。设置后，磁盘可用空间低于该值或无法确认时暂停给这套后端分配新沙箱。遇到限流时按 `Retry-After` 等待，用原请求键和参数重试。

<a name="recovery"></a>

## 一台服务器需要维护或突然离线

- 维护前在对应项添加 `"drain": true`，重新启动网关或逐个更新副本。等待已提交的任务结束、确认资源释放后再停止后端。恢复服务后移除该标记并重新加载配置。
- 后端失去连接后，探测会把它移出新任务候选列表。已经选定后端的请求始终保留原分配。发生超时或丢失响应时，请用相同的请求键重试。创建可能已经成功，换键重试可能重复执行。
- 如果安装 ID 改变，先核对服务地址和数据库。恢复原安装及路由记录后再继续。给原地址换一套空数据库无法恢复已有任务。
- 备份时同时保留路由库和各后端的[一致备份](operations.zh-CN.md#full-backup)。切换网关副本前要确认它连接的是同一个路由库。
