#!/usr/bin/env bash
# installer-menu-contract: 3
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
offline='' scratch='' docker_plan='' cached_release='' dependency_cache='' dependency_selection=''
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
bootstrap_helper() {
    scratch_dir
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
    [[ -n $offline && $dependency_selection != custom ]] || return 0
    if [[ $dependency_selection == "$offline:$1" ||
          ($dependency_selection == "$offline:both" && ($1 == docker || $1 == k3s)) ]]; then return 0; fi
    dependency_cache=''
    dependency_selection=''
    local name expected archive
    offline_dependency_helper
    name=$(python3 -IB "$scratch/offline_deps.py" --name "$version" "$1" 2>/dev/null) || return 0
    expected=$(pins | awk -v name="$name" '$2 == name { print $1 }')
    archive="${offline%/*}/$name"
    # Only the rendered release entry supplies the digest. A file next to the
    # release archive never grants itself permission to install system packages.
    if [[ $expected =~ ^[a-f0-9]{64}$ && -r $archive ]]; then
        load_offline_dependencies "$archive" "$expected"
        dependency_selection="$offline:$1"
    fi
}
cluster_bootstrap_helpers() {
    bootstrap_helper
    if [[ ! -f $scratch/cluster_bootstrap.py ]]; then
        cat >"$scratch/cluster_bootstrap.py" <<'GOLDENHOOP_CLUSTER_BOOTSTRAP'
@GOLDENHOOP_INSTALLER_CLUSTER_BOOTSTRAP@
GOLDENHOOP_CLUSTER_BOOTSTRAP
        cat >"$scratch/cluster_storage.py" <<'GOLDENHOOP_CLUSTER_STORAGE'
@GOLDENHOOP_INSTALLER_CLUSTER_STORAGE@
GOLDENHOOP_CLUSTER_STORAGE
    fi
}
# Offline files are data, never scripts to source. Only requested, regular,
# pinned members can become files in our private extraction directory.
fetch_assets() {
    local name digest
    [[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]] ||
        fail '这是源码模板，请使用 GitHub Release 中的 goldenhoop-install.sh。'
    [[ -z $dependency_cache || -n $offline ]] || fail '请先选择 4 并指定同版 GoldenHoop 离线发行包。'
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
                if [[ -n $cached_release ]]; then
                    [[ -f $cached_release/$name && ! -L $cached_release/$name ]] || fail "制品缓存缺少 $name"
                    cp -- "$cached_release/$name" "$scratch/$name"
                else
                    curl -q --fail --silent --show-error --location --retry 2 --proto '=https' --proto-redir '=https' \
                        "https://github.com/mark0-cn/GoldenHoop/releases/download/v$version/$name" -o "$scratch/$name"
                fi
            fi
            (cd "$scratch" && printf '%s  %s\n' "$digest" "$name" | sha256sum --strict --status -c -) ||
                fail "文件与本版验收摘要不符：$name"
        done
    fi
}
need() { command -v "$1" >/dev/null || fail "缺少 $1。$2"; }

