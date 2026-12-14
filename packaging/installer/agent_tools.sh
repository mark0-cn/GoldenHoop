agent_tools() {
    local choice name archive digest image endpoint workspace proxy tls rule index
    local -a options=() names=(python nodejs rust browser office ai-coding data-analysis vscode)
    choose 'Agent 工具' '1 生成 MCP 客户端配置，凭据通过客户端环境变量提供' \
        '2 测试 MCP 工具与 API 连接' '3 为指定沙箱签发 24 小时读写和执行密钥' \
        '4 查看当前系统用户的本机 MCP 客户端' '5 在线构建官方环境模板' \
        '6 导入离线模板归档' '7 调整桌面联网授权，恢复后需要重新授权' '0 返回'
    choice=$REPLY
    case $choice in
      0) return;;
      1) select_endpoint http://127.0.0.1:17892
         [[ -n $endpoint ]] || return 0;;
      2|3) select_endpoint
         [[ -n $endpoint ]] || return 0;;
      4) ;;
      5|6)
         need docker '请在执行主机上准备 Docker。'
         say '1 Python  2 Node.js  3 Rust  4 Chromium + Playwright  5 办公工具'
         say '6 AI 编程  7 Jupyter 数据分析  8 VS Code  0 返回。可休眠桌面请从安装首页选择。'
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
