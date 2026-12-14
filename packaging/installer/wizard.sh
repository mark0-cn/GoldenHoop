# The terminal and the release-test driver use the same named actions. Plain
# numeric input redirected from older scripts keeps the v3 protocol.
choose() {
    local title=$1 entry key keys='' cursor=0 typed='' seq='' count i
    shift
    local -a rows=("$@")
    count=${#rows[@]}
    say "$title"
    for entry in "${rows[@]}"; do
        say "  $entry"
        keys+=" ${entry%% *} "
    done
    if [[ ! -t 0 || ! -t 2 || ${TERM:-dumb} == dumb ]]; then
        while :; do
            ask '请输入编号或按键，再按回车：'
            REPLY=${REPLY^^}
            for entry in "${rows[@]}"; do
                if [[ ${entry%% *} == "$REPLY" ]]; then return 0; fi
            done
            [[ -t 0 ]] || fail "无效选项。可选按键：$keys"
            say '请从当前菜单中选择。'
        done
    fi
    while :; do
        if [[ -n $typed && $typed != "${rows[cursor]%% *}" ]]; then
            printf '\r\033[K无效按键，按退格重选。' >&2
        else
            printf '\r\033[K↑↓ 选择，回车确认  › %s' "${rows[cursor]}" >&2
        fi
        IFS= read -rsn1 key || exit 0
        case $key in
          $'\e')
            typed=''
            if IFS= read -rsn2 -t .2 seq; then
                case $seq in
                  '[A'|'OA') cursor=$(( (cursor+count-1) % count ));;
                  '[B'|'OB') cursor=$(( (cursor+1) % count ));;
                esac
            elif [[ $keys == *' 0 '* ]]; then
                REPLY=0; printf '\n' >&2; return 0
            fi;;
          $'\b'|$'\x7f') typed='';;
          '') if [[ -n $typed && $typed != "${rows[cursor]%% *}" ]]; then
                  typed=''; printf '\a' >&2; continue
              fi
              REPLY=${rows[cursor]%% *}; printf '\n' >&2; return 0;;
          *) if ((${#typed} < 3)); then typed+=${key^^}; fi
             for ((i=0;i<count;i++)); do
                 if [[ ${rows[i]%% *} == "$typed" ]]; then cursor=$i; break; fi
             done;;
        esac
    done
}

has_installation() {
    local file
    if docker_record || desktop_record || systemd_record; then return 0; fi
    for file in "$installer_root"/{k3s,k3s-agent}/owner.json "$installer_root"/cluster-*/owner.json; do
        if [[ -f $file && ! -L $file ]]; then return 0; fi
    done
    return 1
}

host_summary() {
    local kvm='不可用' engine='未检测到' os machine processors check
    machine=$(uname -m)
    os=$(uname -s)
    if [[ -r /etc/os-release ]]; then
        os=$(sed -n 's/^PRETTY_NAME="\([^"]*\)".*/\1/p' /etc/os-release | head -n 1)
    fi
    processors=$(getconf _NPROCESSORS_ONLN 2>/dev/null || printf '?')
    if [[ -c /dev/kvm && -r /dev/kvm && -w /dev/kvm ]]; then kvm='可用'; fi
    if command -v docker >/dev/null; then
        engine='已安装，服务待检查'
        if [[ -S /var/run/docker.sock ]] && systemctl is-active --quiet docker.service 2>/dev/null &&
           check=$(unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH DOCKER_API_VERSION
            timeout 3 docker -H unix:///var/run/docker.sock info --format '{{json .Runtimes}}' 2>/dev/null); then
            engine='服务可用'
            [[ $check != *'"runsc":'* ]] || engine='已注册 gVisor'
        fi
    fi
    say "系统  ${os:-Linux} · $machine · $processors 个逻辑处理器"
    say "Docker  $engine    KVM  $kvm"
}

source_title() {
    if [[ -n $offline ]]; then printf '离线包 %s' "${offline##*/}"
    elif [[ -n $cached_release ]]; then printf '本地发行缓存'
    elif [[ -n $GOLDENHOOP_MIRRORS ]]; then printf '在线下载（含自定义镜像）'
    else printf '在线下载'; fi
}

# The archive's own checksum list is untrusted. Bind it to the exact entry
# point and the digests approved by the release pipeline. Each file is
# independently verified again by fetch_assets before it can be used.
verify_source() {
    local manifest=$1
    scratch_dir || return 1
    pins >"$scratch/source-pins" || return 1
    python3 -IB - "$manifest" "$scratch/source-pins" "$0" <<'GOLDENHOOP_SOURCE'
import hashlib
from pathlib import Path
import sys
import tarfile

archive, pins, entry = map(Path, sys.argv[1:])
expected = [line for line in pins.read_bytes().splitlines()
            if line and not line.split()[-1].startswith(b"goldenhoop-deps-") and not line.endswith(b".oci.tar")]
expected.append(hashlib.sha256(entry.read_bytes()).hexdigest().encode() + b"  goldenhoop-install.sh")
try:
    with tarfile.open(archive, "r|gz") as items:
        # The signed producer sorts entries by name. Only the small
        # distribution receipt may precede SHA256SUMS.
        for item in items:
            if not item.isfile() or item.size > 65536:
                break
            if item.name == "SHA256SUMS":
                if sorted(items.extractfile(item).read().splitlines()) == sorted(expected):
                    sys.exit(0)
                break
            if item.name != "GOLDENHOOP-DISTRIBUTION.json":
                break
except (OSError, EOFError, tarfile.TarError):
    pass
sys.exit("离线包无法读取，或清单与当前向导版本不匹配。请使用同一发布页的安装器和离线包。")
GOLDENHOOP_SOURCE
}

switch_source() {
    local path
    if [[ -n $offline ]]; then
        choose '当前使用离线包' '1 更换离线包' '2 切换到在线下载' '0 返回'
        case $REPLY in
            0) return 0;;
            2) if [[ $dependency_selection == custom ]]; then
                   say '使用自制依赖时，请重新启动向导切换在线下载。'; return 0
               fi
               offline=''
               cached_release=''
               dependency_cache=''
               dependency_selection=''
               return 0;;
        esac
    fi
    while :; do
        say "选择 goldenhoop-offline-linux-amd64-$version.tar.gz。系统依赖包请放在同一目录。"
        ask '发行包路径，输入 0 返回：'
        [[ $REPLY != 0 ]] || return 0
        if [[ -f $REPLY && -r $REPLY && ! -L $REPLY && $REPLY != *[[:cntrl:]]* ]] &&
           path=$(realpath -e -- "$REPLY") && (verify_source "$path"); then
            offline=$path
            say '版本和清单已匹配。向导将逐项校验所用文件的 SHA-256。'
            return 0
        fi
        say "请检查文件、读取权限和版本。下载页 https://github.com/mark0-cn/GoldenHoop/releases/tag/v$version"
        [[ -t 0 ]] || return 1
    done
}

download_menu() {
    local base next
    download_helper
    say '下载源'
    say '每个文件都会先核对本机缓存，再测试官方源和已配置的镜像。'
    if [[ -n $GOLDENHOOP_MIRRORS ]]; then
        while read -r base; do say "  $base"; done <<<"$GOLDENHOOP_MIRRORS"
    fi
    if [[ -n $offline || -n $cached_release ]]; then say '使用本地制品时，镜像设置仅在切换到在线模式后生效。'; fi
    choose '镜像设置（仅本次运行）' '1 添加 HTTPS 镜像' '2 测试下载速度' '3 仅使用官方源' '0 返回'
    case $REPLY in
        1) say "示例 https://mirror.example.org/goldenhoop，文件放在 v$version/ 下。"
           ask '镜像根地址，按回车返回：'
           [[ -n $REPLY ]] || return 0
           next="${GOLDENHOOP_MIRRORS:+$GOLDENHOOP_MIRRORS$'\n'}$REPLY"
           if GOLDENHOOP_MIRRORS="$next" python3 -IB "$scratch/installer_download.py" --check-mirrors; then
               GOLDENHOOP_MIRRORS=$next
               say '镜像源已添加。'
           fi;;
        2) if [[ -n $offline || -n $cached_release ]]; then
               say '本地模式下不发起网络请求。请按 S 切换到在线下载。'
           else
               python3 -IB "$scratch/installer_download.py" --probe \
                   "https://github.com/mark0-cn/GoldenHoop/releases/download/v$version/$kube" \
                   "$(pins | awk -v name="$kube" '$2 == name { print $1 }')" || say '请检查网络或按 S 选择离线包。'
           fi;;
        3) GOLDENHOOP_MIRRORS=''
           say '已恢复官方源。';;
    esac
}

