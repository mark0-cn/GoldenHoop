# Administrative tools use the same checksum-pinned static CLI on every host.
operation_cli() {
    linux_host
    fetch_assets "$kube"
    local dir
    dir=$(mktemp -d "$scratch/admin.XXXXXXXX")
    tar --no-same-owner -xzf "$scratch/$kube" -C "$dir" ./bin/goldenhoop
    admin_cli=$dir/bin/goldenhoop
    [[ -x $admin_cli && ! -L $admin_cli ]] || fail '管理工具不可用。'
}

quota_menu() (
    operation_cli
    need python3 '读取实例信息需要 Python 3。'
    ask '实例 API 地址（本机桌面回车使用 http://127.0.0.1:17892）：'
    endpoint=${REPLY:-http://127.0.0.1:17892}
    IFS= read -rs -p '输入实例令牌，修改配额需要引导令牌：' GOLDENHOOP_API_TOKEN
    printf '\n' >&2
    export GOLDENHOOP_API_TOKEN
    state=$("$admin_cli" --endpoint "$endpoint" quota get)
    printf '%s\n' "$state"
    say 'limits 为总额，used 为已预留，available 为剩余。回收未确认的沙箱继续计入已预留。'
    ask '1 修改总配额，0 返回：'
    [[ $REPLY == 1 ]] || exit 0
    read -r installation revision < <(python3 -I -c 'import sys,json; d=json.load(sys.stdin); print(d["installation_id"],d["revision"])' <<<"$state")
    values=()
    for title in '沙箱数' 'CPU 核数' '内存 GiB' '进程数'; do
        ask "$title 上限（正整数）："
        [[ $REPLY =~ ^[1-9][0-9]{0,9}$ ]] || fail '配额应为正整数。'
        values+=("$REPLY")
    done
    say "将修改 $installation 的总配额。任何一项低于已预留量，整次更新都会被拒绝。"
    confirm || exit 0
    printf 'quota:\n  max_sandboxes: %s\n  cpu_cores: %s\n  memory_gib: %s\n  max_pids: %s\n' "${values[@]}" |
        "$admin_cli" --endpoint "$endpoint" quota set - --installation "$installation" --revision "$revision"
)

backup_menu() (
    say '备份受保护的配置、数据库、快照、卷和对象存储。创建前须停写并确认备份范围。'
    say '1 创建备份  2 列出备份  3 校验  4 恢复到新目录  5 隔离演练  0 返回'
    ask '请选择操作：'
    case $REPLY in
        1) action=create;; 2) action=list;; 3) action=verify;; 4) action=restore;; 5) action=drill;; *) exit 0;;
    esac
    ask '本机灾备配置文件绝对路径：'
    config=$REPLY
    [[ $config == /* && -f $config && ! -L $config ]] || fail '请指定可信的配置文件。'
    options=("$action" --config "$config")
    if [[ $action == create ]]; then
        say '请确认所有写入方已暂停，持久卷和节点磁盘已静止。'
        confirm || exit 0
        options+=(--quiesced)
    elif [[ $action != list ]]; then
        ask '要验证的备份 ID：'
        options+=("$REPLY")
        if [[ $action == restore ]]; then
            ask '新建恢复目录的绝对路径：'
            [[ $REPLY == /* && ! -e $REPLY && ! -L $REPLY ]] || fail '目标必须为新目录。'
            options+=(--destination "$REPLY")
        fi
    fi
    operation_cli
    "$admin_cli" backup "${options[@]}"
)
