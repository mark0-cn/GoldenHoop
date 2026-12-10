#!/usr/bin/env bash
# installer-menu-contract: 2
# Rendered with the version and dependency hashes of a single accepted candidate.
set -euo pipefail
umask 077
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
readonly version='@GOLDENHOOP_VERSION@'
readonly desktop="goldenhoop-desktop-linux-amd64-$version.tar.gz"
readonly kube=goldenhoop-kubernetes-linux-amd64.tar.gz
readonly agent=goldenhoop-agent-linux-amd64.tar.gz server=goldenhoop-server-linux-amd64.tar.gz
readonly receipt=GOLDENHOOP-DISTRIBUTION.json launcher=goldenhoop-docker.sh compose=goldenhoop-compose.yaml
readonly docker_home=/var/lib/goldenhoop-installer/docker
offline='' scratch=''
fail() { printf 'GoldenHoop：%s\n' "$*" >&2; exit 1; }
say() { printf '%s\n' "$*"; }
ask() { printf '%s ' "$1" >&2; IFS= read -r REPLY || exit 0; }
confirm() { ask '确认执行以上计划？1 确认，0 取消：'; [[ $REPLY == 1 || $REPLY == YES ]]; }
pins() {
    cat <<'GOLDENHOOP_SHA256'
@GOLDENHOOP_INSTALLER_DIGESTS@
GOLDENHOOP_SHA256
}
scratch_dir() {
    [[ -n $scratch ]] && return
    scratch=$(mktemp -d /var/tmp/goldenhoop-wizard.XXXXXXXX)
    trap 'rm -rf -- "$scratch"' EXIT
}
# Offline files are data, never scripts to source. Only requested, regular,
# pinned members can become files in our private extraction directory.
fetch_assets() {
    local name digest
    [[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]] ||
        fail '这是源码模板，请使用 GitHub Release 中的 goldenhoop-install.sh。'
    scratch_dir
    pins >"$scratch/pins"
    if [[ -n $offline ]]; then
        python3 -I - "$offline" "$scratch" "$@" <<'PY'
import hashlib, pathlib, re, sys, tarfile
source, dest, *names = sys.argv[1:]
dest = pathlib.Path(dest)
wanted = set(names)
pins = {}
for line in (dest / 'pins').read_text('ascii').splitlines():
    m = re.fullmatch(r'([a-f0-9]{64})  ([A-Za-z0-9][A-Za-z0-9._-]*)', line)
    if not m or m[2] in pins:
        sys.exit('入口中的摘要清单无效')
    pins[m[2]] = m[1]
if not wanted <= pins.keys():
    sys.exit('离线操作所需的文件未列入入口摘要清单')
seen = set()
with tarfile.open(source, 'r|gz') as archive:
    for member in archive:
        name = member.name
        if not member.isfile() or not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]*', name) or name in seen:
            sys.exit('离线包包含非法、重复或非普通文件')
        seen.add(name)
        if name not in wanted:
            continue
        if not 0 < member.size < 2**31:
            sys.exit('离线文件大小无效：' + name)
        h = hashlib.sha256()
        with archive.extractfile(member) as src, (dest / name).open('wb') as dst:
            while block := src.read(1024*1024):
                h.update(block)
                dst.write(block)
        if h.hexdigest() != pins[name]:
            sys.exit('离线文件摘要不匹配：' + name)
if wanted - seen:
    sys.exit('离线包缺少：' + ', '.join(sorted(wanted - seen)))
