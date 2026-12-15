access_status() {
    [[ -f /opt/goldenhoop-access/owner.json ]] || return 1
    access_helper
    python3 -IB "$scratch/https_access.py" status
}

access_links() {
    local report url certificate
    report=$(access_status) || return 1
    url=$(head -1 <<<"$report")
    say "浏览器直接访问  $url"
    if [[ -e /opt/goldenhoop-access/admin-token ]]; then
        say '统一管理员令牌仅保存在服务器上。登录一次可管理已登记的服务。'
        say '  sudo cat /opt/goldenhoop-access/admin-token'
    else
        say '登录时使用所选实例的 API 令牌。'
    fi
    if ! grep -q '^control ' <<<"$report"; then say '各实例的独立入口'; fi
    tail -n +3 <<<"$report" | grep -v '^admin ' || true
    certificate=$(awk '$1 == "SHA256" {print $2}' <<<"$report")
    say "公钥证书  /opt/goldenhoop-access/server.cer    SHA256  $certificate"
    say '首次访问自签名站点时，请通过受信任的方式复制公钥证书，核对 SHA256 后只在使用浏览器的账户中信任。'
    say '不要复制服务器私钥，不要跳过证书验证。'
}

prepare_console_environments() {
    local dir name
    docker_check
    fetch_assets "$kube"
    dir=$(mktemp -d "$scratch/environments.XXXXXXXX")
    tar --no-same-owner -xzf "$scratch/$kube" -C "$dir"
    for name in python nodejs rust browser office ai-coding data-analysis vscode; do
        if docker image inspect "goldenhoop-env/$name:1" >/dev/null 2>&1; then continue; fi
        say "正在准备开发环境  $name"
        if ! "$dir/bin/goldenhoop" catalog build "$name"; then
            say "开发环境 $name 未能构建。其余服务可继续安装，稍后可在管理中心重试。"
        fi
    done
}

