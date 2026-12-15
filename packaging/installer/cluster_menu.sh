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
        fail '请使用验证证书且带有静态凭据的 kubeconfig。如需其他登录方式，请在自定义安装中选择“只安装指定的集群组件”。'
    config=$snapshot
}
cluster_online() {
    cluster_applied=no
    phase '检查集群、网络和系统依赖'
    local catalog_dir="" mode=$1 local_mode=$2 config='' context='' node runtime_class cri_socket ns storage_class spec plan
    local -a args=()
    linux_host; need python3 '集群向导需要 Python 3.10+。'
    if [[ $local_mode == docker || $local_mode == both ]]; then autoselect_offline_dependencies both
    else autoselect_offline_dependencies k3s; fi
    if [[ -z $offline ]]; then
        [[ -z $dependency_cache ]] || fail '请先切换到同版 GoldenHoop 离线发行包。'
        need curl '在线下载安装包需要 curl。'
    else
        [[ -n $dependency_cache ]] || fail '请准备同一版本的 K3s 离线系统依赖包。已有集群且依赖齐全时，也可以选择“只安装指定的集群组件”。'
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
    if [[ -n ${3:-} ]]; then
        ns=$4
        args+=(--resume "$3")
    else
        ask '专用工作负载命名空间（回车用 goldenhoop）：'; ns=${REPLY:-goldenhoop}
    fi
    if [[ -n ${3:-} && $3 =~ ^cluster-[0-9a-f]{20}$ ]] &&
       python3 -IB -c 'import json,sys; sys.exit(0 if json.load(open(sys.argv[1]))["identity"].get("shared_control") else 1)' "$installer_root/$3/owner.json"; then
        local_mode=scheduled
    fi
    case $local_mode in
      docker) docker_preview
              say "本机：Docker/gVisor，127.0.0.1:18080，保留 $docker_home 中的凭据与数据。";;
      desktop|commands) desktop_check; say "本机：原生 Firecracker $local_mode，127.0.0.1:17892，保留原实例数据。";;
      both) desktop_check; docker_preview
            say '本机：Docker/gVisor 与 Firecracker 共用 127.0.0.1:17892，独立于集群实例。';;
    esac
    if [[ $local_mode == scheduled ]]; then
        desktop_check
        args+=(--shared-control)
        say '沙箱与云电脑共用一个 API、一份 PostgreSQL 数据和一套配额。'
        say 'Kubernetes 将调度每个沙箱、云电脑启动和恢复。此服务器需要 KVM、systemd 254+ 和 cgroup v2。'
        choose '选择开发环境' '1 基础命令环境和云电脑' '2 同时加载受信任的开发环境归档' '0 返回'
        [[ $REPLY != 0 ]] || return 0
        if [[ $REPLY == 2 ]]; then
            ask '包含 environments.json 和 environments.tar 的本地目录：'
            catalog_dir=$REPLY
            [[ -n $catalog_dir && -f "$catalog_dir/environments.tar" ]] || fail '缺少开发环境镜像归档。'
            args+=(--environment-catalog "$catalog_dir/environments.json")
        fi
    fi
    plan="$(mktemp -d "$scratch/cluster-plan.XXXXXXXX")/plan.json"
    args+=(--namespace "$ns" --version "$version" --plan "$plan")
    [[ -z $dependency_cache ]] || args+=(--dependency-dir "$dependency_cache")
    phase '核对安装计划'
    python3 -IB "$scratch/cluster_bootstrap.py" "$mode" "${args[@]}"
    confirm || { docker_plan=''; return 0; }
    fetch_assets "$kube" "$receipt" "$agent"
    mkdir -p "$scratch/complete-kube"
    tar --no-same-owner -xzf "$scratch/$kube" -C "$scratch/complete-kube"
    phase '验证主机程序和镜像来源'
    python3 -IB "$scratch/cluster_bootstrap.py" --check-bundle "$scratch/complete-kube"
    if [[ -z $dependency_cache ]]; then
        local missing image
        missing=$(python3 -IB "$scratch/cluster_bootstrap.py" --missing-storage "$plan")
        while IFS= read -r image; do
            if [[ -n $image ]]; then fetch_assets "$image"; fi
        done <<<"$missing"
        if [[ $mode == k3s ]]; then
            python3 -IB "$scratch/cluster_bootstrap.py" --prepare-downloads "$scratch"
        fi
    fi
    case $local_mode in
      docker) docker_install approved;; desktop) desktop_install no approved;;
      both) docker_apply; desktop_install yes approved;; commands) desktop_install commands approved;;
    esac
    if [[ -n $catalog_dir ]]; then
        python3 -IB "$scratch/cluster_bootstrap.py" --stage-environments "$catalog_dir" "$scratch"
    fi
    if [[ $local_mode == scheduled ]]; then
        fetch_assets "$desktop"
        mkdir -p "$scratch/desktop"
        tar --no-same-owner -xzf "$scratch/$desktop" -C "$scratch/desktop"
    fi
    phase '部署集群服务并验证沙箱'
    python3 -IB "$scratch/cluster_bootstrap.py" "$mode" "${args[@]}" --apply --assets "$scratch" --bundle "$scratch/complete-kube"
    cluster_applied=yes
    if [[ $menu_version == 4 ]]; then
        phase '集群验证完成'
        local state api_port
        read -r state api_port < <(python3 -IB -c 'import json,sys; plan=json.load(open(sys.argv[1])); print(plan["state"], plan["ports"]["api"])' "$plan")
        connection "$api_port" "$state/api-token" Kubernetes
    fi
}
cluster_multinode() {
    local local_mode=${1:-none} join_node join_machine join_address
    say '先在这台服务器上安装 K3s 控制节点、GoldenHoop 和 gVisor。'
    say '其他服务器加入集群后，还需要配置运行环境并执行一次测试任务，才能确认它们可以运行沙箱。'
    say '这些服务器的私网网卡需要在同一个二层网络中（host-gw）。'
    cluster_online k3s "$local_mode"
    [[ ${cluster_applied:-no} == yes ]] || return 0
    ask '控制节点已安装。现在为一台工作节点生成加入文件吗？1 是  0 稍后：'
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
