# No bearer is passed in argv. Cluster probes verify the loopback listener's
# owner before authenticating. Only public status and token paths reach Bash.
cluster_rows=''
systemd_port=''
ready_ports=()
pending_rows=()
docker_ready=no
desktop_ready=no
update_ready=no

newer_installer() {
    python3 -IB - "$version" "$1" <<'GOLDENHOOP_VERSION_ORDER'
import re
import sys

def rank(v):
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-(alpha|beta|rc)\.(\d+))?", v)
    if not m:
        sys.exit(1)
    return (*map(int, m.groups()[:3]), ("alpha", "beta", "rc", None).index(m[4]), int(m[5] or 0))

sys.exit(0 if rank(sys.argv[1]) > rank(sys.argv[2]) else 1)
GOLDENHOOP_VERSION_ORDER
}

refresh_instances() {
    local path state key mode ns old port detail id profile
    ready_ports=()
    pending_rows=()
    cluster_rows=''
    docker_ready=no
    desktop_ready=no
    update_ready=no
    systemd_port=''
    if systemd_record && systemctl is-active --quiet goldenhoop-api.service 2>/dev/null &&
       systemctl is-active --quiet goldenhoop-worker.service 2>/dev/null; then
        # These Type=notify services report readiness. Read only the actual
        # loopback bind argument, including overrides from api.env.
        local pid
        if pid=$(systemctl show goldenhoop-api.service -p MainPID --value) && [[ $pid =~ ^[1-9][0-9]*$ ]]; then
            systemd_port=$(python3 -IB - "$pid" <<'GOLDENHOOP_SYSTEMD_PORT'
from pathlib import Path
import re
import sys
try:
    args = (Path("/proc") / sys.argv[1] / "cmdline").read_bytes().split(b"\0")
    bind = args[args.index(b"--bind") + 1]
    match = re.fullmatch(rb"127\.0\.0\.1:([1-9][0-9]{0,4})", bind)
    if match and int(match[1]) < 65536:
        print(int(match[1]))
except (OSError, ValueError, IndexError):
    pass
GOLDENHOOP_SYSTEMD_PORT
            )
            if [[ -n $systemd_port ]]; then ready_ports+=("$systemd_port"); fi
        fi
    fi
    if docker_record && command -v jq >/dev/null; then
        if old=$(jq -er '.version' "$docker_home/receipt" 2>/dev/null) && newer_installer "$old"; then update_ready=yes; fi
        if [[ -S /var/run/docker.sock ]] && command -v docker >/dev/null &&
           systemctl is-active --quiet docker.service 2>/dev/null &&
           profile=$(jq -er '.profile' "$docker_home/receipt" 2>/dev/null) &&
           id=$(unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH DOCKER_API_VERSION
             timeout 3 docker -H unix:///var/run/docker.sock ps --no-trunc -q \
               --filter label=com.docker.compose.project=goldenhoop-managed \
               --filter "label=com.docker.compose.project.working_dir=$docker_home" \
               --filter label=com.docker.compose.service=api 2>/dev/null) && [[ $id =~ ^[a-f0-9]{64}$ ]] &&
           (unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH DOCKER_API_VERSION
            timeout 5 docker -H unix:///var/run/docker.sock exec "$id" goldenhoop profiles 2>/dev/null) |
            jq -e --arg p "$profile" 'any(.[]; .id==$p and .availability=="available")' >/dev/null; then
            docker_ready=yes
            ready_ports+=(18080)
        fi
    fi
    if desktop_record; then
        if old=$(python3 -IB -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' \
                /etc/goldenhoop-desktop/install.json 2>/dev/null) && newer_installer "$old"; then update_ready=yes; fi
        if [[ -x /usr/local/bin/goldenhoop-desktop && ! -L /usr/local/bin/goldenhoop-desktop ]] &&
           timeout 10 /usr/local/bin/goldenhoop-desktop doctor >/dev/null 2>&1; then
            desktop_ready=yes
            ready_ports+=(17892)
        fi
    fi
    for path in "$installer_root"/cluster-*/owner.json; do
        [[ -f $path || -L $path ]] || continue
        cluster_bootstrap_helpers
        cluster_rows=$(python3 -IB "$scratch/cluster_bootstrap.py" --inventory)
        break
    done
    while read -r state key mode ns old port detail; do
        case $state in
            ready) ready_ports+=("$port");;
            pending) pending_rows+=("$key $mode $ns $old $port $detail");;
        esac
        if [[ $state == ready || $state == unhealthy ]] && newer_installer "$old"; then update_ready=yes; fi
    done <<<"$cluster_rows"
}

