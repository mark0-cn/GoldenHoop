deployment_file() {
    local action=$1 file=$2 selection=none cluster=none namespace=goldenhoop result
    linux_host
    need python3 '部署计划需要 Python 3.10+。'
    if [[ $action == save ]]; then
        ask '本机组件：1 Docker/gVisor  2 可休眠桌面  3 双运行时  4 Firecracker 命令  5 仅集群  0 返回：'
        case $REPLY in
          1) selection=docker;; 2) selection=desktop;; 3) selection=both;;
          4) selection=commands;; 5) selection=none;; 0) return;; *) fail '请选择本机组件。';;
        esac
        if [[ $selection == none ]]; then cluster=k3s
        else
            ask '在同一台主机上另建独立 K3s 集群？1 是  2 否  0 返回：'
            case $REPLY in 1) cluster=k3s;; 2) cluster=none;; 0) return;; *) fail '请选择集群部署方式。';; esac
        fi
        if [[ $cluster == k3s ]]; then
            ask '专用命名空间（回车用 goldenhoop）：'; namespace=${REPLY:-goldenhoop}
        fi
    fi
    result=$(python3 -IB - "$action" "$file" "$version" "$selection" "$cluster" "$namespace" <<'GOLDENHOOP_DEPLOYMENT'
import json, os, re, stat, sys
from pathlib import Path

action, filename, version, local, cluster, namespace = sys.argv[1:]
path = Path(filename)
def need(condition, message):
    if not condition:
        raise SystemExit(message)
def fields(pairs):
    need(len(pairs) == len(dict(pairs)), "计划含重复字段。")
    return dict(pairs)

need(path.is_absolute() and path.parent.resolve(strict=True) == path.parent, "计划需要可信的绝对路径。")
for parent in path.parents:
    info = parent.lstat()
    need(info.st_uid == 0 and not info.st_mode & 0o022, "计划文件的目录必须由 root 控制。")
data = dict(format=1, version=version, local=local, cluster=cluster, namespace=namespace)
if action != "save":
    info = path.lstat()
    need(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == 0 and
         stat.S_IMODE(info.st_mode) == 0o600 and info.st_size < 4096, "计划必须是 root 所有的 0600 普通文件。")
    try:
        supplied = json.loads(path.read_bytes(), object_pairs_hook=fields)
    except (UnicodeError,ValueError):
        raise SystemExit("部署计划不是有效的 JSON。")
    need(type(supplied) is dict and supplied.keys() == data.keys() and
         type(supplied["format"]) is int and supplied["format"] == 1 and supplied["version"] == version,
         "计划版本或字段不匹配。")
    local, cluster, namespace = (supplied[k] for k in ("local","cluster","namespace"))
need(local in ("none","docker","desktop","both","commands") and cluster in ("none","k3s")
     and (local != "none" or cluster != "none"), "部署计划包含不支持的组件。")
need(isinstance(namespace,str) and re.fullmatch("[a-z][a-z0-9-]{1,41}[a-z0-9]",namespace)
     and namespace not in ("default","kube-system","kube-public","kube-node-lease"), "无效的工作负载命名空间。")
if action == "save":
    with path.open("x", encoding="utf-8") as stream:
        json.dump(data, stream, indent=2)
        stream.write("\n")
        stream.flush()
        os.fsync(stream.fileno())
print(local, cluster, namespace)
GOLDENHOOP_DEPLOYMENT
    )
    read -r selection cluster namespace <<<"$result"
    say "GoldenHoop $version · 本机 $selection · 集群 $cluster · 命名空间 $namespace"
    if [[ $action == save ]]; then say "已写入计划 $file"; return; fi
    if [[ $action == review ]]; then confirm || return 0; fi
    # Only validated enum values and a single DNS label reach these paths.
    # Re-run each real preflight, including local ownership and port checks.
    if [[ $cluster == k3s ]]; then
        cluster_online k3s "$selection" <<<"$namespace"$'\n1'
    else
        case $selection in
          docker) docker_install <<<1;;
          desktop) desktop_install no <<<1;;
          commands) desktop_install commands <<<1;;
          both) desktop_check; docker_preview; docker_apply; desktop_install yes approved;;
        esac
    fi
}
deployment_menu() {
    local action
    choose '部署计划' '1 生成可复用配置' '2 按配置安装' '3 导出或核对受管 Docker 的现有配置' '0 返回'
    if [[ $REPLY == 3 ]]; then manage 5; return 0; fi
    case $REPLY in 1) action=save;; 2) action=review;; 0) return;; *) fail '未知计划操作。';; esac
    ask '部署计划绝对路径（例如 /root/goldenhoop.json）：'
    deployment_file "$action" "$REPLY"
}
advanced() {
    say '高级部署'
    say '1  原生 Firecracker：独立 KVM 实例，可运行命令沙箱和可休眠桌面'
    say '2  Docker + Firecracker：全新双运行时实例，同时需要 runsc 和 KVM'
    say '3  已有 Kubernetes：gVisor、Kata 或 Firecracker 命令沙箱'
    say '4  管理已有实例：查看、诊断、修复或卸载'
    say '5  单机 + 已有 Kubernetes：安装两套独立实例，先预览再统一确认'
    say '6  原生 Firecracker：只运行命令，不安装桌面服务'
    say '7  Docker 可信开发模式：显式允许 local-runc-dev'
    say '8  部署计划：生成或导入单机、K3s、组合部署的同版配置'
    say '0  返回'
    ask '请选择：'
    case $REPLY in 1) desktop_install no;; 2) desktop_install yes;; 3) cluster_install;; 4) manage;; 5) combined cluster_install;; 6) desktop_install commands;; 7) docker_install interactive trusted;; 8) deployment_menu;; 0) return;; *) fail '未知选项';; esac
}
