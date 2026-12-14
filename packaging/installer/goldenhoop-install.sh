#!/usr/bin/env bash
# installer-menu-contract: 4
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
readonly installer_root=/var/lib/goldenhoop-installer
offline='' scratch='' docker_plan='' cached_release='' dependency_cache='' dependency_selection=''
pins() {
    cat <<'GOLDENHOOP_SHA256'
@GOLDENHOOP_INSTALLER_DIGESTS@
GOLDENHOOP_SHA256
}

# Keep release pins, the original script path and input handling independent
# of the display language. Both language branches are rendered at build time.
export GOLDENHOOP_INSTALL_VERSION="$version"
export GOLDENHOOP_MIRRORS="${GOLDENHOOP_MIRRORS:-}"
menu_version=3
if [[ -t 0 ]]; then menu_version=4; fi
requested_lang=${GOLDENHOOP_LANG:-}
while (($#)); do
    case $1 in
        --menu-v4) menu_version=4;;
        --menu-v3) menu_version=3;;
        --lang) requested_lang=${2:?--lang en | zh-CN}; shift;;
        --mirror)
            GOLDENHOOP_MIRRORS="${GOLDENHOOP_MIRRORS:+$GOLDENHOOP_MIRRORS$'\n'}${2:?--mirror https://host/path}"
            shift;;
        *) break;;
    esac
    shift
done
if [[ -z $requested_lang ]]; then
    case ${LC_ALL:-${LC_MESSAGES:-${LANG:-C}}} in
        zh*|ZH*) requested_lang=zh-CN;;
        en*|EN*) requested_lang=en;;
        *) if [[ -t 0 ]]; then requested_lang=en; else requested_lang=zh-CN; fi;;
    esac
fi
case ${requested_lang,,} in
    zh|zh-cn|zh_cn) export GOLDENHOOP_LANG=zh-CN;;
    en|en-us|en_us) export GOLDENHOOP_LANG=en;;
    *) printf '%s\n' 'Use --lang en or --lang zh-CN.' >&2; exit 2;;
esac

language_menu() {
    choose 'Language / 语言' '1 English' '2 简体中文' '0 ↩'
    case $REPLY in
        1) GOLDENHOOP_LANG=en;;
        2) GOLDENHOOP_LANG=zh-CN;;
    esac
    # Only the rendered helpers contain localized strings. Preserve selected
    # media and cached archive bytes when replacing them.
    if [[ -n $scratch ]]; then
        rm -f -- "$scratch"/{bootstrap,installer_download,cluster_bootstrap,cluster_runtime,cluster_storage,cluster_recovery,offline_deps,managed_data,https_access}.py
    fi
    reload_ui=yes
}

