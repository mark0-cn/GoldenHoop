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
    local default_url=http://127.0.0.1:17892
    if docker_record; then default_url=http://127.0.0.1:18080; fi
    ask "要管理的服务地址（直接按回车使用 $default_url）："
    endpoint=${REPLY:-$default_url}
    IFS= read -rs -p '请输入令牌。修改配额需要安装时生成的管理员令牌：' GOLDENHOOP_API_TOKEN
    printf '\n' >&2
    export GOLDENHOOP_API_TOKEN
    state=$("$admin_cli" --endpoint "$endpoint" quota get)
    python3 -I -c '
import sys, json
status = json.load(sys.stdin)
print("服务 ID", status["installation_id"])
for name, key, limit, unit in (
        ("沙箱数", "sandboxes", "max_sandboxes", 1),
        ("CPU 核数", "cpu_millis", "cpu_cores", 1000),
        ("内存 GiB", "memory_bytes", "memory_gib", 2**30),
        ("进程数", "pids", "max_pids", 1)):
    used = status["used"][key] / unit
    free = status["available"][key] / unit
    print(name, "已用", f"{used:g}", "剩余", f"{free:g}", "上限", status["limits"][limit])
' <<<"$state"
    say '删除沙箱后，系统确认资源已释放，名额才会恢复。'
    choose '要修改上限吗？' '0 返回' '1 修改配额'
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
    choose '备份与恢复' '1 创建备份' '2 列出备份' '3 校验' '4 恢复到新目录' '5 隔离演练' '0 返回'
    case $REPLY in
        1) action=create;; 2) action=list;; 3) action=verify;; 4) action=restore;; 5) action=drill;; *) exit 0;;
    esac
    ask '请输入备份配置文件的完整路径：'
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