cluster_connections() {
    local state key mode ns old port detail
    while read -r state key mode ns old port detail; do
        if [[ $state == ready ]]; then printf '%s %s\n' "$port" "$installer_root/$key/api-token"; fi
    done <<<"$cluster_rows"
}

select_endpoint() {
    local port endpoint_default=''
    refresh_instances
    if ((${#ready_ports[@]} == 1)); then
        endpoint_default=http://127.0.0.1:${ready_ports[0]}
        ask "服务地址（回车使用 $endpoint_default）："
    elif ((${#ready_ports[@]} > 1)) && [[ $menu_version == 4 ]]; then
        local -a options=()
        for port in "${ready_ports[@]}"; do options+=("$((${#options[@]}+1)) http://127.0.0.1:$port"); done
        choose '选择要管理的服务' "${options[@]}" 'A 输入其他服务地址' '0 返回'
        case $REPLY in
            0) endpoint=''; return 0;;
            A) ask '请输入服务地址，按回车返回：';;
            *) endpoint=http://127.0.0.1:${ready_ports[REPLY-1]}; return 0;;
        esac
    elif [[ -n ${1:-} ]] && ! has_installation; then
        # A client configuration can be generated before a server exists.
        endpoint_default=$1
        ask "生成 MCP 配置的目标地址（回车使用桌面模板 $endpoint_default）："
    else
        ask '请输入要管理的服务地址，按回车返回：'
    fi
    endpoint=${REPLY:-$endpoint_default}
}

connection() {
    local port=$1 token=$2 kind=$3 url="http://127.0.0.1:$1"
    say "$kind  $url/console/"
    if [[ $kind == '可休眠桌面' ]]; then say "打开桌面  $url/desktop/"; fi
    say "令牌位置  $token（仅供获授权的管理员读取）"
    say '在 Windows PowerShell 中连接，替换登录名和服务器地址后保持窗口打开'
    say "  ssh -N -L 127.0.0.1:$port:127.0.0.1:$port -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 user@linux-host"
    say '在 Windows 浏览器打开上面的地址，在页面内输入令牌。'
}

docker_record() { [[ -f $docker_home/receipt && ! -L $docker_home/receipt ]]; }
systemd_record() {
    [[ -f /etc/goldenhoop/bootstrap-token && ! -L /etc/goldenhoop/bootstrap-token &&
       -f /var/lib/goldenhoop-api/control.db && ! -L /var/lib/goldenhoop-api/control.db ]]
}
# Uninstall preserves data and install.json. The launcher disappears only
# after retirement completes. Keep interrupted retirements manageable.
desktop_retired() {
    [[ -f /etc/goldenhoop-desktop/retiring && ! -L /etc/goldenhoop-desktop/retiring &&
       ! -e /usr/local/bin/goldenhoop-desktop && ! -L /usr/local/bin/goldenhoop-desktop ]]
}
desktop_record() {
    [[ -f /etc/goldenhoop-desktop/install.json && ! -L /etc/goldenhoop-desktop/install.json ]] &&
        ! grep -q '"control_installation"' /etc/goldenhoop-desktop/install.json && ! desktop_retired
}
desktop_name() {
    if grep -Eq '"commands_only"[[:space:]]*:[[:space:]]*true' /etc/goldenhoop-desktop/install.json 2>/dev/null; then
        say 'Firecracker 命令模式'
    else say '可休眠桌面'; fi
}

connections() {
    local port token
    if access_links; then say '以下为各实例本机地址和 SSH 备用方式。'; fi
    if [[ -n $systemd_port ]]; then connection "$systemd_port" /etc/goldenhoop/bootstrap-token systemd; fi
    if [[ $docker_ready == yes ]]; then connection 18080 "$docker_home/.env 中的 GOLDENHOOP_API_TOKEN" '单机沙箱'; fi
    if [[ $desktop_ready == yes ]]; then connection 17892 /etc/goldenhoop-desktop/token "$(desktop_name)"; fi
    while read -r port token; do
        connection "$port" "$token" Kubernetes
    done < <(cluster_connections)
    if [[ -f $installer_root/k3s-agent/owner.json ]]; then say '请在控制节点上查看集群的连接地址。'; fi
}

management_home() {
    local state key mode ns old port detail upgrade='7 升级版本'
    local -a actions=()
    say '管理中心     本机服务与集群'
    if [[ -f /opt/goldenhoop-access/owner.json ]]; then
        local existing
        if existing=$(access_status 2>/dev/null); then
            existing=$(head -1 <<<"$existing")
            say "局域网 HTTPS  $existing"
        else
            say '局域网入口已配置，当前未就绪。按 H 检查。'
        fi
    fi
    if [[ -n $systemd_port ]]; then say "  单机 systemd   http://127.0.0.1:$systemd_port  已就绪"
    elif systemd_record; then say '  单机 systemd 服务    请在服务状态中核对自定义配置'; fi
    if docker_record; then
        if [[ $docker_ready == yes ]]; then say '  单机 Docker   http://127.0.0.1:18080  已就绪'
        else say '  单机 Docker   服务未就绪，请检查状态或修复'; fi
    fi
    if desktop_record; then
        if [[ $desktop_ready == yes ]]; then say "  $(desktop_name)   http://127.0.0.1:17892  已就绪"
        else say "  $(desktop_name)   服务未就绪，请检查状态或修复"; fi
    fi
    if [[ -f $installer_root/k3s/owner.json ]]; then
        if systemctl is-active --quiet goldenhoop-k3s.service 2>/dev/null; then say '  K3s 控制节点    服务运行中'
        else say '  K3s 控制节点    服务异常，请检查日志'; fi
    fi
    if [[ -f $installer_root/k3s-agent/owner.json ]]; then say '  K3s 工作节点    已登记，需核实调度状态'; fi
    while read -r state key mode ns old port detail; do
        case $state in
            ready) say "  Kubernetes  $ns  v$old  http://127.0.0.1:$port  已就绪";;
            unhealthy|invalid) say "  Kubernetes  $ns  $detail";;
            pending) say "  Kubernetes  $ns  未完成，停在 $detail";;
        esac
    done <<<"$cluster_rows"
    if ((${#ready_ports[@]})); then actions+=('1 查看连接'); fi
    if ((${#ready_ports[@]})) || [[ -f /opt/goldenhoop-access/owner.json ]]; then
        actions+=('H 局域网 HTTPS 与统一登录')
    fi
    actions+=('2 服务状态与日志')
    if docker_record || desktop_record; then actions+=('3 启停与重启'); fi
    if ((${#ready_ports[@]})); then actions+=('4 资源配额'); fi
    if [[ -f $installer_root/k3s/owner.json || -f $installer_root/k3s-agent/owner.json ]]; then
        actions+=('5 集群节点管理')
    fi
    if [[ $update_ready == yes ]]; then upgrade="7 发现新版 v$version    查看升级和备份步骤"; fi
    if ((${#pending_rows[@]})); then actions+=('R 修复未完成的安装'); fi
    choose '要管理什么？' "${actions[@]}" \
        '6 备份与恢复' "$upgrade" '8 配置 Agent 工具' '9 添加或移除组件' \
        'S 切换在线或离线安装' 'N 下载源' 'L 语言 / Language' 'D 查看环境检查详情' '0 退出'
}

management_action_menu() {
    refresh_instances
    management_home
    case $REPLY in
        0) return 0;;
        9) choose '组件' '1 返回安装首页添加组件' '2 移除本机服务，保留数据' '0 返回'
           if [[ $REPLY == 2 ]]; then remove_local; fi;;
        D) environment;;
        R) return 0;;
        L) say '请在主菜单按 L 切换语言。';;
        N) download_menu;;
        S) say '请在安装首页按 S 切换来源。';;
        *) management_action "$REPLY";;
    esac
}

docker_action() {
    linux_host
    docker_record || fail '本机没有受管 Docker 安装记录。请使用创建该实例的同版向导。'
    fetch_assets "$launcher"
    bash "$scratch/$launcher" manage "$docker_home" "$version" "$1"
}

local_target() {
    local -a items=()
    if docker_record; then items+=('1 单机 Docker'); fi
    if desktop_record; then items+=("2 $(desktop_name)"); fi
    if ((${#items[@]} == 0)); then
        say '本机没有可管理的单机服务。集群请按相应节点和服务的维护流程操作。'
        REPLY=0; return 0
    fi
    choose "$1" "${items[@]}" '0 返回'
}

service_control() {
    local op
    local_target '选择要管理的本机服务'
    case $REPLY in
        1) choose '受管 Docker' '1 启动' '2 停止' '3 重启' '4 修复缺失的受管服务' '0 返回'
           case $REPLY in
               1) op=start;;
               2) op=stop;;
               3) op=restart;;
               4) op=repair;;
               0) return 0;;
           esac
           say '仅操作本机受管的 API 和 worker。停止或重启前请暂停提交并排空任务。'
           confirm || return 0
           docker_action "$op";;
        2) choose 'Firecracker' '1 启动或修复' '2 准备重启，排空并停止独立桌面服务' '0 返回'
           case $REPLY in
               1) confirm || return 0; /usr/local/bin/goldenhoop-desktop repair;;
               2) desktop_checkpoint prepare-restart;;
               0) return 0;;
           esac;;
        0) return 0;;
    esac
}