new_installation() {
    local reason desktop_label='保存正在运行的程序，以后从原处继续'
    host_summary
    if ! reason=$(desktop_check 2>&1); then
        desktop_label="暂不可用  ${reason#GoldenHoop: }"
    fi
    choose '希望安装什么？    填表时输入 :back 可返回首页' \
        '1 单机沙箱      隔离执行命令、读写文件，使用 Docker 和 gVisor' \
        "2 可休眠桌面    $desktop_label" \
        '3 Kubernetes 集群    新建 K3s 或部署到已有集群' \
        '4 单机和集群同时安装    两套独立的服务、凭据和数据' \
        '5 自定义安装    选择组件、运行环境、存储或部署计划' \
        'S 切换在线或离线安装' 'N 下载源' 'L 语言 / Language' 'D 查看环境检查详情' "0 $back_label"
}

choose_cluster() {
    local mode=$1
    local -a items=('1 在这台服务器上安装 K3s 和 GoldenHoop'
        '2 用多台服务器新建 K3s，先设置控制节点'
        '3 部署到已有 Kubernetes 集群，选择节点和存储')
    if [[ $mode == none ]]; then
        items+=('4 将当前服务器加入已有的专用 K3s' '5 Kubernetes 统一调度沙箱和可休眠云电脑')
    fi
    choose '你有 Kubernetes 集群吗？' "${items[@]}" '0 返回'
    case $REPLY in
        1) cluster_online k3s "$mode";;
        5) [[ $mode == none ]] || fail '未知安装操作。'
           cluster_online k3s scheduled;;
        2) say '控制节点生成加入文件 → 工作节点加入 → 控制节点核验 → 验证调度'
           cluster_multinode "$mode";;
        3) say '准备好可信的 kubeconfig、运行 runsc-loopback 的本机节点和存储。'
           cluster_online existing "$mode";;
        4) choose '请先在控制节点生成加入文件，安全传送至当前服务器。' \
               '1 由向导准备依赖' '2 手动指定已准备的 K3s 文件' '0 返回'
           case $REPLY in 1) legacy_action 11;; 2) legacy_action 9;; 0) return 0;; esac;;
        0) return 0;;
    esac
}