load_ui() {
    if [[ $GOLDENHOOP_LANG == zh-CN ]]; then
# BEGIN installer messages
fail() { printf 'GoldenHoop: %s\n' "$*" >&2; exit 1; }
say() { printf '%s\n' "$*"; }
ask() {
    printf '%s ' "$1" >&2
    IFS= read -r REPLY || exit 0
    if [[ ${menu_version:-3} == 4 && $BASH_SUBSHELL -gt 0 && $REPLY == :back ]]; then exit 0; fi
}
confirm() {
    if [[ $menu_version == 4 && -t 0 ]]; then
        choose '确认执行以上计划？' '0 返回，取消本次操作' '1 确认执行'
    else
        ask '确认执行以上计划？1 确认，0 取消：'
    fi
    [[ $REPLY == 1 || $REPLY == YES ]]
}
phase() {
    if [[ $menu_version == 4 ]]; then printf '\n━━ %s ━━\n' "$1"; fi
}
scratch_dir() {
    [[ -n $scratch ]] && return
    scratch=$(mktemp -d /var/tmp/goldenhoop-wizard.XXXXXXXX) || fail '无法在 /var/tmp 创建私有暂存目录。请检查空间和权限。'
    trap 'rm -rf -- "$scratch"' EXIT
}
download_helper() {
    scratch_dir
    [[ ! -f $scratch/installer_download.py ]] || return 0
    cat >"$scratch/installer_download.py" <<'GOLDENHOOP_INSTALLER_DOWNLOAD'
@GOLDENHOOP_INSTALLER_DOWNLOAD@
GOLDENHOOP_INSTALLER_DOWNLOAD
}
bootstrap_helper() {
    download_helper
    if [[ ! -f $scratch/bootstrap.py ]]; then
        cat >"$scratch/bootstrap.py" <<'GOLDENHOOP_BOOTSTRAP'
@GOLDENHOOP_INSTALLER_BOOTSTRAP@
GOLDENHOOP_BOOTSTRAP
    fi
}
offline_dependency_helper() {
    scratch_dir
    [[ ! -f $scratch/offline_deps.py ]] || return 0
    cat >"$scratch/offline_deps.py" <<'GOLDENHOOP_OFFLINE_DEPS'
@GOLDENHOOP_INSTALLER_OFFLINE_DEPS@
GOLDENHOOP_OFFLINE_DEPS
}
load_offline_dependencies() {
    offline_dependency_helper
    dependency_cache=$(mktemp -d "$scratch/dependencies.XXXXXXXX")
    python3 -IB "$scratch/offline_deps.py" "$1" "$2" "$dependency_cache" "$version"
}
autoselect_offline_dependencies() {
    if [[ $dependency_selection == custom ]]; then
        # Each menu action has a private staging directory. The operator's
        # dependency cache survives between actions, its Python helper does not.
        offline_dependency_helper
        return 0
    fi
    [[ -n $offline ]] || return 0
    if [[ $dependency_selection == "$offline:$1" ||
          ($dependency_selection == "$offline:both" && ($1 == docker || $1 == k3s)) ]]; then return 0; fi
    dependency_cache=''
    dependency_selection=''
    local name expected archive
    offline_dependency_helper
    name=$(python3 -IB "$scratch/offline_deps.py" --name "$version" "$1" 2>/dev/null) || return 0
    expected=$(pins | awk -v name="$name" '$2 == name { print $1 }')
    archive="${offline%/*}/$name"
    if [[ $1 != both && ! -r $archive ]]; then
        local combined_name
        combined_name=$(python3 -IB "$scratch/offline_deps.py" --name "$version" both)
        if [[ -r ${offline%/*}/$combined_name ]]; then
            name=$combined_name
            archive="${offline%/*}/$name"
            expected=$(pins | awk -v name="$name" '$2 == name { print $1 }')
        fi
    fi
    # Only the rendered release entry supplies the digest. A file next to the
    # release archive never grants itself permission to install system packages.
    if [[ $expected =~ ^[a-f0-9]{64}$ && -r $archive ]]; then
        phase "校验系统依赖包  $name"
        load_offline_dependencies "$archive" "$expected"
        dependency_selection="$offline:$1"
    elif [[ $menu_version == 4 ]]; then
        say "如需离线补齐依赖，请将 $name 与发行包放在同一目录。"
        say "下载页  https://github.com/mark0-cn/GoldenHoop/releases/tag/v$version"
    fi
}
cluster_bootstrap_helpers() {
    bootstrap_helper
    if [[ ! -f $scratch/cluster_bootstrap.py ]]; then
        cat >"$scratch/cluster_bootstrap.py" <<'GOLDENHOOP_CLUSTER_BOOTSTRAP'
@GOLDENHOOP_INSTALLER_CLUSTER_BOOTSTRAP@
GOLDENHOOP_CLUSTER_BOOTSTRAP
        cat >"$scratch/cluster_runtime.py" <<'GOLDENHOOP_CLUSTER_RUNTIME'
@GOLDENHOOP_INSTALLER_CLUSTER_RUNTIME@
GOLDENHOOP_CLUSTER_RUNTIME
        cat >"$scratch/cluster_storage.py" <<'GOLDENHOOP_CLUSTER_STORAGE'
@GOLDENHOOP_INSTALLER_CLUSTER_STORAGE@
GOLDENHOOP_CLUSTER_STORAGE
        cat >"$scratch/cluster_recovery.py" <<'GOLDENHOOP_CLUSTER_RECOVERY'
@GOLDENHOOP_INSTALLER_CLUSTER_RECOVERY@
GOLDENHOOP_CLUSTER_RECOVERY
    fi
}
# Offline files are data, never scripts to source. Only requested, regular,
# pinned members can become files in our private extraction directory.
fetch_assets() {
    local name digest
    [[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]] ||
        fail '这是源码模板，请使用 GitHub Release 中的 goldenhoop-install.sh。'
    [[ -z $dependency_cache || -n $offline ]] || fail '请先切换到同版 GoldenHoop 离线发行包。'
    scratch_dir
    pins >"$scratch/pins"
    phase "核对安装文件  $(source_title)"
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
                if [[ -n $cached_release ]]; then
                    [[ -f $cached_release/$name && ! -L $cached_release/$name ]] || fail "本地安装包目录缺少 $name"
                    cp -- "$cached_release/$name" "$scratch/$name"
                else
                    need python3 '下载与校验需要 Python 3.10+。'
                    download_helper
                    python3 -IB "$scratch/installer_download.py" \
                        "https://github.com/mark0-cn/GoldenHoop/releases/download/v$version/$name" "$scratch/$name" "$digest"
                fi
            fi
            (cd "$scratch" && printf '%s  %s\n' "$digest" "$name" | sha256sum --strict --status -c -) ||
                fail "文件与本版验收摘要不符：$name"
        done
    fi
}
need() { command -v "$1" >/dev/null || fail "缺少 $1。$2"; }

@GOLDENHOOP_INSTALLER_AGENT_TOOLS@

find_kubectl() {
    command -v kubectl >/dev/null && return
    local bin=/var/lib/goldenhoop-installer/k3s
    if [[ -f $bin/kubectl && ! -L $bin && ! -L $bin/kubectl &&
          $(stat -c '%u:%a' -- "$bin" "$bin/kubectl") == $'0:700\n0:700' ]]; then
        export PATH="$bin:$PATH"
    fi
    command -v kubectl >/dev/null
}
linux_host() {
    [[ $(uname -s)/$(uname -m) == Linux/x86_64 ]] || fail '服务端需要 Linux x86-64。Windows 可用 Edge 或 SDK 接入。'
    [[ $EUID == 0 ]] || fail '部署需要 sudo；仅检查环境可用普通用户。'
}
require_kvm() { [[ -c /dev/kvm && -r /dev/kvm && -w /dev/kvm ]] || fail "$1"; }
desktop_check() {
    local systemd_version
    if desktop_retired; then
        fail '旧桌面已卸载，原数据仍保留。请使用新的主机安装桌面。'
    fi
    need systemctl '原生 Firecracker 需要 systemd 254+。'
    systemd_version=$(systemctl --version | awk 'NR==1 {print $2}')
    if [[ -z $systemd_version ]]; then systemd_version='不可用'; fi
    [[ $systemd_version =~ ^[0-9]+$ && $systemd_version -ge 254 && -d /run/systemd/system ]] ||
        fail "需要 systemd 254+，当前 $systemd_version。可换用满足条件的 Linux 主机。"
    [[ -f /sys/fs/cgroup/cgroup.controllers ]] || fail '原生 Firecracker 需要 cgroup v2。'
    require_kvm '当前主机没有可读写的 /dev/kvm。'
    if [[ ! -e /etc/goldenhoop-desktop/install.json ]]; then
        python3 -IB - <<'GOLDENHOOP_DISK' || fail '原生 Firecracker 安装前空间不足。'
import shutil
import sys
checks = (("/opt", 3), ("/var/lib", 12))
low = [f"{p} 需要 {size} GiB 可用空间" for p, size in checks if shutil.disk_usage(p).free < size * 1024**3]
sys.exit("；".join(low) if low else 0)
GOLDENHOOP_DISK
    fi
}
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
    local x path
    for x in bash python3 curl sha256sum tar jq docker runsc systemctl kubectl; do
        if command -v "$x" >/dev/null; then printf '  %-14s %s\n' "$x" '可用'; continue; fi
        path=''
        case $x in
            kubectl) path="$installer_root/k3s/kubectl";;
            runsc) for path in "$installer_root"/gvisor-*/runsc; do [[ ! -x $path ]] || break; done;;
        esac
        if [[ -n $path && -f $path && -x $path && ! -L $path ]]; then printf '  %-14s 向导专用  %s\n' "$x" "$path"
        else printf '  %-14s %s\n' "$x" '未在 PATH 中发现'; fi
    done
    if [[ -c /dev/kvm && -r /dev/kvm && -w /dev/kvm ]]; then say 'KVM：当前用户可读写 /dev/kvm'
    else say 'KVM：未发现可读写的 /dev/kvm，无法安装原生桌面'; fi
    [[ -f /sys/fs/cgroup/cgroup.controllers ]] && say 'cgroup：v2' || say 'cgroup：缺少 v2'
    local version_number
    if command -v systemctl >/dev/null; then
        systemctl --version | sed -n '1p'
        version_number=$(systemctl --version | awk 'NR==1 {print $2}')
        if [[ $version_number =~ ^[0-9]+$ && $version_number -lt 254 ]]; then
            say '原生 Firecracker：需要 systemd 254+；此版本不能运行。'
        fi
    fi
    say '普通沙箱：使用本机 Docker + Compose v2 + runsc；Ubuntu 22.04 / 24.04 联网时可按计划补齐依赖。'
    say '新建 K3s：需要运行中的 systemd、私网接口和空闲的集群端口。已有集群：选择证书校验的 kubeconfig 和已准备的本机节点。'
    if [[ $(uname -s)/$(uname -m) == Linux/x86_64 ]]; then mode_checks
    else say '服务端各模式均需要 Linux x86-64。'; fi
    say '环境检查未创建服务、工作区或集群资源。'
}
mode_checks() {
    local got home path
    local -a flags=() cluster_flags=()
    if got=$(desktop_check 2>&1); then say '  可休眠桌面：可用。主机满足 KVM、systemd、cgroup 和空间检查。'
    else say "  可休眠桌面：暂不可用。$got"; fi
    if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[a-z]+\.[0-9]+)?$ ]] ||
       ! command -v python3 >/dev/null; then
        say '  单机沙箱和 K3s 详细检查需要发行版向导和 Python 3.10+。'
        return
    fi
    cluster_bootstrap_helpers
    [[ -z $offline ]] || flags=(--offline)
    [[ -z $offline ]] || cluster_flags=(--offline)
    autoselect_offline_dependencies docker
    if [[ -n $offline && -n $dependency_cache ]]; then flags+=(--dependency-dir "$dependency_cache" --release "$version"); fi
    if got=$(python3 -IB "$scratch/bootstrap.py" docker --check "${flags[@]}" 2>&1); then
        printf '  单机沙箱：%s\n' "$got"
    else say "  单机沙箱：需要人工处理。$got"; fi
    autoselect_offline_dependencies k3s
    if [[ -n $offline && -z $dependency_cache ]]; then say '  新建 K3s：请另备同版 K3s 离线系统依赖包。'
    elif got=$(python3 -IB "$scratch/cluster_bootstrap.py" --check-k3s "${cluster_flags[@]}" 2>&1); then
        printf '  新建 K3s：%s\n' "$got"
    else say "  新建 K3s：需要人工处理。$got"; fi
    home=$(getent passwd "${SUDO_USER:-$(id -un)}" | cut -d: -f6)
    if find_kubectl; then
        for path in "${KUBECONFIG:-}" "$home/.kube/config" /etc/kubernetes/admin.conf /etc/rancher/k3s/k3s.yaml \
            /var/lib/goldenhoop-installer/k3s/installation-kubeconfig.json; do
            if [[ $path == /* && -f $path && -r $path ]]; then
                say '  已有 Kubernetes：发现 kubeconfig。选择 context 后核对节点、权限和存储。'
                return
            fi
        done
    fi
    say '  已有 Kubernetes：需准备 kubectl 和可读的 kubeconfig，或在向导中指定路径。'
}
desktop_checkpoint() {
    local action=$1 tool=/usr/local/bin/goldenhoop-desktop id endpoint bucket
    local -a args=()
    case $action in
      prepare-restart|prepare-handoff)
        say '请先休眠所有桌面并回收其他任务。此操作会停写，核实回收后停止专用服务。'
        if [[ $action == prepare-handoff ]]; then
            say '仅适用于兼容节点和独占迁移的原始存储。须保留整个安装、文件系统身份和原路径。'
            ask '目标节点的 /etc/machine-id：'
            args=(--target-machine-id "$REPLY")
        fi;;
      archive-checkpoint|fetch-checkpoint)
        say '使用管理员配置的 AWS CLI 与已停写的本机检查点。恢复需要保留原安装账本。'
        ask '快照 UUID：'; id=$REPLY
        ask 'S3 HTTPS 地址：'; endpoint=$REPLY
        ask '存储桶：'; bucket=$REPLY
        args=(--capture "$id" --endpoint "$endpoint" --bucket "$bucket");;
    esac
    confirm || return 0
    "$tool" "$action" "${args[@]}"
}
desktop_install() {
    local both=$1 args=()
    phase '检查本机 Firecracker 环境'
    [[ $both != commands ]] || args=(--commands-only)
    [[ $both != scheduled ]] || args=(--kubernetes-placement "$installer_root/desktop-scheduler/placement.json")
    linux_host
    desktop_check
    if [[ $both == commands ]]; then say '原生 Firecracker 命令实例：127.0.0.1:17892，不启用桌面。'
    else say 'Firecracker 桌面实例：127.0.0.1:17892。'; fi
    say '需要 systemd 254+、cgroup v2 和 KVM。新装空间要求为 /opt 3 GiB、/var/lib 12 GiB。'
    if [[ $both == yes ]]; then
        if [[ $menu_version == 4 && ${2:-interactive} != approved ]]; then docker_preview
        else need jq ''; docker_check; fi
        say '同一新实例将同时提供 Docker/gVisor 与 Firecracker。'
    fi
    if [[ ${2:-interactive} != approved ]]; then confirm || return 0; fi
    fetch_assets "$desktop"
    mkdir -p "$scratch/desktop"
    tar --no-same-owner -xzf "$scratch/$desktop" -C "$scratch/desktop"
    if [[ $both == yes ]]; then
        fetch_assets "$receipt" "$agent" "$launcher"
        if [[ -n $docker_plan ]]; then docker_apply; fi
        local agent_id
        agent_id=$(bash "$scratch/$launcher" load-accepted-agent "$scratch" "$version")
        args=(--both "$agent_id")
    fi
    phase '安装原生服务，检查 API 和 worker 就绪状态'
    bash "$scratch/desktop/goldenhoop-desktop/install.sh" "${args[@]}"
    if [[ $menu_version == 4 ]]; then
        phase '本机服务已就绪'
        if [[ $both == commands ]]; then connection 17892 /etc/goldenhoop-desktop/token 'Firecracker 命令模式'
        else connection 17892 /etc/goldenhoop-desktop/token '可休眠桌面'; fi
    fi
}
docker_preview() {
    phase '检查 Docker、Compose、gVisor 和本机端口'
    linux_host; need python3 '安装向导需要 Python 3.10+。'
    bootstrap_helper
    autoselect_offline_dependencies docker
    local flags=()
    [[ -z $offline ]] || flags=(--offline)
    if [[ -n $dependency_cache ]]; then
        [[ -n $offline ]] || fail '请先切换到同版 GoldenHoop 离线发行包。'
        flags+=(--dependency-dir "$dependency_cache" --release "$version")
    fi
    docker_plan="$(mktemp -d "$scratch/docker-plan.XXXXXXXX")/plan.json"
    python3 -IB "$scratch/bootstrap.py" docker --plan "$docker_plan" "${flags[@]}"
}
docker_apply() {
    phase '按已确认的计划准备系统依赖'
    local flags=()
    [[ -z $offline ]] || flags=(--offline)
    [[ -z $dependency_cache ]] || flags+=(--dependency-dir "$dependency_cache" --release "$version")
    python3 -IB "$scratch/bootstrap.py" docker --plan "$docker_plan" "${flags[@]}" --apply
    docker_plan=''
    docker_check
}
docker_install() {
    local mode=${2:-isolated} smoke=no
    linux_host
    if [[ $mode == trusted || (${1:-interactive} == approved && -z $docker_plan) ]]; then
        need jq ''; need flock ''; docker_check "$mode"
    elif [[ ${1:-interactive} != approved ]]; then docker_preview; fi
    if [[ $mode == trusted ]]; then say '仅供本机可信代码使用：将显式启用 local-runc-dev。不要用它运行不受信任的任务。'
    else say '将安装 Docker/gVisor，使用 local-gvisor。'; fi
    say "服务仅监听 127.0.0.1:18080；实例配置保存在 $docker_home。已有数据不会被覆盖。"
    if [[ ${1:-interactive} != approved ]]; then confirm || return 0; fi
    fetch_assets "$receipt" "$agent" "$server" "$compose" "$launcher"
    if [[ $mode == isolated && -n $docker_plan ]]; then docker_apply; smoke=yes; fi
    phase '启动单机沙箱服务'
    bash "$scratch/$launcher" install-accepted "$scratch" "$version" "$mode"
    if [[ $smoke == yes ]]; then
        phase '验证沙箱执行、文件读写和资源回收'
        bash "$scratch/$launcher" smoke-accepted "$scratch" "$version"
    fi
    if [[ $menu_version == 4 ]]; then
        phase '单机服务已就绪'
        connection 18080 "$docker_home/.env 中的 GOLDENHOOP_API_TOKEN" '单机沙箱'
    fi
}
# Persist the signed launchers: the extraction directory goes away on exit.
@GOLDENHOOP_INSTALLER_CLUSTER_MENU@

discover_local() {
    say '本机安装记录（只读；发现记录不代表服务健康或拥有操作权限）：'
    if [[ -d $docker_home && ! -L $docker_home && -f $docker_home/receipt && ! -L $docker_home/receipt ]]; then
        say '  Docker：发现向导安装记录；请选择 Docker 管理中的查看或诊断以验证。'
    else say '  Docker：未发现完整的向导安装记录。'; fi
    if desktop_retired; then
        say '  Firecracker：旧桌面已卸载，原配置、令牌和数据仍保留。'
    elif desktop_record; then
        say '  Firecracker：发现安装记录；请选择桌面管理中的诊断以验证。'
    else say '  Firecracker：未发现安装记录。'; fi
    if [[ -f /var/lib/goldenhoop-installer/k3s/owner.json && ! -L /var/lib/goldenhoop-installer/k3s/owner.json ]]; then
        say '  K3s：发现本机所有权记录；不代表集群或工作负载已就绪。'
        if [[ -d /run/systemd/system ]] && command -v systemctl >/dev/null; then
            if systemctl is-active --quiet goldenhoop-k3s.service; then
                say '  K3s 服务：active（集群健康尚未验证）。'
            else say '  K3s 服务：未报告 active；请检查 systemctl status goldenhoop-k3s.service。'; fi
        else say '  K3s 服务：无法读取本机 systemd 状态。'; fi
    else say '  K3s：未发现本机所有权记录；已有外部集群不在此检查范围。'; fi
    say '本次检查未读取凭据，也未修改服务或数据。'
}
prepare_host_sqlite_upgrade() {
    linux_host
    need sha256sum '需要校验候选二进制。'
    need python3 '需要核验候选程序的所有权。'
    local binary expected db installation schema destination actual
    say '离线准备会读取停写后的 SQLite，并在新的私有目录中生成备份、迁移副本和摘要；不会切换服务或恢复数据。'
    say '请先暂停新任务，等沙箱和后台任务结束，再停止所有写入数据库的服务。请另行备份任务文件、数据卷和登录凭据。'
    ask '已独立验证的候选 goldenhoopd 绝对路径：'; binary=$REPLY
    [[ $binary == /* && -f $binary && ! -L $binary && -x $binary ]] || fail '候选程序必须是绝对路径上的可执行普通文件。'
    [[ $(stat -c '%u:%a' -- "$binary") =~ ^0:(500|555|700|755)$ ]] || fail '候选程序须为 root 所有且不可由其他用户写入。'
    python3 -I - "$binary" <<'GOLDENHOOP_CANDIDATE_PATH'
import os, stat, sys
from pathlib import Path
path = Path(sys.argv[1])
if os.path.realpath(path) != str(path):
    sys.exit('候选程序路径不能包含符号链接或别名。')
for parent in path.parents:
    info = parent.stat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != 0 or info.st_mode & 0o022:
        sys.exit('候选程序的所有父目录须为 root 所有且不可由其他用户写入。')
GOLDENHOOP_CANDIDATE_PATH
    ask '候选程序可信 SHA-256：'; expected=$REPLY
    [[ $expected =~ ^[a-f0-9]{64}$ ]] || fail 'SHA-256 格式无效。'
    actual=$(sha256sum -- "$binary"); [[ ${actual%% *} == "$expected" ]] || fail '候选程序摘要不匹配。'
    ask '已停止写入的原 SQLite 数据库绝对路径：'; db=$REPLY
    [[ $db == /* && -f $db && ! -L $db ]] || fail '数据库路径无效。'
    ask '原安装 ID（UUID）：'; installation=$REPLY
    [[ $installation =~ ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$ ]] || fail '安装 ID 格式无效。'
    ask '原数据库 schema 版本：'; schema=$REPLY
    [[ $schema =~ ^[1-9][0-9]{0,8}$ ]] || fail 'schema 版本格式无效。'
    ask '新备份目录绝对路径（父目录已存在且为 root 私有目录）：'; destination=$REPLY
    [[ $destination == /* && ! -e $destination && ! -L $destination ]] || fail '输出必须是尚不存在的绝对路径。'
    say '候选程序会再次检查数据库、锁、身份和排空状态；若检查失败，不会发布结果目录。'
    confirm || return 0
    env -i PATH="$PATH" "$binary" --database "$db" prepare-sqlite-upgrade \
        --installation "$installation" --from-schema "$schema" --output "$destination"
    say '离线副本已准备。恢复前仍需核对摘要和独立数据；一旦接纳新写入，不得直接覆盖回滚。'
}
managed_data() {
    local action ident=''
    linux_host
    need python3 '需要 Python 3.10+。'
    need jq '请安装 jq。'
    say '受管 Docker 维护。开始前请排空任务并保持停写；备份保存在 /var/lib/goldenhoop-installer/docker-backups。'
    choose '选择数据操作' '1 备份' '2 校验备份' '3 恢复到新卷' '4 备份并准备升级' \
        '5 启用候选并启动' '6 放弃未启用的候选' '7 仅切换到候选，继续停写' \
        '8 回滚尚未启动的切换' '0 返回'
    case $REPLY in
      1) action=backup;; 2) action=verify;; 3) action=restore;; 4) action=upgrade;;
      5) action=activate;; 6) action=discard;; 7) action=switch;; 8) action=rollback;;
      0) return;; *) fail '未知数据操作';;
    esac
    case $action in
      verify|restore) ask '备份编号：'; ident=$REPLY;;
      activate|discard|switch|rollback) ask '候选编号：'; ident=$REPLY;;
    esac
    if [[ $action != verify ]]; then
        case $action in
          activate) say '将原子切换并启动候选。新写入开始后，恢复旧备份会丢失后续写入。';;
          switch) say '只切换配置，服务保持停止。核对卷映射后，可在管理中心修复并启动，或在受管 Docker 菜单回滚。';;
          rollback) say '将恢复原配置和卷映射，保留候选。两组卷必须均未挂载，且数据与切换前一致。';;
          discard) say '将删除未启用的候选副本。';;
          *) say '将停止本机受管服务并保留原卷。完成后可选择启用候选，或用原版向导修复并启动原服务。';;
        esac
        confirm || return 0
    fi
    scratch_dir
    cat >"$scratch/managed_data.py" <<'GOLDENHOOP_MANAGED_DATA'
@GOLDENHOOP_INSTALLER_MANAGED_DATA@
GOLDENHOOP_MANAGED_DATA
    case $action in
      upgrade|restore) fetch_assets "$receipt" "$agent" "$server" "$compose" "$launcher";;
      activate) fetch_assets "$launcher";;
    esac
    python3 -IB "$scratch/managed_data.py" "$action" "$ident" "$scratch" "$version"
    if [[ $action == activate ]]; then
        bash "$scratch/$launcher" manage "$docker_home" "$version" repair
    fi
}
manage_k3s() {
    linux_host; need python3 '专用 K3s 管理需要 Python 3。'; cluster_bootstrap_helpers
    choose '专用 K3s 控制节点' '1 列出节点' '2 创建加入凭据' '3 撤销凭据' '4 查看加入记录' \
        '5 绑定目标工作节点' '6 确认加入并撤销凭据' '7 封锁调度' '8 排空节点' \
        '9 恢复调度' '10 生成移除请求' '11 确认移除工作节点' '0 返回'
    case $REPLY in
      1) python3 -IB "$scratch/cluster_bootstrap.py" --list-managed-k3s-nodes;;
      2) say '凭据 10 分钟到期，撤销前可重复使用；只在 root 私有文件中保存。'
         confirm || return 0
         python3 -IB "$scratch/cluster_bootstrap.py" --join-token-create;;
      3) ask '加入记录编号：'; local join_request=$REPLY
         [[ $join_request =~ ^[a-f0-9]{32}$ ]] || fail '加入记录编号无效。'
         confirm || return 0
         python3 -IB "$scratch/cluster_bootstrap.py" --join-token-revoke "$join_request";;
      4) python3 -IB "$scratch/cluster_bootstrap.py" --join-token-records;;
      5) ask '加入记录编号：'; local join_request=$REPLY
         [[ $join_request =~ ^[a-f0-9]{32}$ ]] || fail '加入记录编号无效。'
         ask '目标节点名称：'; local join_node=$REPLY
         ask '目标节点 /etc/machine-id（32 位小写十六进制）：'; local join_machine=$REPLY
         ask '目标节点私网 IPv4：'; local join_address=$REPLY
         confirm || return 0
         python3 -IB "$scratch/cluster_bootstrap.py" --join-target-bind "$join_request" "$join_node" "$join_machine" "$join_address";;
      6) ask '加入记录编号：'; local join_request=$REPLY
         [[ $join_request =~ ^[a-f0-9]{32}$ ]] || fail '加入记录编号无效。'
         confirm || return 0
         python3 -IB "$scratch/cluster_bootstrap.py" --join-target-confirm "$join_request";;
      7|8|9) local node_operation=$REPLY
         ask '已确认加入的记录编号：'; local join_request=$REPLY
         [[ $join_request =~ ^[a-f0-9]{32}$ ]] || fail '加入记录编号无效。'
         case $node_operation in
           7) node_operation=--agent-cordon; say '只封锁本安装记录对应的非控制面 agent。';;
           8) node_operation=--agent-drain; say '使用 Kubernetes Eviction 并遵守 PDB；本地临时卷和独立 Pod 会阻止排空。';;
           9) node_operation=--agent-resume; say '只恢复由本向导标记封锁的节点。';;
         esac
         confirm || return 0
         python3 -IB "$scratch/cluster_bootstrap.py" "$node_operation" "$join_request";;
      10) ask '已排空节点的加入记录编号：'; local join_request=$REPLY
          [[ $join_request =~ ^[a-f0-9]{32}$ ]] || fail '加入记录编号无效。'
          say '只有已登记的工作节点上所有任务都已结束、所有 Pod 都已移走，才能生成移除请求。'
          confirm || return 0
          python3 -IB "$scratch/cluster_bootstrap.py" --agent-retire-prepare "$join_request";;
      11) ask '加入记录编号：'; local join_request=$REPLY
          [[ $join_request =~ ^[a-f0-9]{32}$ ]] || fail '加入记录编号无效。'
          ask '请输入工作节点生成的停机确认文件的完整路径（仅 root 可读）：'; local retire_receipt=$REPLY
          [[ $retire_receipt == /* ]] || fail '请提供以 / 开头的完整文件路径。'
          say '向导将核对停机确认文件和节点 ID，从集群移除该节点。节点上的数据会保留。'
          confirm || return 0
          python3 -IB "$scratch/cluster_bootstrap.py" --agent-retire-confirm "$join_request" "$retire_receipt";;
      0) return;; *) fail '未知专用 K3s 操作';;
    esac
}
manage() {
    if [[ $# == 1 ]]; then REPLY=$1; else
    ask '管理已有实例：1 Docker/gVisor  2 Firecracker 桌面  3 查看跨版本升级和备份指南  4 发现本机安装和状态  5 导出或核对 Docker 配置计划  6 主机 SQLite 离线备份与迁移检查  7 专用 K3s 节点和短时凭据  8 Docker 备份、还原和升级  0 返回：'
    fi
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
         ask '1 诊断  2 真实沙箱验证  3 卸载（保留数据）  4 修复并启动  5 准备重启  6 准备跨节点移交  7 归档快照至 S3  8 从 S3 恢复缺失对象  0 返回：'
         case $REPLY in
           1) mode=doctor;; 2) mode=smoke;; 3) mode=uninstall;; 4) mode=repair;;
           5) desktop_checkpoint prepare-restart; return;;
           6) desktop_checkpoint prepare-handoff; return;;
           7) desktop_checkpoint archive-checkpoint; return;;
           8) desktop_checkpoint fetch-checkpoint; return;;
           0) return;; *) fail '未知操作';;
         esac
         [[ $mode == doctor ]] || { confirm || return 0; }
         "$tool" "$mode";;
      3) say '现有实例保持原样。跨版本前先核对安装 ID、排空任务、停写，并按实际存储位置备份。'
         say '请按 SQLite 升级指南在数据库副本上检查升级结果。另行保存 Compose 数据卷、任务文件和登录凭据。'
         say 'https://mark0-cn.github.io/GoldenHoop/docs/single-host-upgrade.html';;
      4) discover_local;;
      5) linux_host
         ask 'Docker 配置计划：1 导出  2 导入并核对  3 核对并重新应用本机现有配置  0 返回：'
         case $REPLY in 1) mode=export-plan;; 2) mode=check-plan;; 3) mode=reapply-plan;; 0) return;; *) fail '未知计划操作';; esac
         ask '计划文件绝对路径（父目录 root:0700，文件 root:0600）：'
         local plan_path=$REPLY
         [[ $plan_path == /* ]] || fail '需要计划文件的绝对路径。'
         if [[ $mode == reapply-plan ]]; then
             say '仅在计划与当前同版 Docker 配置一致时重新启动现有 Compose 服务；不会导入凭据或替换卷。'
             confirm || return 0
         fi
         fetch_assets "$launcher"
         bash "$scratch/$launcher" manage "$docker_home" "$version" "$mode" "$plan_path";;
      6) prepare_host_sqlite_upgrade;;
      8) managed_data;;
      7) manage_k3s;;
      0) return;; *) fail '未知实例类别';;
    esac
}
@GOLDENHOOP_INSTALLER_DEPLOYMENT_PLAN@

@GOLDENHOOP_INSTALLER_OPERATIONS@

@GOLDENHOOP_INSTALLER_WIZARD@

# The TLS frontend is a separate process. No API or worker changes its bind.
access_helper() {
    scratch_dir
    [[ ! -f $scratch/https_access.py ]] || return 0
    cat >"$scratch/https_access.py" <<'GOLDENHOOP_HTTPS_ACCESS'
@GOLDENHOOP_INSTALLER_HTTPS_ACCESS@
GOLDENHOOP_HTTPS_ACCESS
}

@GOLDENHOOP_INSTALLER_HTTPS_MENU@

@GOLDENHOOP_INSTALLER_MANAGEMENT@

legacy_action() {
    case $1 in
      1) desktop_install no;; 2) docker_install;; 3) advanced;;
      12) agent_tools;;
      13) quota_menu;;
      14) backup_menu;;
      4) ask "离线包路径（goldenhoop-offline-linux-amd64-$version.tar.gz）："
         [[ -f $REPLY && -r $REPLY ]] || fail '离线包不存在或不可读。'
         offline=$(realpath -e -- "$REPLY"); say '已切换为离线模式；请选择要部署的服务。';;
      5) environment;; 6) cluster_deployment;; 7) combined;; 8) manage;;
      9) linux_host; need python3 '加入需要 Python 3。'; cluster_bootstrap_helpers
         say '需要已准备的 runsc、同版固定 K3s 二进制和离线镜像；host-gw 节点须在可直通的私网二层。'
         ask '控制节点生成的 root 私有加入文件绝对路径：'; join_file=$REPLY
         ask '固定版本 K3s 二进制绝对路径：'; join_binary=$REPLY
         ask '固定版本 K3s 离线镜像归档绝对路径：'; join_images=$REPLY
         [[ $join_file == /* && $join_binary == /* && $join_images == /* ]] || fail '需要三个绝对路径。'
         confirm || return 0
         python3 -IB "$scratch/cluster_bootstrap.py" --join-k3s-agent "$join_file" "$join_binary" "$join_images";;
      10) linux_host; need python3 '移除工作节点需要 Python 3。'; cluster_bootstrap_helpers
          ask '请输入控制节点生成的移除请求文件的完整路径（仅 root 可读）：'; retire_request=$REPLY
          ask '停机确认文件保存到哪里？请输入新文件的完整路径（仅 root 可读）：'; retire_output=$REPLY
          [[ $retire_request == /* && $retire_output == /* ]] || fail '需要两个绝对路径。'
          say '仅在本机 CRI 没有沙箱和容器时停止已验证的专用 agent；保留原数据目录。'
          confirm || return 0
          python3 -IB "$scratch/cluster_bootstrap.py" --agent-retire-local "$retire_request" "$retire_output";;
      11) linux_host; need python3 '加入需要 Python 3。'; cluster_bootstrap_helpers
          ask '控制节点生成的 root 私有加入文件绝对路径：'; join_file=$REPLY
          [[ $join_file == /* ]] || fail '需要加入文件的绝对路径。'
          say '将使用同版离线 K3s 依赖包，或联网下载固定摘要的 K3s、镜像和 runsc。'
          say 'host-gw 节点需要私网二层直通；加入 K3s 本身不会启用 GoldenHoop 节点路由。'
          confirm || return 0
          if [[ -n $offline ]]; then
              autoselect_offline_dependencies k3s
              [[ -n $dependency_cache ]] || fail '请先准备并选择同版 K3s 离线系统依赖包。'
              python3 -IB "$scratch/cluster_bootstrap.py" --join-k3s-agent-offline "$join_file" "$dependency_cache"
          else
              [[ -z $dependency_cache ]] || fail '自制离线依赖需要先选择同版离线发行包。'
              need curl '联网准备需要 curl。'
              python3 -IB "$scratch/cluster_bootstrap.py" --join-k3s-agent-online "$join_file"
          fi;;
      0) exit;; *) say '请输入 0 到 14 之间的编号。';;
    esac
}

parse_arguments() {
case $# in
  0) ;;
  1) case $1 in --check) environment; exit;; -h|--help)
       say '用法：sudo bash goldenhoop-install.sh [--cached-release 同一版本的安装包目录]'
       say '离线系统依赖：sudo bash goldenhoop-install.sh --offline-deps 依赖包 SHA256'
       say '批量执行已审核的同版安装计划：sudo bash goldenhoop-install.sh --apply-plan /root/goldenhoop.json'
       say '交互终端使用新版菜单。脚本请显式指定 --menu-v4 或 --menu-v3，默认沿用旧数字协议。'
       say '语言选择：--lang en 或 --lang zh-CN。使用 L 切换当前向导语言。'
       say '下载源：--mirror https://mirror.example.org/goldenhoop，可重复指定。'
       say '只读检查：bash goldenhoop-install.sh --check'; exit;; *) fail '未知参数';; esac;;
  2) if [[ $1 == --apply-plan ]]; then deployment_file apply "$2"; exit; fi
     [[ $1 == --cached-release && -d $2 ]] || fail '请指定已下载的同版发行包目录。'
     cached_release=$(realpath -e -- "$2");;
  3) [[ $1 == --offline-deps && -r $2 && $3 =~ ^[a-f0-9]{64}$ ]] || fail '需要离线依赖包和可信 SHA-256。'
     linux_host
     need python3 '离线依赖需要 Python 3.10+。'
     load_offline_dependencies "$(realpath -e -- "$2")" "$3"; dependency_selection=custom;;
  *) fail '无需输入版本或运行时参数';;
esac
}

legacy_menu() {
if [[ -f $docker_home/receipt || -f /etc/goldenhoop-desktop/install.json ||
      -f /var/lib/goldenhoop-installer/k3s/owner.json ]]; then
    discover_local
    say '已发现安装记录。选择 8 查看状态、管理组件、备份、恢复或升级。'
fi
while :; do
    printf '\nGoldenHoop %s · %s\n' "$version" "$(source_title)"
    printf '%s\n' \
        '1  可休眠桌面：保存正在运行的程序，稍后从原处继续（Linux KVM）' \
        '2  普通沙箱：运行隔离的命令和文件任务（Docker + gVisor）' \
        '3  高级部署：双运行时、已有 Kubernetes 或管理现有安装' \
        '4  离线包：从同一 Release 的本机制品安装' \
        '5  只检查环境' \
        '6  Kubernetes 集群：单节点、多节点、已有集群和节点管理' \
        '7  单机 + Kubernetes 集群：本机和集群各运行一个独立实例' \
        '8  管理已有安装：状态、组件、备份恢复、版本升级和集群节点' \
        '9  手动指定资产，将本机作为 agent 加入专用 K3s' \
        '10 停止本机专用 K3s agent 并生成退役回执' \
        '11 自动准备依赖并将本机作为 agent 加入专用 K3s' \
        '12 Agent 工具：配置 MCP、准备环境模板、设置桌面联网' \
        '13 安装实例配额：查看当前用量和调整上限' \
        '14 灾备管理：创建、列出、验证、隔离恢复或演练' \
        '0  退出'
    ask '请输入编号：'
    legacy_action "$REPLY"
done
}
# END installer messages
    else
@GOLDENHOOP_INSTALLER_ENGLISH@
    fi
}

load_ui
# Installer entry
if [[ -n $GOLDENHOOP_MIRRORS ]]; then
    download_helper
    python3 -IB "$scratch/installer_download.py" --check-mirrors
fi
parse_arguments "$@"
if [[ $menu_version == 4 ]]; then
    home=auto
    reload_ui=yes
    while [[ $reload_ui == yes ]]; do
        reload_ui=no
        wizard
        if [[ $reload_ui == yes ]]; then load_ui; fi
    done
else
    legacy_menu
fi