remove_local() {
    local_target '移除服务前请先排空任务并备份。数据和配置将保留。'
    case $REPLY in
        1) say '将移除本机受管 Docker 服务。'; confirm || return 0; docker_action uninstall;;
        2) say '将停止本机 Firecracker 服务并移除启动工具。'; confirm || return 0
           /usr/local/bin/goldenhoop-desktop uninstall;;
        0) return 0;;
    esac
}

management_action() {
    case $1 in
        1) connections;;
        H) https_setup manage;;
        2) discover_local
           if systemd_record; then say '单机服务日志  sudo journalctl -u goldenhoop-api -u goldenhoop-worker -n 80'; fi
           if docker_record; then say "Docker 日志  sudo docker compose -p goldenhoop-managed --project-directory $docker_home logs --tail 80"; fi
           if desktop_record; then say '桌面日志  sudo journalctl -u goldenhoop-desktop-api -u goldenhoop-desktop-worker -n 80'; fi
           if [[ -f $installer_root/k3s/owner.json ]]; then say 'K3s 日志  sudo journalctl -u goldenhoop-k3s -n 80'; fi
           local status key mode ns old port detail
           while read -r status key mode ns old port detail; do
               if [[ $status == ready || $status == unhealthy ]]; then
                   say "集群 $ns  $detail"
                   python3 -IB -c 'import json,re,sys; owner=json.load(open(sys.argv[1]))["owner"]; print("  sudo journalctl -u goldenhoop-"+owner+"-service -n 80") if re.fullmatch("[0-9a-f]{16}",owner) else None' "$installer_root/$key/owner.json"
               fi
           done <<<"$cluster_rows"
           local_target '进一步诊断本机服务'
           case $REPLY in 1) docker_action status;; 2) /usr/local/bin/goldenhoop-desktop doctor;; esac;;
        3) service_control;;
        4) quota_menu;;
        5) choose '集群节点管理' '1 在控制节点管理工作节点和加入文件' '2 从集群移除这台工作节点' '0 返回'
           case $REPLY in 1) manage_k3s;; 2) legacy_action 10;; esac;;
        6) choose '备份与恢复' '1 受管 Docker 数据卷、备份与回滚' '2 整体备份、恢复到新目录或隔离演练' \
                  '3 独立桌面的快照、归档与移交' '0 返回'
           case $REPLY in 1) managed_data;; 2) backup_menu;; 3) manage 2;; esac;;
        7) choose '升级前请先停写并备份。' '1 受管 Docker 备份与升级' '2 SQLite 离线迁移检查' '3 跨版本升级指南' '0 返回'
           case $REPLY in 1) managed_data;; 2) prepare_host_sqlite_upgrade;; 3) manage 3;; esac;;
        8) agent_tools;;
        *) fail '未知管理操作。';;
    esac
}