choose_pair() {
    local mode
    say '将安装两套独立服务。确认时会显示各自的端口和存储。'
    choose '本机要运行什么？' '1 单机沙箱' '2 可休眠桌面' '3 双运行时' '4 Firecracker 命令模式' '0 返回'
    case $REPLY in 1) mode=docker;; 2) mode=desktop;; 3) mode=both;; 4) mode=commands;; 0) return 0;; esac
    choose_cluster "$mode"
}

custom_install() {
    choose '自定义安装' \
        '1 双运行时    一个本机实例同时支持 gVisor 和 Firecracker' \
        '2 Firecracker 命令模式    需要 KVM，关闭桌面功能' \
        '3 只安装指定的集群组件    gVisor、Kata 或 Firecracker 节点池' \
        '4 可信开发模式    仅运行自己信任的本机代码' \
        '5 导入或导出部署计划' '6 Agent 工具    MCP、模板和桌面联网' \
        '7 管理已有安装' '0 返回'
    case $REPLY in
        1) desktop_install yes;;
        2) desktop_install commands;;
        3) choose '选择安装范围' '1 只安装集群组件' '2 同时安装本机服务' '0 返回'
           case $REPLY in 1) cluster_install;; 2) combined cluster_install;; 0) return 0;; esac;;
        4) docker_install interactive trusted;;
        5) deployment_menu;;
        6) agent_tools;;
        7) management_action_menu;;
        0) return 0;;
    esac
}

wizard_action() {
    local action=$1
    case $action in
        1) docker_install;;
        2) desktop_install no;;
        3) choose_cluster none;;
        4) choose_pair;;
        5) custom_install;;
        D) environment;;
        *) fail '未知安装操作。';;
    esac
}

run_wizard_task() {
    local status
    while :; do
        # Do not put the action under "if" or "||": Bash would then ignore
        # failures inside functions, including failed identity/digest checks.
        set +e
        (
            set -e
            scratch=''
            "$@"
        )
        status=$?
        set -e
        if ((status == 0)); then return 0; fi
        [[ -t 0 ]] || exit "$status"
        say '该步骤未完成。请按上面的原因修复，再重新检查计划。'
        say '若已启动服务，请先在管理中心检查状态；组合安装可能已完成本机部分。'
        choose '接下来' '0 返回主菜单' '1 修复后重试' '2 查看检查详情'
        case $REPLY in
            0) return 0;;
            2) environment; return 0;;
        esac
    done
}

