# 用 Helm 部署 Kubernetes 管理服务

[English](helm.md) · [安装集群](interactive-installation.zh-CN.md#cluster) · [集群管理员指南](kubernetes-installation.zh-CN.md)

已有可运行沙箱的 Kubernetes 集群，想让 API 和执行任务的后台服务（worker）也在集群里运行，可以用本页的方法。两者通过本机地址通信，Chart 会把它们放进同一个 Pod。默认启动两个副本，一个处理请求，另一个准备接手。

## 1. 准备命名空间和镜像

1. 按[集群安装指南](kubernetes-installation.zh-CN.md#prerequisites)准备专用工作负载命名空间、运行时、节点连接、相应的 Operator、PostgreSQL 元数据库和分配记录数据库，以及兼容 S3 的存储。
2. 另建一个运行管理服务的命名空间。下文用 `control`。迁移现有服务时，先暂停新任务并停止原 API 和 worker，避免同时接收请求。
3. 用[经过校验的 Kubernetes 安装包](kubernetes-installation.zh-CN.md#verify-the-release-bundle)构建管理镜像。使用[管理服务 Dockerfile](../packaging/helm/Dockerfile)，构建目录是包含 `bin/` 的那一层。推送镜像到自己的仓库，把完整的 `镜像名@sha256:摘要` 赋给 `CONTROL_IMAGE`。同样为 HAProxy 3.x 配置 `PROXY_IMAGE`。

## 2. 准备凭据和证书

用已有的密钥管理流程，在 `control` 中创建以下 Secret。Chart 只引用名称。

| 默认 Secret 名称 | 需要的内容 |
| --- | --- |
| `goldenhoop-api` | `api-token`、`metadata-url` 和数据库需要的 CA 文件 |
| `goldenhoop-worker` | 同一个 `metadata-url`、`worker.json`、授权范围配置、读写分开的 kubeconfig、分配记录库地址、节点连接、证书和密钥 |
| `goldenhoop-s3` | `endpoint`、`bucket`、`region`、`access-key` 和 `secret-key` |
| `goldenhoop-gateway` | 含证书链和私钥的 `server.pem`，以及校验其他副本使用的 `ca.crt` |

配置文件里的路径写成 `/private/键名`。TLS 证书应同时覆盖服务域名和副本间通信域名。本例使用 `lab-gh.control.svc.cluster.local` 和 `lab-gh-peer.control.svc.cluster.local`。如果集群 DNS 后缀不同，设置 `clusterDomain`。

## 3. 部署并验证

在有集群管理权限的电脑上，进入对应版本的源码根目录，确认当前 context，再用 Helm 3 执行下面的命令。升级期间会临时多出一个 Pod，请提前预留资源。

```bash
helm upgrade --install lab packaging/helm/goldenhoop --namespace control \
  --set-string image="$CONTROL_IMAGE" --set-string proxyImage="$PROXY_IMAGE" \
  --atomic --wait --timeout 15m
kubectl -n control get pods,services,pdb
```

检查两个 Pod、服务和 Pod 中断预算（PDB），再用 `helm history lab -n control` 查看部署版本。用 HTTPS 服务地址连接，核对原安装 ID 和可用运行时。按[验证安装](kubernetes-installation.zh-CN.md#verify-the-installation)写入文件、执行命令并确认沙箱已释放，之后再开放新任务。

- 两个及以上副本默认允许一个 Pod 因计划维护暂时不可用。滚动更新允许多启动一个 Pod，同时要求已有服务保持可用。只运行一个副本时设置 `replicas=1`，此时没有中断预算。
- 不需要列出整个集群的节点时，可设 `observeNodes=false`。配置链路跟踪时，把 `traceEndpoint` 指向包含 `/v1/traces` 的 HTTPS 地址。查看[监控和告警](diagnostics.zh-CN.md#monitor-operations)。

## 4. 升级、回退和主备切换

换版本或更换凭据时，继续使用 `--atomic --wait`。轮换凭据时，更新相关 Secret 的名称以触发重新部署。Helm 3 会撤回失败的升级，首次安装失败时会移除这次创建的发布资源。外部数据库、分配记录、S3 和持久卷需要[单独备份](operations.zh-CN.md#full-backup)。

两个副本用 PostgreSQL 中同一把锁决定谁处理任务。备用副本先检查自身配置、实例 ID、分配记录库和 S3。只有拿到锁的副本才会执行沙箱启动检查。HAProxy 通过专用网络检查各副本，用 TLS 验证身份，把流量发给当前主副本。切换时若请求中断，用原来的请求键和参数找回结果。

演练时使用独立测试集群。移除当前主 Pod，等待新副本的运行时就绪，再核对安装 ID、原先保留的文件、新任务和资源释放情况。若要检查错误配置的回退，再核对 `helm history` 与当前 Pod。开发环境可以用 Helm 3 和 PyYAML 运行 `python3 tests/helm_contract.py` 做离线检查。