agent_tools() {
    local choice name archive digest image endpoint workspace proxy tls rule index
    local -a options=() names=(python nodejs rust browser office ai-coding data-analysis vscode)
    say '1  生成 MCP 客户端配置，凭据通过客户端环境变量提供'
    say '2  测试 MCP 工具与 API 连接'
    say '3  为指定沙箱签发 24 小时读写和执行密钥'
    say '4  查看当前系统用户的本机 MCP 客户端'
    say '5  在线构建官方环境模板'
    say '6  导入离线模板归档'
    say '7  调整桌面联网授权，恢复后需要重新授权'
    say '0  返回'
    ask '请选择操作：'; choice=$REPLY
    case $choice in
      0) return;;
      1|2|3) ask '实例 API 地址（本机桌面回车使用 http://127.0.0.1:17892）：'
         endpoint=${REPLY:-http://127.0.0.1:17892};;
      4) ;;
      5|6)
         need docker '请在执行主机上准备 Docker。'
         say '1 Python  2 Node.js  3 Rust  4 Chromium + Playwright  5 办公工具'
         say '6 AI 编程  7 Jupyter 数据分析  8 VS Code  0 返回。可休眠桌面由主菜单 1 安装。'
         ask '请选择模板：'; index=$REPLY
         [[ $index =~ ^[1-8]$ ]] || return 0
         name=${names[index-1]}
         if [[ $choice == 6 ]]; then
             ask '可信 Docker 归档绝对路径：'; archive=$REPLY
             ask '归档 SHA-256：'; digest=$REPLY
             ask '导出时的镜像 ID（sha256:开头）：'; image=$REPLY
             [[ $archive == /* && $digest =~ ^[a-f0-9]{64}$ && $image =~ ^sha256:[a-f0-9]{64}$ ]] || fail '归档参数无效。'
         else
             [[ -z $offline ]] || fail '离线模式请选择导入模板归档。'
         fi
         say "将准备本机 Docker 标签 goldenhoop-env/$name:1，已有同名标签将更新。"
         confirm || return 0;;
      7)
         ask '本机桌面工作区 UUID：'; workspace=$REPLY
         say '1 完全离线   2 指定域名   3 指定内网服务   4 通过 HTTP 或 HTTPS 代理访问指定域名'
         ask '选择访问模式：'; choice=$REPLY
         case $choice in
           1) options+=(--offline);;
           2|3|4)
              [[ $choice != 3 ]] || options+=(--private)
              while :; do
                  ask '授权目标，格式为 域名=IPv4:端口，输入空行结束：'; rule=$REPLY
                  [[ -n $rule ]] || break
                  options+=(--allow "$rule")
              done
              if [[ $choice == 4 ]]; then
                  ask '代理 IPv4:端口：'; proxy=$REPLY; options+=(--proxy "$proxy")
                  ask 'HTTPS 代理证书域名，普通 HTTP 代理留空：'; tls=$REPLY
                  [[ -z $tls ]] || options+=(--tls-name "$tls")
              fi;;
           *) return 0;;
         esac
         say "将替换工作区 $workspace 的联网授权。"
         confirm || return 0
         /usr/local/bin/goldenhoop-desktop network "$workspace" "${options[@]}"
         return;;
      *) return 0;;
    esac
    fetch_assets "$kube"
    local dir tool
    dir=$(mktemp -d "$scratch/tools.XXXXXXXX")
    tar --no-same-owner -xzf "$scratch/$kube" -C "$dir"
    tool=$dir/bin/goldenhoop
    case $choice in
      1) "$tool" --endpoint "$endpoint" mcp --config
         say '客户端安装同版 goldenhoop CLI，启动客户端前配置 GOLDENHOOP_API_TOKEN。';;
      2|3)
         if [[ $choice == 3 ]]; then
             ask '限定沙箱 UUID：'; workspace=$REPLY
             [[ $workspace =~ ^[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}$ ]] || fail '无效 UUID。'
             printf '{"permissions":["read","write","execute"],"resources":{"sandboxes":["%s"]},"expires_at":"%s"}\n' \
               "$workspace" "$(date -u -d '+24 hours' +%FT%TZ)" > "$dir/key.json"
             say '密钥只显示一次，请在私密终端操作。'; confirm || return 0
         fi
         ( IFS= read -rs -p '输入实例 API 令牌：' GOLDENHOOP_API_TOKEN
           printf '\n' >&2
           export GOLDENHOOP_API_TOKEN
           if [[ $choice == 2 ]]; then "$tool" --endpoint "$endpoint" mcp --check
           else "$tool" --endpoint "$endpoint" keys create "$dir/key.json"; fi );;
      4) "$tool" mcp --clients;;
      5) "$tool" catalog build "$name";;
      6) "$tool" catalog import "$name" "$archive" "$digest" "$image";;
    esac
}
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
    need systemctl '原生 Firecracker 需要 systemd 254+。'
    systemd_version=$(systemctl --version | awk 'NR==1 {print $2}')
    [[ $systemd_version =~ ^[0-9]+$ && $systemd_version -ge 254 && -d /run/systemd/system ]] ||
        fail "原生 Firecracker 需要运行中的 systemd 254+；检测到 ${systemd_version:-不可用}。可选择 Docker/gVisor。"
    [[ -f /sys/fs/cgroup/cgroup.controllers ]] || fail '原生 Firecracker 需要 cgroup v2。'
    require_kvm '当前主机没有可读写的 /dev/kvm。'
    if [[ ! -e /etc/goldenhoop-desktop/install.json ]]; then
        python3 -IB -c 'import shutil,sys; checks=(("/opt",3),("/var/lib",12)); low=[f"{p} 需要 {size} GiB 可用空间" for p,size in checks if shutil.disk_usage(p).free<size*1024**3]; sys.exit("；".join(low) if low else 0)' ||
            fail '原生 Firecracker 安装前空间不足。'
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
    local x
    for x in bash python3 curl sha256sum tar jq docker runsc systemctl kubectl; do
        if command -v "$x" >/dev/null; then printf '  %-14s %s\n' "$x" '可用'; else printf '  %-14s %s\n' "$x" '未在 PATH 中发现'; fi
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
    say '普通沙箱：使用本机 Docker + Compose v2 + runsc；Ubuntu 22.04 / 24.04 联网时可按计划补齐。'
    say '新建 K3s：需要运行中的 systemd、私网接口和空闲的集群端口。已有集群：选择证书校验的 kubeconfig 和已准备的本机节点。'
    if [[ $(uname -s)/$(uname -m) == Linux/x86_64 ]]; then mode_checks
    else say '服务端各模式均需要 Linux x86-64。'; fi
    say '环境检查未创建服务、工作区或集群资源。'
}
mode_checks() {
    local got home path
    local -a flags=() cluster_flags=()
    if got=$(desktop_check 2>&1); then say '  1 可休眠桌面：可用。主机满足 KVM、systemd、cgroup 和空间检查。'
    else say "  1 可休眠桌面：需要系统前提。$got"; fi
    if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[a-z]+\.[0-9]+)?$ ]] ||
       ! command -v python3 >/dev/null; then
        say '  2、6 详细检查需要已渲染的发行版向导和 Python 3.10+。'
        return
    fi
    cluster_bootstrap_helpers
    [[ -z $offline ]] || flags=(--offline)
    [[ -z $offline ]] || cluster_flags=(--offline)
    if [[ -n $offline && -n $dependency_cache ]]; then flags+=(--dependency-dir "$dependency_cache" --release "$version"); fi
    if got=$(python3 -IB "$scratch/bootstrap.py" docker --check "${flags[@]}" 2>&1); then
        printf '  2 普通沙箱：%s\n' "$got"
    else say "  2 普通沙箱：需要人工处理。$got"; fi
    if [[ -n $offline && -z $dependency_cache ]]; then say '  6 → 1 新建 K3s：请另备同版 K3s 离线系统依赖包。'
    elif got=$(python3 -IB "$scratch/cluster_bootstrap.py" --check-k3s "${cluster_flags[@]}" 2>&1); then
        printf '  6 → 1 新建 K3s：%s\n' "$got"
    else say "  6 → 1 新建 K3s：需要人工处理。$got"; fi
    home=$(getent passwd "${SUDO_USER:-$(id -un)}" | cut -d: -f6)
    if find_kubectl; then
        for path in "${KUBECONFIG:-}" "$home/.kube/config" /etc/kubernetes/admin.conf /etc/rancher/k3s/k3s.yaml \
            /var/lib/goldenhoop-installer/k3s/installation-kubeconfig.json; do
            if [[ $path == /* && -f $path && -r $path ]]; then
                say '  6 → 2 已有 Kubernetes：发现 kubeconfig。选择 context 后核对节点、权限和存储。'
                return
            fi
        done
    fi
    say '  6 → 2 已有 Kubernetes：需准备 kubectl 和可读的 kubeconfig，或在向导中指定路径。'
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
    [[ $both != commands ]] || args=(--commands-only)
    linux_host
    desktop_check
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
docker_preview() {
    linux_host; need python3 '安装向导需要 Python 3.10+。'
    bootstrap_helper
    autoselect_offline_dependencies docker
    local flags=()
    [[ -z $offline ]] || flags=(--offline)
    if [[ -n $dependency_cache ]]; then
        [[ -n $offline ]] || fail '请先选择 4 并指定同版 GoldenHoop 离线发行包。'
        flags+=(--dependency-dir "$dependency_cache" --release "$version")
    fi
    docker_plan="$(mktemp -d "$scratch/docker-plan.XXXXXXXX")/plan.json"
    python3 -IB "$scratch/bootstrap.py" docker --plan "$docker_plan" "${flags[@]}"
}
docker_apply() {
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
    bash "$scratch/$launcher" install-accepted "$scratch" "$version" "$mode"
    if [[ $smoke == yes ]]; then bash "$scratch/$launcher" smoke-accepted "$scratch" "$version"; fi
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
              desktop_check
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
select_cluster() {
    local home path current choice snapshot i=0 j=0
    local -a available=() contexts=()
    home=$(getent passwd "${SUDO_USER:-root}" | cut -d: -f6)
    for path in "${KUBECONFIG:-}" "$home/.kube/config" /etc/kubernetes/admin.conf /etc/rancher/k3s/k3s.yaml \
        /var/lib/goldenhoop-installer/k3s/installation-kubeconfig.json; do
        [[ $path == /* && -f $path && -r $path ]] || continue
        if [[ " ${available[*]} " != *" $path "* ]]; then available+=("$path"); fi
    done
    for path in "${available[@]}"; do ((i+=1)); printf '%s  %s\n' "$i" "$path"; done
    ask '输入 kubeconfig 编号，或输入受信任文件的绝对路径（0 返回）：'
    if [[ $REPLY == 0 ]]; then return 1; fi
    if [[ $REPLY =~ ^[1-9][0-9]{0,2}$ && $REPLY -le $i ]]; then
        config=${available[REPLY-1]}
    else
        config=$REPLY
    fi
    [[ $config == /* && -f $config ]] || fail '未找到指定的 kubeconfig。'
    mapfile -t contexts < <(kubectl --kubeconfig "$config" config get-contexts -o name)
    (( ${#contexts[@]} > 0 )) || fail 'kubeconfig 没有可选 context。'
    current=$(kubectl --kubeconfig "$config" config current-context 2>/dev/null || true)
    for choice in "${contexts[@]}"; do
        ((j+=1))
        if [[ $choice == "$current" ]]; then printf '%s  %s（当前）\n' "$j" "$choice"
        else printf '%s  %s\n' "$j" "$choice"; fi
    done
    ask '输入 context 编号或准确名称（回车使用当前 context）：'
    if [[ $REPLY =~ ^[1-9][0-9]{0,2}$ && $REPLY -le $j ]]; then context=${contexts[REPLY-1]}
    else context=${REPLY:-$current}; fi
    [[ -n $context ]] || fail '请明确选择 context。'
    snapshot="$(mktemp -d "$scratch/kube-context.XXXXXXXX")/selected.json"
    kubectl --kubeconfig "$config" --context "$context" config view --minify --flatten --raw -o json >"$snapshot" ||
        fail '无法读取所选 context。'
    cat "$snapshot" |
        python3 -IB -c 'import json,sys; d=json.load(sys.stdin); k=d["clusters"][0]["cluster"]; u=d["users"][0]["user"]; sys.exit(not(k["server"].startswith("https://") and not k.get("insecure-skip-tls-verify") and not {"exec","auth-provider"} & u.keys()))' ||
        fail '完整路径需要静态、校验证书的 kubeconfig；其他凭据提供方可使用单角色路径。'
    config=$snapshot
}
cluster_online() {
    cluster_applied=no
    local mode=$1 local_mode=$2 config='' context='' node runtime_class cri_socket ns storage_class spec plan
    local -a args=()
    linux_host; need python3 '集群向导需要 Python 3.10+。'
    if [[ $local_mode == docker || $local_mode == both ]]; then autoselect_offline_dependencies both
    else autoselect_offline_dependencies k3s; fi
    if [[ -z $offline ]]; then
        [[ -z $dependency_cache ]] || fail '请先选择 4 并指定同版 GoldenHoop 离线发行包。'
        need curl '需要从上游取已固定的制品。'
    else
        [[ -n $dependency_cache ]] || fail '请另备同版 K3s 离线系统依赖包，或从单角色路径部署到已准备的集群。'
    fi
    cluster_bootstrap_helpers
    if [[ $mode == existing ]]; then
        find_kubectl || fail '接入已有集群需要 kubectl 或向导已安装的 K3s 客户端。'
        select_cluster || return 0
        kubectl --kubeconfig "$config" --context "$context" --request-timeout=20s get nodes
        node=$(hostname | tr '[:upper:]' '[:lower:]')
        ask "本机在集群中的节点名称（回车用 $node）："; node=${REPLY:-$node}
        kubectl --kubeconfig "$config" --context "$context" --request-timeout=20s get runtimeclass
        ask '已准备的 runsc-loopback RuntimeClass 名称：'; runtime_class=$REPLY
        cri_socket=/run/containerd/containerd.sock
        if [[ -S /run/k3s/containerd/containerd.sock ]]; then cri_socket=/run/k3s/containerd/containerd.sock; fi
        ask "本机 containerd CRI socket（回车用 $cri_socket）："; cri_socket=${REPLY:-$cri_socket}
        args=(--kubeconfig "$config" --context "$context" --node "$node" --runtime-class "$runtime_class" --cri-socket "$cri_socket")
        ask '存储：1 新建专用 PostgreSQL/S3 和持久卷  2 使用已有外部存储  0 返回：'
        case $REPLY in
          1) kubectl --kubeconfig "$config" --context "$context" --request-timeout=20s get storageclass
             ask '用于这两项服务的 StorageClass：'; storage_class=$REPLY
             [[ -n $storage_class ]] || fail '请明确选择 StorageClass。'
             args+=(--storage-class "$storage_class");;
          2) ask '私有外部存储 JSON 的绝对路径：'; spec=$REPLY
             [[ $spec == /* && -f $spec ]] || fail '未找到私有外部存储配置。'
             args+=(--external-storage "$spec");;
          0) return;; *) fail '未知存储选项';;
        esac
    fi
    ask '专用工作负载命名空间（回车用 goldenhoop）：'; ns=${REPLY:-goldenhoop}
    case $local_mode in
      docker) docker_preview
              say "本机：Docker/gVisor，127.0.0.1:18080，保留 $docker_home 中的凭据与数据。";;
      desktop|commands) desktop_check; say "本机：原生 Firecracker $local_mode，127.0.0.1:17892，保留原实例数据。";;
      both) desktop_check; docker_preview
            say '本机：Docker/gVisor 与 Firecracker 共用 127.0.0.1:17892，独立于集群实例。';;
    esac
    plan="$(mktemp -d "$scratch/cluster-plan.XXXXXXXX")/plan.json"
    args+=(--namespace "$ns" --version "$version" --plan "$plan")
    [[ -z $dependency_cache ]] || args+=(--dependency-dir "$dependency_cache")
    python3 -IB "$scratch/cluster_bootstrap.py" "$mode" "${args[@]}"
    confirm || { docker_plan=''; return 0; }
    fetch_assets "$kube" "$receipt" "$agent"
    mkdir -p "$scratch/complete-kube"
    tar --no-same-owner -xzf "$scratch/$kube" -C "$scratch/complete-kube"
    case $local_mode in
      docker) docker_install approved;; desktop) desktop_install no approved;;
      both) docker_apply; desktop_install yes approved;; commands) desktop_install commands approved;;
    esac
    python3 -IB "$scratch/cluster_bootstrap.py" "$mode" "${args[@]}" --apply --assets "$scratch" --bundle "$scratch/complete-kube"
    cluster_applied=yes
}
cluster_multinode() {
    local local_mode=${1:-none} join_node join_machine join_address
    say '先创建或继续本机专用 K3s 控制节点及其 GoldenHoop/gVisor 安装。'
    say '后续 agent 仅加入 K3s；要运行 GoldenHoop 沙箱，还需在目标节点单独完成已验证的运行时接入。'
    say 'host-gw 要求节点之间的私网二层直通。'
    cluster_online k3s "$local_mode"
    [[ ${cluster_applied:-no} == yes ]] || return 0
    ask '控制节点已安装。现在为一个 agent 生成短时加入文件？1 是  0 稍后：'
    case $REPLY in
      0) return 0;;
      1) ask '目标节点名称：'; join_node=$REPLY
         ask '目标节点 /etc/machine-id（32 位小写十六进制）：'; join_machine=$REPLY
         ask '目标节点私网 IPv4：'; join_address=$REPLY
         say '文件含短时凭据和长期管理密钥，必须通过受保护渠道传送。'
         confirm || return 0
         python3 -IB "$scratch/cluster_bootstrap.py" --join-token-create-bound "$join_node" "$join_machine" "$join_address";;
      *) fail '未知操作';;
    esac
}
cluster_deployment() {
    local local_mode=${1:-none}
    ask 'Kubernetes：1 新建单节点 K3s + gVisor  2 接入已有集群并完整部署 gVisor  3 单角色高级安装  4 新建多节点 K3s  5 管理专用 K3s 节点  0 返回：'
    case $REPLY in
      1) cluster_online k3s "$local_mode";;
      2) cluster_online existing "$local_mode";;
      3) cluster_install "$local_mode";;
      4) cluster_multinode "$local_mode";;
      5) [[ $local_mode == none ]] || fail '组合安装请先完成两套实例；节点管理从主菜单 6 进入。'; manage_k3s;;
      0) return;;
      *) fail '未知集群部署方式';;
    esac
}
combined() {
    local target=${1:-cluster_deployment}
    ask '同时部署独立的本机和集群实例。本机选择：1 Docker/gVisor  2 Firecracker 桌面  3 两种运行时  4 Firecracker 命令模式  0 返回：'
    case $REPLY in
      1) "$target" docker;; 2) "$target" desktop;; 3) "$target" both;;
      4) "$target" commands;; 0) return 0;; *) fail '未知本机组合。';;
    esac
}
discover_local() {
    say '本机安装记录（只读；发现记录不代表服务健康或拥有操作权限）：'
    if [[ -d $docker_home && ! -L $docker_home && -f $docker_home/receipt && ! -L $docker_home/receipt ]]; then
        say '  Docker：发现向导安装记录；请选择 Docker 管理中的查看或诊断以验证。'
    else say '  Docker：未发现完整的向导安装记录。'; fi
    if [[ -f /etc/goldenhoop-desktop/install.json && ! -L /etc/goldenhoop-desktop/install.json ]]; then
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
    say '先停止接收请求、收束沙箱及后台工作，停止所有数据库写入者；同时单独备份制品、卷和凭据。'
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
    say '1 备份  2 校验备份  3 恢复到新卷  4 备份并准备升级  5 启用候选并启动  6 放弃未启用的候选'
    ask '7 仅切换到候选，继续停写  8 回滚尚未启动的切换  0 返回：'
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
          switch) say '只切换配置，服务保持停止。核对卷映射后，可用本版向导 8 → 1 → 2 启动，或选 8 → 8 → 8 回滚。';;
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
    ask '专用 K3s：1 列出节点  2 创建凭据  3 撤销凭据  4 查看记录  5 绑定目标  6 确认加入  7 封锁调度  8 排空  9 恢复调度  10 生成退役请求  11 确认退役  0 返回：'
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
          say '将仅为本实例已确认、已排空且无任何 Pod 的 agent 生成退役请求。'
          confirm || return 0
          python3 -IB "$scratch/cluster_bootstrap.py" --agent-retire-prepare "$join_request";;
      11) ask '加入记录编号：'; local join_request=$REPLY
          [[ $join_request =~ ^[a-f0-9]{32}$ ]] || fail '加入记录编号无效。'
          ask '目标机生成的 root 私有退役回执绝对路径：'; local retire_receipt=$REPLY
          [[ $retire_receipt == /* ]] || fail '需要回执绝对路径。'
          say '将校验目标 agent 停机回执，并以 Node UID 前置条件删除节点对象；不删除目标数据。'
          confirm || return 0
          python3 -IB "$scratch/cluster_bootstrap.py" --agent-retire-confirm "$join_request" "$retire_receipt";;
      0) return;; *) fail '未知专用 K3s 操作';;
    esac
}
manage() {
    ask '管理已有实例：1 Docker/gVisor  2 Firecracker 桌面  3 查看跨版本升级和备份指南  4 发现本机安装和状态  5 导出或核对 Docker 配置计划  6 主机 SQLite 离线备份与迁移检查  7 专用 K3s 节点和短时凭据  8 Docker 备份、还原和升级  0 返回：'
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
         say 'SQLite 升级指南验证的是停服后的数据库副本；Compose 数据卷、制品和凭据需要分别保留。'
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
    ask '部署计划：1 生成可复用配置  2 按配置安装  0 返回：'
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
case $# in
  0) ;;
  1) case $1 in --check) environment; exit;; -h|--help)
       say '用法：sudo bash goldenhoop-install.sh [--cached-release 同版制品目录]'
       say '离线系统依赖：sudo bash goldenhoop-install.sh --offline-deps 依赖包 SHA256'
       say '批量执行已审核的同版安装计划：sudo bash goldenhoop-install.sh --apply-plan /root/goldenhoop.json'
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
if [[ -f $docker_home/receipt || -f /etc/goldenhoop-desktop/install.json ||
      -f /var/lib/goldenhoop-installer/k3s/owner.json ]]; then
    discover_local
    say '已发现安装记录。选择 8 查看状态、管理组件、备份、恢复或升级。'
fi
while :; do
    printf '\nGoldenHoop %s · %s\n' "$version" "${offline:+离线安装}"
    say '1  可休眠桌面：保存正在运行的程序，稍后从原处继续（Linux KVM）'
    say '2  普通沙箱：运行隔离的命令和文件任务（Docker + gVisor）'
    say '3  高级部署：双运行时、已有 Kubernetes 或管理现有安装'
    say '4  离线包：从同一 Release 的本机制品安装'
    say '5  只检查环境'
    say '6  Kubernetes 集群：单节点、多节点、已有集群和节点管理'
    say '7  单机 + Kubernetes 集群：本机和集群各运行一个独立实例'
    say '8  管理已有安装：状态、组件、备份恢复、版本升级和集群节点'
    say '9  手动指定资产，将本机作为 agent 加入专用 K3s'
    say '10 停止本机专用 K3s agent 并生成退役回执'
    say '11 自动准备依赖并将本机作为 agent 加入专用 K3s'
    say '12 Agent 工具：配置 MCP、准备环境模板、设置桌面联网'
    say '0  退出'
    ask '请输入编号：'
    case $REPLY in
      1) desktop_install no;; 2) docker_install;; 3) advanced;;
      12) agent_tools;;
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
         confirm || continue
         python3 -IB "$scratch/cluster_bootstrap.py" --join-k3s-agent "$join_file" "$join_binary" "$join_images";;
      10) linux_host; need python3 '退役需要 Python 3。'; cluster_bootstrap_helpers
          ask '控制节点生成的 root 私有退役请求绝对路径：'; retire_request=$REPLY
          ask '新的 root 私有退役回执绝对路径：'; retire_output=$REPLY
          [[ $retire_request == /* && $retire_output == /* ]] || fail '需要两个绝对路径。'
          say '仅在本机 CRI 没有沙箱和容器时停止已验证的专用 agent；保留原数据目录。'
          confirm || continue
          python3 -IB "$scratch/cluster_bootstrap.py" --agent-retire-local "$retire_request" "$retire_output";;
      11) linux_host; need python3 '加入需要 Python 3。'; cluster_bootstrap_helpers
          ask '控制节点生成的 root 私有加入文件绝对路径：'; join_file=$REPLY
          [[ $join_file == /* ]] || fail '需要加入文件的绝对路径。'
          say '将使用同版离线 K3s 依赖包，或联网下载固定摘要的 K3s、镜像和 runsc。'
          say 'host-gw 节点需要私网二层直通；加入 K3s 本身不会启用 GoldenHoop 节点路由。'
          confirm || continue
          if [[ -n $offline ]]; then
              autoselect_offline_dependencies k3s
              [[ -n $dependency_cache ]] || fail '请先准备并选择同版 K3s 离线系统依赖包。'
              python3 -IB "$scratch/cluster_bootstrap.py" --join-k3s-agent-offline "$join_file" "$dependency_cache"
          else
              [[ -z $dependency_cache ]] || fail '自制离线依赖需要先选择同版离线发行包。'
              need curl '联网准备需要 curl。'
              python3 -IB "$scratch/cluster_bootstrap.py" --join-k3s-agent-online "$join_file"
          fi;;
      0) exit;; *) say '请输入 0 到 12 之间的编号。';;
    esac
done