https_setup() {
    local mode=${1:-manage} environments=no addr nic network client peer prefix port cert token file p
    local -a addresses=() items=() services=() files=() options=() tls=() token_args=()
    linux_host
    need python3 'HTTPS 入口需要 Python 3.10+。'
    access_helper
    local helper=$scratch/https_access.py
    if [[ $mode == manage && -f /opt/goldenhoop-access/owner.json ]]; then
        if access_links; then
            choose '管理局域网 HTTPS' '1 更新地址、证书或接入的实例' '2 关闭局域网入口，保留本机服务和配置' '0 返回'
            case $REPLY in
                0) return 0;;
                2) confirm || return 0
                   python3 -IB "$helper" disable
                   say '已关闭局域网访问。原有本机地址和 SSH 转发仍可使用。'
                   return 0;;
            esac
        else
            choose '已配置的局域网入口未运行' '1 启用已保存的配置' '2 重新配置' '0 返回'
            case $REPLY in
                0) return 0;;
                1) confirm || return 0; python3 -IB "$helper" enable; access_links; return 0;;
            esac
        fi
    else
        choose '如何打开控制台？' '1 局域网 HTTPS    推荐，直接用服务器 IP 访问' '2 仅本机访问    保留 SSH 转发' '0 返回'
        [[ $REPLY == 1 ]] || return 0
    fi
    need openssl '生成和核对证书需要 OpenSSL。'
    need systemctl 'HTTPS 入口需要 systemd 247 或更高版本。'
    need ip '查询服务器地址需要 iproute2。'
    refresh_instances
    if [[ $desktop_ready == yes ]]; then
        if [[ $(desktop_name) == 'Firecracker 命令模式' ]]; then services+=(sandbox:17892)
        else services+=(desktop:17892); fi
        files+=(/etc/goldenhoop-desktop/token)
    fi
    if [[ $docker_ready == yes ]]; then services+=(sandbox:18080); files+=("$docker_home/.env"); fi
    if [[ -n $systemd_port ]]; then services+=("sandbox:$systemd_port"); files+=(/etc/goldenhoop/bootstrap-token); fi
    while read -r p token; do
        [[ -n $p ]] || continue
        if [[ -f ${token%/*}/control.json ]]; then services+=("control:$p")
        else services+=("cluster:$p"); fi
        files+=("$token")
    done < <(cluster_connections)
    (("${#services[@]}" > 0)) || fail '没有已就绪的服务。请先在管理中心检查服务状态。'
    if ((${#services[@]} > 1)); then
        for p in "${!services[@]}"; do items+=("$((p+2)) ${services[p]}"); done
        if [[ " ${services[*]} " == *" control:"* ]]; then
            choose '选择要接入的服务' "${items[@]}" '0 返回'
        else
            choose '选择要接入的服务' '1 全部就绪服务，共用一个 HTTPS 入口' "${items[@]}" '0 返回'
        fi
        [[ $REPLY != 0 ]] || return 0
        if [[ $REPLY == 1 ]]; then
            say '统一管理员可以管理全部选中实例。原有令牌的权限保持不变。'
            choose '如何登录？' '1 生成统一管理员令牌，一次登录管理所有实例' '2 保留各自登录，使用每个实例自己的令牌' '0 返回'
            [[ $REPLY != 0 ]] || return 0
            if [[ $REPLY == 1 ]]; then
                token_args=(--tokens "${files[@]}")
                if [[ -f /opt/goldenhoop-access/admin-token ]]; then
                    choose '要沿用现有统一管理员令牌吗？沿用后该令牌也能管理本次新增的服务。' \
                        '1 沿用现有令牌并授权新增服务' '2 变更接入范围时生成新令牌' '0 返回'
                    [[ $REPLY != 0 ]] || return 0
                    if [[ $REPLY == 1 ]]; then token_args+=(--retain-admin); fi
                fi
            fi
        else
            services=("${services[REPLY-2]}")
        fi
    fi
    if [[ -z $offline && " ${services[*]} " == *" sandbox:18080 "* && $docker_ready == yes ]]; then
        choose '是否为本机 gVisor 准备开发环境？首次构建需要联网，可能需要下载数 GB。' \
            '1 准备八个开发环境，已有同名镜像会保留' '2 只使用已准备的镜像' '0 返回'
        [[ $REPLY != 0 ]] || return 0
        if [[ $REPLY == 1 ]]; then environments=yes; fi
    fi
    mapfile -t addresses < <(python3 -IB "$helper" addresses)
    ((${#addresses[@]})) || fail '没有可用的私有 IPv4 地址。可先使用 SSH 转发。'
    items=()
    for p in "${!addresses[@]}"; do items+=("$((p+1)) ${addresses[p]}"); done
    choose '选择浏览器要访问的服务器 IP。请使用连接局域网的网卡。' "${items[@]}" '0 返回'
    [[ $REPLY != 0 ]] || return 0
    read -r addr nic network <<<"${addresses[REPLY-1]}"
    port=$(python3 -IB "$helper" port --address "$addr")
    peer=$(python3 -IB "$helper" peer)
    if [[ -n $peer ]]; then options+=("1 只允许当前 SSH 客户端  $peer"); fi
    options+=("2 允许所选网卡的局域网  $network" '3 指定一个私有 IPv4 地址或网段' '0 返回')
    choose '允许哪些电脑连接？服务器自身也可访问。' "${options[@]}"
    case $REPLY in
       0) return 0;;
       1) client=$peer;;
       2) client=$network;;
       3) ask '允许的地址或网段（例如 192.168.1.20 或 192.168.1.0/24）：'; client=$REPLY;;
    esac
    options=()
    if [[ -f /opt/goldenhoop-access/owner.json ]]; then options+=('3 沿用原证书，IP 必须匹配'); fi
    options+=('1 生成此 IP 专用的自签名证书，有效期一年' '2 使用已有的 PEM 证书和私钥' '0 返回')
    choose '选择 HTTPS 证书' "${options[@]}"
    case $REPLY in
        0) return 0;;
        1) tls=(--cert new);;
        2) ask '含所选 IP 的 PEM 证书绝对路径：'; cert=$REPLY
           ask '仅 root 可读的无口令 PEM 私钥绝对路径：'; tls=(--cert "$cert" --key "$REPLY");;
        3) tls=(--cert keep);;
    esac
    prefix=https://$addr
    [[ $port == 443 ]] || prefix+=:$port
    say "入口  $prefix/    允许访问  $client"
    say "将接入  ${services[*]}。现有服务继续监听本机。HTTPS 入口将随服务器启动。"
    say '向导不会自动修改防火墙或客户端信任设置。'
    if [[ $environments == yes ]]; then
        say '将准备 Python、Node.js、Rust、浏览器、办公、AI 编程、数据分析和 VS Code 环境。'
    fi
    file=$kube
    [[ $desktop_ready != yes ]] || file=$desktop
    say "入口程序来自同版安装文件  $file"
    confirm || return 0
    fetch_assets "$file"
    if [[ $environments == yes ]]; then prepare_console_environments; fi
    python3 -IB "$helper" configure --address "$addr" --port "$port" --client "$client" \
        "${tls[@]}" --source "$scratch/$file" --services "${services[@]}" "${token_args[@]}"
    access_links
}