recovery_home() {
    local key mode ns old port detail i
    local -a choices=()
    if ((${#pending_rows[@]} > 1)); then
        for i in "${!pending_rows[@]}"; do
            read -r key mode ns old port detail <<<"${pending_rows[i]}"
            choices+=("$((i+1)) $ns  v$old  $mode  $detail")
        done
        choose '有多项安装未完成，请选择要处理的实例' "${choices[@]}" 'L 语言 / Language' '0 退出'
        if [[ $REPLY == L ]]; then language_menu; return; fi
        if [[ $REPLY == 0 ]]; then home=exit; return; fi
        i=$((REPLY-1))
    else i=0; fi
    read -r key mode ns old port detail <<<"${pending_rows[i]}"
    say "上次安装未完成    $ns  ·  $mode  ·  v$old"
    say "待核实的步骤  $detail"
    if [[ $old == 0.1.0-beta.4 && $mode == k3s ]]; then
        say '旧版集群程序需要 glibc 2.38。修复时会验证程序、备份记录并复用已登记的集群。'
    fi
    say '存储镜像来自同版发行包，向导会校验并导入缺少的镜像。'
    choices=('1 自动修复并继续安装' '2 查看详细诊断' '3 重新检查环境')
    if [[ $mode == k3s ]]; then choices+=('4 回滚未完成的本机程序部署（仅限创建存储前）'); fi
    choose '请选择操作' "${choices[@]}" 'S 切换在线或离线安装' 'N 下载源' 'L 语言 / Language' 'M 管理已有服务' '0 退出'
    case $REPLY in
        1) run_wizard_task cluster_online "$mode" none "$key" "$ns"
           offer_online=yes;;
        2) run_wizard_task diagnose_cluster "$key";;
        3) run_wizard_task environment;;
        4) say '将撤回未完成的本机程序部署，优先恢复更新前的安装记录。保留 K3s、命名空间、运行时和数据。'
           if confirm; then run_wizard_task withdraw_cluster "$key"; fi;;
        S) switch_source;;
        N) download_menu;;
        L) language_menu;;
        M) home=manage;;
        0) home=exit;;
    esac
}

diagnose_cluster() {
    cluster_bootstrap_helpers
    python3 -IB "$scratch/cluster_bootstrap.py" --diagnose "$1"
}

withdraw_cluster() {
    linux_host
    cluster_bootstrap_helpers
    python3 -IB "$scratch/cluster_bootstrap.py" --withdraw "$1"
}

wizard() {
    local back_label offer_online=no previous_ports=""
    # A failed HEAD to the GitHub home page says nothing about an asset,
    # another source or a verified cache hit. Probe actual files on demand.
    if [[ -t 0 && -z $cached_release && -z $offline && -n $dependency_cache ]]; then
        switch_source
    fi
    while :; do
        printf '\nGoldenHoop %s  ·  安装来源  %s\n' "$version" "$(source_title)"
        if [[ $home == auto && -f $installer_root/docker-runsc-pending.json &&
              ! -L $installer_root/docker-runsc-pending.json ]] && ! docker_record; then
            say '单机沙箱安装中断，等待 Docker 加载 gVisor 配置。'
            choose '核对配置与 Docker 进程后继续' '1 自动修复并继续安装' '2 查看详细诊断' \
                'S 切换在线或离线安装' 'N 下载源' 'L 语言 / Language' 'M 管理已有服务' '0 退出'
            case $REPLY in
                1) run_wizard_task docker_install; offer_online=yes;;
                2) run_wizard_task environment;;
                S) switch_source;;
                N) download_menu;;
                L) language_menu; return;;
                M) home=manage;;
                0) return 0;;
            esac
            continue
        fi
        if [[ $home == manage ]] || { [[ $home == auto ]] && has_installation; }; then
            refresh_instances
            if [[ $home == auto ]] && ((${#pending_rows[@]})); then
                recovery_home
                [[ $home != exit && $reload_ui == no ]] || return 0
                continue
            fi
            home=manage
            if [[ $offer_online == yes && -t 0 && -t 2 && ${#ready_ports[@]} -gt 0 &&
                  ${ready_ports[*]} != "$previous_ports" ]]; then
                run_wizard_task https_setup offer
            fi
            offer_online=no
            previous_ports="${ready_ports[*]}"
            management_home
            case $REPLY in
                0) return 0;;
                9) choose '添加或移除组件' '1 添加安装' '2 移除本机服务，保留数据' '0 返回'
                   case $REPLY in
                      1) home=add;;
                      2) run_wizard_task remove_local;;
                   esac;;
                S) switch_source;;
                N) download_menu;;
                L) language_menu; return;;
                R) home=auto;;
                D) run_wizard_task environment;;
                *) run_wizard_task management_action "$REPLY";;
            esac
        else
            back_label='退出'
            [[ $home != add ]] || back_label='返回管理中心'
            new_installation
            case $REPLY in
                0) if [[ $home == add ]]; then home=manage; else return 0; fi;;
                S) switch_source;;
                N) download_menu;;
                L) language_menu; return;;
                *) run_wizard_task wizard_action "$REPLY"; home=auto; offer_online=yes;;
            esac
        fi
    done
}