PY
    else
        for name in "$@"; do
            digest=$(awk -v name="$name" '$2 == name { print $1 }' "$scratch/pins")
            [[ $digest =~ ^[a-f0-9]{64}$ ]] || fail "此版本没有登记 $name"
            if [[ ! -f $scratch/$name ]]; then
                curl -q --fail --silent --show-error --location --retry 2 --proto '=https' --proto-redir '=https' \
                    "https://github.com/mark0-cn/GoldenHoop/releases/download/v$version/$name" -o "$scratch/$name"
            fi
            (cd "$scratch" && printf '%s  %s\n' "$digest" "$name" | sha256sum --strict --status -c -) ||
                fail "文件与本版验收摘要不符：$name"
        done
    fi
}
need() { command -v "$1" >/dev/null || fail "缺少 $1。$2"; }
linux_host() {
    [[ $(uname -s)/$(uname -m) == Linux/x86_64 ]] || fail '服务端需要 Linux x86-64。Windows 可用 Edge 或 SDK 接入。'
    [[ $EUID == 0 ]] || fail '部署需要 sudo；仅检查环境可用普通用户。'
}
require_kvm() { [[ -c /dev/kvm && -r /dev/kvm && -w /dev/kvm ]] || fail "$1"; }
docker_check() {
    need docker '请先安装 Docker Engine 与 Compose v2。'
    unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH DOCKER_API_VERSION
    export DOCKER_HOST=unix:///var/run/docker.sock
    [[ -S /var/run/docker.sock ]] || fail '缺少本机 /var/run/docker.sock。'
    docker compose version >/dev/null || fail 'Docker Compose v2 不可用。'
    if [[ ${1:-isolated} == trusted ]]; then docker info >/dev/null; return; fi
    docker info --format '{{json .Runtimes}}' | jq -e 'has("runsc")' >/dev/null ||
        fail '本机 Docker 没有可用的 runsc；请配置 gVisor 后再试。'
}
environment() {
    printf '系统：%s %s\n' "$(uname -s)" "$(uname -m)"
    local x
    for x in bash python3 curl sha256sum tar jq docker runsc systemctl kubectl; do
        if command -v "$x" >/dev/null; then printf '  %-14s %s\n' "$x" '可用'; else printf '  %-14s %s\n' "$x" '未在 PATH 中发现'; fi
    done
    if [[ -c /dev/kvm && -r /dev/kvm && -w /dev/kvm ]]; then say 'KVM：当前用户可读写 /dev/kvm'
    else say 'KVM：未发现可读写的 /dev/kvm，无法安装原生桌面'; fi
    [[ -f /sys/fs/cgroup/cgroup.controllers ]] && say 'cgroup：v2' || say 'cgroup：缺少 v2'
    if command -v systemctl >/dev/null; then systemctl --version | sed -n '1p'; fi
    say '环境检查未创建服务、工作区或集群资源。'
}
desktop_install() {
    local both=$1 args=()
    [[ $both != commands ]] || args=(--commands-only)
    linux_host
    require_kvm '当前主机没有可读写的 /dev/kvm。'
    if [[ $both == commands ]]; then say '原生 Firecracker 命令实例：127.0.0.1:17892，不启用桌面。'
    else say 'Firecracker 桌面实例：127.0.0.1:17892。'; fi
    say '此实例需要 systemd 254+、cgroup v2 和 KVM。'
    if [[ $both == yes ]]; then need jq ''; docker_check; say '同一新实例将同时提供 Docker/gVisor 与 Firecracker，保留已有实例。'; fi
    if [[ ${2:-interactive} != approved ]]; then confirm || return 0; fi
    fetch_assets "$desktop"
    mkdir -p "$scratch/desktop"
    tar --no-same-owner -xzf "$scratch/$desktop" -C "$scratch/desktop"
    if [[ $both == yes ]]; then
        fetch_assets "$receipt" "$agent" "$launcher"
        local agent_id
        agent_id=$(bash "$scratch/$launcher" load-accepted-agent "$scratch" "$version")
        args=(--both "$agent_id")
    fi
    bash "$scratch/desktop/goldenhoop-desktop/install.sh" "${args[@]}"
}
docker_install() {
    local mode=${2:-isolated}
    linux_host; need jq ''; need flock ''; docker_check "$mode"
    if [[ $mode == trusted ]]; then say '仅供本机可信代码使用：将显式启用 local-runc-dev。不要用它运行不受信任的任务。'
    else say '将安装 Docker/gVisor，使用 local-gvisor。'; fi
    say "服务仅监听 127.0.0.1:18080；实例配置保存在 $docker_home。已有数据不会被覆盖。"
    if [[ ${1:-interactive} != approved ]]; then confirm || return 0; fi
    fetch_assets "$receipt" "$agent" "$server" "$compose" "$launcher"
    bash "$scratch/$launcher" install-accepted "$scratch" "$version" "$mode"
}
# Persist the signed launchers: the extraction directory goes away on exit.
activate_cluster() {
    local plan_root=$1 helper_root=$2 config=$3 ident unit file log i
    for file in goldenhoop-cluster.py goldenhoop-cluster-service.py; do
        install -m 0500 -- "$helper_root/$file" "$plan_root/$file"
    done
    if [[ -z $config ]]; then
        printf '角色已暂存。准备好专用配置后，运行：sudo python3 -I %q --serve-from %q --service-files <配置绝对路径>\n' \
            "$plan_root/goldenhoop-cluster.py" "$plan_root"
        return
    fi
    ident=$(python3 -I -c 'import json,sys,uuid; print(uuid.UUID(json.load(open(sys.argv[1]))["installation_id"]))' "$plan_root/receipt.json")
    unit="goldenhoop-cluster-$ident.service"
    file="/etc/systemd/system/$unit"
    # Only an installer-generated path goes into a unit. The private path is
    # shell-quoted as data in a root-owned launcher; never read it as shell.
    (set -C; printf '#!/bin/bash\nexec /usr/bin/python3 -IB %q --serve-from %q --service-files %q\n' \
        "$plan_root/goldenhoop-cluster.py" "$plan_root" "$config" > "$plan_root/start-role")
    chmod 0500 -- "$plan_root/start-role"
    if systemctl cat "$unit" >/dev/null 2>&1 || [[ -e $file || -L $file ]]; then
        fail "已有 $unit；保留原实例。检查 systemctl status $unit，不能从新计划接管。"
    fi
    (set -C; printf '%s\n' '[Unit]' "Description=GoldenHoop Kubernetes $ident" 'After=network-online.target' \
        '[Service]' 'Type=exec' 'UMask=0077' 'KillMode=mixed' 'TimeoutStopSec=55' \
        "ExecStart=$plan_root/start-role" 'Restart=on-failure' 'RestartSec=10' \
        '[Install]' 'WantedBy=multi-user.target' > "$file")
    chmod 0644 -- "$file"; systemctl daemon-reload; systemctl enable --now "$unit"
    for ((i=0;i<240;i++)); do
        for log in "$plan_root"/service-observation-*.json; do
            [[ -f $log ]] || continue
            if systemctl is-active --quiet "$unit" && python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); sys.exit(not(d["installation_id"]==sys.argv[2] and d["api_identity_verified"] and d["worker_ready"]))' "$log" "$ident"; then
                say "API 和 worker 已就绪；本次向导没有代跑沙箱。服务回执：$log"
                return
            fi
        done
        systemctl is-failed --quiet "$unit" && break
        sleep 2
    done
    fail "尚未确认 API 和 worker 就绪。保留安装记录；查看 journalctl -u $unit。"
}
cluster_install() {
    local local_mode=${1:-none} backend role context ns config role_node='' scope='' folder prefix plan_id reply
    local args=() service_config=''
    linux_host; need python3 '集群向导需要 Python 3。'
    case $local_mode in
      docker) need jq ''; need flock ''; docker_check
              say "本机：Docker/gVisor，127.0.0.1:18080，配置 $docker_home，独立数据卷。";;
      desktop|both|commands)
              require_kvm '组合安装缺少 /dev/kvm。'
              if [[ $local_mode == both ]]; then need jq ''; docker_check; fi
              if [[ $local_mode == commands ]]; then
                  say '本机：Firecracker 命令模式，127.0.0.1:17892，使用本地 SQLite，不启用桌面。'
              else
                  say "本机：$local_mode，127.0.0.1:17892，桌面 API 使用本地 SQLite，保留实例凭据。"
              fi;;
      none) ;;
      *) fail '无效的组合计划。';;
    esac
    say '集群实例使用独立的凭据、服务地址及元数据。每实例只选一个后端；集群 Firecracker 不提供可休眠桌面。'
    ask '集群后端：1 gVisor  2 Kata  3 Firecracker 节点池  0 返回：'
    case $REPLY in 1) backend=gvisor;; 2) backend=kata;; 3) backend=firecracker;; 0) return 0;; *) fail '未知的集群后端。';; esac
    if [[ $backend == firecracker ]]; then
        ask '集群组件：1 管理范围（不启动服务）  3 单个 KVM Node 角色  4 成组的 API 和 worker  0 返回：'
    else
        ask '集群组件：1 管理范围（不启动服务）  2 Operator 角色  3 单个 Node 角色  4 成组的 API 和 worker  0 返回：'
    fi
    case $REPLY in
      1) role=scope;;
      2) [[ $backend != firecracker ]] || fail 'Firecracker 节点池不支持 Pod Operator；请选择管理范围、KVM 节点或 API 和 worker。'
         role=operator;;
      3) role=node;; 4) role=service;; 0) return 0;; *) fail '未知的集群角色。';;
    esac
    need kubectl '请先配置目标集群的 kubeconfig。'
    ask '受信任 kubeconfig 的绝对路径：'; config=$REPLY
    [[ $config == /* && -f $config ]] || fail '未找到指定的 kubeconfig。'
    ask 'kubeconfig 中的 context 名称：'; context=$REPLY
    ask '此安装独占的 Kubernetes 命名空间：'; ns=$REPLY
    [[ -n $context && -n $ns ]] || fail 'context 和命名空间均不可为空。'
    args=(--backend "$backend" --role "$role" --kubeconfig "$config" --context "$context" --namespace "$ns")
    if [[ $role == node ]]; then ask '已准备的节点准确名称：'; role_node=$REPLY; args+=(--node "$role_node"); fi
    ask '已有本后端 scope JSON 的绝对路径；按回车从集群交互选择：'; scope=$REPLY
    if [[ -n $scope ]]; then [[ $scope == /* && -f $scope ]] || fail 'scope 路径不存在。'; args+=(--scope "$scope"); fi
    if [[ $role == service ]]; then
        ask '本集群实例的私有服务配置 JSON（root，0600，绝对路径）：'
        [[ $REPLY == /* && -f $REPLY && ! -L $REPLY && $(stat -c '%u:%a' -- "$REPLY") == 0:600 ]] || fail '私有配置文件不存在或所有者/权限不符合要求。'
        service_config=$REPLY; args+=(--service-files "$service_config")
        need systemctl '成组运行 API 和 worker 需要 systemd。'
        [[ -d /run/systemd/system ]] || fail '本机没有运行 systemd；不能启动成组服务。'
    fi
    fetch_assets "$kube"
    mkdir -p "$scratch/kube"
    tar --no-same-owner -xzf "$scratch/$kube" -C "$scratch/kube"
    prefix=/var/lib/goldenhoop-installer
    local dir
    for dir in "$prefix" "$prefix/cluster-plans"; do
        if [[ ! -e $dir && ! -L $dir ]]; then mkdir -m 0700 -- "$dir"; fi
        [[ -d $dir && ! -L $dir && $(stat -c '%u:%a' -- "$dir") == 0:700 ]] || fail "计划目录必须为 root 独占 (0700)：$dir"
    done
    folder=$(mktemp -d "$prefix/cluster-plans/plan.XXXXXXXX")
    say "计划将保存在 $folder。预览期间不会写入集群。"
    python3 -I "$scratch/kube/bin/goldenhoop-cluster.py" "${args[@]}" --output "$folder/cluster" --plan-only
    plan_id=$(python3 -I -c 'import hashlib,json,sys; print(hashlib.sha256(json.dumps(json.load(open(sys.argv[1])),sort_keys=True,separators=(",",":"),ensure_ascii=True).encode("ascii")).hexdigest())' "$folder/cluster/plan.json")
    if [[ $local_mode != none ]]; then printf '本机：%s。\n' "$local_mode"; fi
    printf '集群：%s / %s，后端：%s，角色：%s。\n' "$context" "$ns" "$backend" "$role"
    if [[ $local_mode == none ]]; then
        say '确认后仅应用上述集群计划，不安装本机沙箱服务。'
    else
        say '确认后先安装所选本机服务，再复核并应用上述集群计划。集群失败时保留已安装的本机实例。'
    fi
    confirm || return 0
    case $local_mode in
      docker) docker_install approved;; desktop) desktop_install no approved;;
      both) desktop_install yes approved;; commands) desktop_install commands approved;;
    esac
    python3 -I "$scratch/kube/bin/goldenhoop-cluster.py" "${args[@]}" --output "$folder/cluster" --confirm-plan "$plan_id"
    if [[ $role != scope ]]; then activate_cluster "$folder/cluster" "$scratch/kube/bin" "$service_config"; fi
    say "请在 $folder/cluster/receipt.json 查看已验证范围。服务启动和实际运行时任务须分别验收。"
}
combined() {
    ask '同时部署独立的本机和集群实例。本机选择：1 Docker/gVisor  2 Firecracker 桌面  3 两种运行时  4 Firecracker 命令模式  0 返回：'
    case $REPLY in
      1) cluster_install docker;; 2) cluster_install desktop;; 3) cluster_install both;;
      4) cluster_install commands;; 0) return 0;; *) fail '未知本机组合。';;
    esac
}
manage() {
    ask '管理已有实例：1 Docker/gVisor  2 Firecracker 桌面  3 查看跨版本升级和备份指南  0 返回：'
    local mode=$REPLY tool=/usr/local/bin/goldenhoop-desktop
    case $mode in
      1) linux_host
         [[ -d $docker_home ]] || fail '未发现由向导创建的 Docker 实例。'
         ask '1 查看  2 诊断并重新启动  3 停止并卸载服务（保留卷和凭据）  0 返回：'
         case $REPLY in 1) mode=status;; 2) mode=repair;; 3) mode=uninstall;; 0) return;; *) fail '未知操作';; esac
         [[ $mode == status ]] || { confirm || return 0; }
         fetch_assets "$launcher"
         bash "$scratch/$launcher" manage "$docker_home" "$version" "$mode";;
      2) linux_host
         [[ -x $tool ]] || fail '未发现由向导安装的桌面实例。'
         ask '1 诊断  2 真实沙箱验证  3 卸载（保留数据）  4 修复并启动原版本服务  0 返回：'
         case $REPLY in 1) mode=doctor;; 2) mode=smoke;; 3) mode=uninstall;; 4) mode=repair;; 0) return;; *) fail '未知操作';; esac
         [[ $mode == doctor ]] || { confirm || return 0; }
         "$tool" "$mode";;
      3) say '现有实例保持原样。跨版本前先核对安装 ID、排空任务、停写，并按实际存储位置备份。'
         say 'SQLite 升级指南验证的是停服后的数据库副本；Compose 数据卷、制品和凭据需要分别保留。'
         say 'https://mark0-cn.github.io/GoldenHoop/docs/single-host-upgrade.html';;
      0) return;; *) fail '未知实例类别';;
    esac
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
    say '0  返回'
    ask '请选择：'
    case $REPLY in 1) desktop_install no;; 2) desktop_install yes;; 3) cluster_install;; 4) manage;; 5) combined;; 6) desktop_install commands;; 7) docker_install interactive trusted;; 0) return;; *) fail '未知选项';; esac
}
case $# in
  0) ;;
  1) case $1 in --check) environment; exit;; -h|--help) say '用法：sudo bash goldenhoop-install.sh；只读检查：bash goldenhoop-install.sh --check'; exit;; *) fail '未知参数';; esac;;
  *) fail '无需输入版本或运行时参数';;
esac
while :; do
    printf '\nGoldenHoop %s · %s\n' "$version" "${offline:+离线安装}"
    say '1  可休眠桌面：保存正在运行的程序，稍后从原处继续（Linux KVM）'
    say '2  普通沙箱：运行隔离的命令和文件任务（Docker + gVisor）'
    say '3  高级部署：双运行时、已有 Kubernetes 或管理现有安装'
    say '4  离线包：从同一 Release 的本机制品安装'
    say '5  只检查环境'
    say '6  部署到已有 Kubernetes 集群：请先准备好目标集群'
    say '7  单机 + Kubernetes 集群：本机和已有集群各运行一个独立实例'
    say '0  退出'
    ask '请输入编号：'
    case $REPLY in
      1) desktop_install no;; 2) docker_install;; 3) advanced;;
      4) ask "离线包路径（goldenhoop-offline-linux-amd64-$version.tar.gz）："
         [[ -f $REPLY && -r $REPLY ]] || fail '离线包不存在或不可读。'
         offline=$(realpath -e -- "$REPLY"); say '已切换为离线模式；请选择要部署的服务。';;
      5) environment;; 6) cluster_install;; 7) combined;;
      0) exit;; *) say '请输入 0 到 7 之间的编号。';;
    esac
done
