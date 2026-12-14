#!/usr/bin/env bash
# Install the two trusted services from a tagged release into the current directory.
set -euo pipefail

die() {
  local reason=$1
  if [[ ${GOLDENHOOP_LANG:-en} == zh-CN && $# == 2 ]]; then reason=$2; fi
  printf '%s\n' "$reason" >&2
  exit 1
}
notice() {
  local format=$1
  if [[ ${GOLDENHOOP_LANG:-en} == zh-CN ]]; then format=$2; fi
  shift 2
  printf "$format" "$@"
}
sha_id() { [[ $1 =~ ^sha256:[0-9a-f]{64}$ ]]; }

# Older Docker engines address images by their config hash. The containerd
# store may address the same linux/amd64 image by a manifest digest instead.
# Verify the config bytes of that immutable local image before using its ID.
resolve_agent() (
  local ref=$1 expected=$2 id tmp member actual
  sha_id "$expected" || die "Invalid accepted agent config digest"
  id=$(docker image inspect --format '{{.Id}}' "$ref")
  sha_id "$id" || die "Invalid local image ID: $ref"
  [[ $(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$id") == linux/amd64 ]] ||
    die "Expected a linux/amd64 agent"
  if [[ $id != "$expected" ]]; then
    tmp=$(mktemp -d)
    trap 'rm -f -- "$tmp/image.tar"; rmdir -- "$tmp"' EXIT
    docker image save --platform linux/amd64 -o "$tmp/image.tar" "$id"
    member=$(tar -xOf "$tmp/image.tar" manifest.json |
      jq -er 'if length == 1 then .[0].Config else error("expected one platform image") end')
    [[ $member =~ ^(blobs/sha256/[0-9a-f]{64}|[0-9a-f]{64}\.json)$ ]] ||
      die "Invalid config member in Docker archive"
    actual=$(tar -xOf "$tmp/image.tar" "$member" | sha256sum)
    [[ ${actual%% *} == "${expected#sha256:}" ]] || die "Agent config differs from the release"
  fi
  printf '%s\n' "$id"
)

install_server() (
  local tag=$1 allow=0 repo=hlmark0/goldenhoop tmp server agent expected config_sum actual agent_id gid token
  [[ $tag =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]] ||
    die "Use the exact release tag, including v"
  case ${2:-} in --trusted-local) allow=1;; '') ;; *) die "Unknown option: $2";; esac
  local socket_info endpoint=${DOCKER_HOST:-}
  if [[ -n ${DOCKER_CONTEXT:-} || -z $endpoint ]]; then
    endpoint=$(docker context inspect --format '{{.Endpoints.docker.Host}}' "$(docker context show)")
  fi
  [[ $endpoint == unix:///var/run/docker.sock ||
     ( $endpoint == unix:///* && ${endpoint#unix://} -ef /var/run/docker.sock ) ]] ||
    die "Select the local Linux Docker Engine at /var/run/docker.sock"
  socket_info=$(LC_ALL=C stat -Lc '%F:%g' /var/run/docker.sock 2>/dev/null) ||
    die "A local Linux Docker Engine socket is required"
  [[ $socket_info =~ ^socket:([0-9]+)$ ]] || die "A local Linux Docker Engine socket is required"
  gid=${BASH_REMATCH[1]}
  [[ ! -e .env && ! -L .env && ! -e compose.yaml && ! -L compose.yaml ]] ||
    die "Use a new installation directory, or restart the existing one with docker compose up -d"
  local existing_containers existing_volumes
  existing_containers=$(docker ps -aq --filter label=com.docker.compose.project=goldenhoop)
  existing_volumes=$(docker volume ls -q --filter label=com.docker.compose.project=goldenhoop)
  [[ -z $existing_containers && -z $existing_volumes ]] ||
    die "A goldenhoop Compose project already exists. Use its original installation directory."
  docker compose version >/dev/null
  umask 077
  tmp=$(mktemp -d ./.goldenhoop-install.XXXXXXXX)
  trap 'rm -f -- "$tmp/compose.yaml" "$tmp/env"; rmdir -- "$tmp"' EXIT
  curl -fsSL --retry 3 --proto '=https' \
    "https://github.com/mark0-cn/GoldenHoop/releases/download/$tag/goldenhoop-compose.yaml" -o "$tmp/compose.yaml"
  server="$repo:server-$tag"
  agent="$repo:$tag"
  docker pull --platform linux/amd64 "$server"
  local server_id
  server_id=$(docker image inspect --format '{{.Id}}' "$server")
  sha_id "$server_id" || die "Invalid local server image ID"
  [[ $(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.version"}}' "$server_id") == "${tag#v}" ]] ||
    die "Server version differs from the selected release"
  config_sum=$(docker image inspect --format '{{index .Config.Labels "dev.goldenhoop.compose-sha256"}}' "$server_id")
  actual=$(sha256sum "$tmp/compose.yaml")
  [[ ${actual%% *} == "$config_sum" ]] || die "Compose file differs from the verified service image"
  expected=$(docker image inspect --format '{{index .Config.Labels "dev.goldenhoop.agent-config-id"}}' "$server_id")
  docker pull --platform linux/amd64 "$agent"
  agent_id=$(resolve_agent "$agent" "$expected")
  docker pull --platform linux/amd64 debian:bookworm-slim
  token=$(openssl rand -hex 32)
  printf '%s\n' "GOLDENHOOP_VERSION=$tag" "GOLDENHOOP_SERVER_IMAGE=$server_id" \
    "GOLDENHOOP_AGENT_LOCAL_ID=$agent_id" "GOLDENHOOP_DOCKER_GID=$gid" \
    "GOLDENHOOP_API_TOKEN=$token" "GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT=$allow" > "$tmp/env"
  ln "$tmp/compose.yaml" compose.yaml
  ln "$tmp/env" .env
  unset GOLDENHOOP_VERSION GOLDENHOOP_SERVER_IMAGE GOLDENHOOP_AGENT_LOCAL_ID GOLDENHOOP_DOCKER_GID \
    GOLDENHOOP_API_TOKEN GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT GOLDENHOOP_PORT COMPOSE_PROJECT_NAME COMPOSE_PROFILES
  docker compose --env-file .env -f compose.yaml up --pull never -d
  printf '%s\n' 'Check readiness: docker compose exec -T api goldenhoop profiles'
)

# Offline and online installs both consume these exact verified distribution
# archives. Never substitute a registry tag for a missing archive.
accepted_image() (
  local root=$1 version=$2 role=$3 data archive expected run attempt tag existing
  data="$root/GOLDENHOOP-DISTRIBUTION.json"
  jq -e --arg v "$version" '.version == $v and .cleanup == "complete"' "$data" >/dev/null
  run=$(jq -er '.run_id|tostring|select(test("^[1-9][0-9]*$"))' "$data")
  attempt=$(jq -er '.run_attempt|tostring|select(test("^[1-9][0-9]*$"))' "$data")
  archive="goldenhoop-$role-linux-amd64.tar.gz"
  local sum
  sum=$(jq -er --arg name "$archive" '.files[$name]|select(test("^[0-9a-f]{64}$"))' "$data")
  (cd "$root" && printf '%s  %s\n' "$sum" "$archive" | sha256sum --strict --status -c -) || die "Archive digest mismatch: $archive" "归档摘要不匹配：$archive"
  if [[ $role == agent ]]; then expected=$(jq -er '.image_id' "$data"); else expected=$(jq -er '.server.image_id' "$data"); fi
  sha_id "$expected" || die "Invalid verified image identity: $role" "无效的验收镜像身份：$role"
  tag="goldenhoop-host-install-$role:$run-$attempt"
  # A load can overwrite a tag. Reuse only an already matching immutable image.
  if docker image inspect "$tag" >/dev/null 2>&1; then
    resolve_agent "$tag" "$expected"; exit
  fi
  docker image load -i "$root/$archive" >&2
  resolve_agent "$tag" "$expected"
)
managed_env() {
  [[ $EUID == 0 && -S /var/run/docker.sock ]] || die 'Requires root and a local Docker Engine' '需要 root 和本机 Docker Engine'
  unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH DOCKER_API_VERSION COMPOSE_PROJECT_NAME COMPOSE_PROFILES \
    COMPOSE_FILE COMPOSE_ENV_FILES GOLDENHOOP_API_TOKEN GOLDENHOOP_PORT GOLDENHOOP_AGENT_LOCAL_ID \
    GOLDENHOOP_SERVER_IMAGE GOLDENHOOP_VERSION GOLDENHOOP_DOCKER_GID GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT
  export DOCKER_HOST=unix:///var/run/docker.sock
}
private_dir() {
  [[ -d $1 && ! -L $1 && $(stat -c '%u:%a' -- "$1") == 0:700 ]] || die "A root-private directory with mode 0700 is required: $1" "需要 root 独占的目录（0700）：$1"
}
compose_managed() {
  local -a options=(-p goldenhoop-managed --env-file .env -f compose.yaml)
  if [[ -e volumes.json || -L volumes.json ]]; then
    [[ -f volumes.json && ! -L volumes.json && $(stat -c %u:%a -- volumes.json) == 0:600 ]] ||
      die 'Invalid restored volume configuration permissions.' '恢复卷配置权限错误。'
    local hash
    hash=$(jq -er '.volumes_sha256 | select(test("^[0-9a-f]{64}$"))' receipt)
    printf '%s  volumes.json\n' "$hash" | sha256sum --strict --status -c - || die 'Restored volume configuration changed.' '恢复卷配置已变化。'
    options+=(-f volumes.json)
  elif jq -e 'has("volume_set")' receipt >/dev/null; then
    die 'Missing volume mapping for the active instance.' '缺少已切换实例的数据卷映射。'
  fi
  docker compose "${options[@]}" "$@"
}
managed_ready() {
  local rows='' i profile
  profile=$(jq -er '.profile | select(. == "local-gvisor" or . == "local-runc-dev")' receipt)
  for ((i=0;i<60;i++)); do
    if rows=$(compose_managed exec -T api goldenhoop profiles 2>/dev/null) &&
        jq -e --arg p "$profile" 'any(.[]; .id==$p and .availability=="available")' <<<"$rows" >/dev/null; then
      notice 'Ready: %s, API http://127.0.0.1:18080. Credentials are in %s/.env (root only).\n' '已就绪：%s，API http://127.0.0.1:18080。凭据保存在 %s/.env（仅 root 可读）。\n' "$profile" "$PWD"
      return 0
    fi
    sleep 2
  done
  jq -r --arg p "$profile" '.[]|select(.id==$p)|.reason' <<<"$rows" >&2 || :
  die "$profile is not ready. Run diagnostics in the installer. The original instance and persistent volumes were kept." "$profile 尚未就绪。请从向导选择诊断；原实例和持久卷已保留。"
}
verify_files() {
  private_dir "$PWD"
  local f
  for f in .env receipt compose.yaml; do
    [[ -f $f && ! -L $f && $(stat -c %u:%a -- "$f") == 0:600 ]] || die "Missing instance file or incorrect permissions: $f" "实例文件缺失或权限错误：$f"
  done
  jq -e --arg v "$1" '.version == $v and .kind=="goldenhoop-managed-docker"' receipt >/dev/null ||
    die 'Use the original installer for diagnostics. Before upgrading, stop services and back up the existing instance.' '不是同版向导实例：请用原版诊断。升级需先按主机升级合同停止服务并备份，不能覆盖旧实例。'
  local checksum
  checksum=$(jq -er '.compose_sha256|select(test("^[a-f0-9]{64}$"))' receipt)
  printf '%s  compose.yaml\n' "$checksum" | sha256sum --strict --status -c - || die 'The instance Compose configuration changed.' '实例的 Compose 配置已更改。'
}
managed_install() (
  set -euo pipefail
  umask 077
  local src=$1 version=$2 base=/var/lib/goldenhoop-installer tmp='' sid aid token compose_sha
  managed_env
  local profile=local-gvisor dev=0
  case ${3:-isolated} in
    isolated) docker info --format '{{json .Runtimes}}' | jq -e 'has("runsc")' >/dev/null || die 'Configure runsc in local Docker first' '请先在本机 Docker 配置 runsc';;
    trusted) profile=local-runc-dev; dev=1;;
    *) die 'Invalid runtime mode' '无效的运行时模式';;
  esac
  [[ -d $base ]] || mkdir -m 700 -- "$base"
  private_dir "$base"
  exec 9<"$base"; flock -n 9 || die 'Another installation or maintenance operation is running' '另一个安装或维护操作正在进行'
  if [[ -e $base/docker || -L $base/docker ]]; then
    private_dir "$base/docker"; cd "$base/docker"; verify_files "$version"
    [[ $(jq -r .profile receipt) == "$profile" ]] || die 'Existing instance has a different isolation mode. No changes applied.' '已安装实例的隔离模式不同；不会改写。'
    [[ $(jq -r .compose_sha256 receipt) == $(sha256sum "$src/goldenhoop-compose.yaml" | cut -d' ' -f1) ]] ||
        die 'Existing configuration differs from this verified release.' '已有配置与本版验收配置不同。'
  else
    local owners volumes
    owners=$(docker ps -aq --filter label=com.docker.compose.project=goldenhoop-managed)
    volumes=$(docker volume ls -q --filter label=com.docker.compose.project=goldenhoop-managed)
    [[ -z $owners && -z $volumes ]] || die 'A resource with that name exists without a matching receipt. Cannot take ownership.' '已有同名资源但没有安装收据；不会接管。'
    python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",18080)); s.close()' ||
      die '127.0.0.1:18080 is in use. Check the existing instance.' '127.0.0.1:18080 已被占用；请检查原实例。'
    tmp=$(mktemp -d "$base/.prepare.XXXXXXXX"); trap 'if [[ -n $tmp ]]; then rm -rf -- "$tmp"; fi' EXIT
    aid=$(accepted_image "$src" "$version" agent); sid=$(accepted_image "$src" "$version" server)
    compose_sha=$(sha256sum "$src/goldenhoop-compose.yaml" | cut -d' ' -f1)
    [[ $(docker image inspect --format '{{index .Config.Labels "dev.goldenhoop.compose-sha256"}}' "$sid") == "$compose_sha" ]] ||
      die 'The service image and Compose file do not match.' '服务镜像不匹配 Compose 文件。'
    install -m 600 "$src/goldenhoop-compose.yaml" "$tmp/compose.yaml"
    token=$(openssl rand -hex 32)
    printf '%s\n' "GOLDENHOOP_VERSION=v$version" "GOLDENHOOP_API_TOKEN=$token" "GOLDENHOOP_SERVER_IMAGE=$sid" \
      "GOLDENHOOP_AGENT_LOCAL_ID=$aid" "GOLDENHOOP_DOCKER_GID=$(stat -Lc %g /var/run/docker.sock)" \
      "GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT=$dev" 'GOLDENHOOP_PORT=18080' >"$tmp/.env"
    jq -n --arg v "$version" --arg c "$compose_sha" --arg image "$aid" --arg profile "$profile" \
      '{kind:"goldenhoop-managed-docker",version:$v,compose_sha256:$c,workload_image:$image,profile:$profile}' >"$tmp/receipt"
    mv -T -- "$tmp" "$base/docker"; tmp=''; cd "$base/docker"
  fi
  # This also resumes an interrupted compose up without rotating credentials.
  compose_managed up --pull never -d
  managed_ready
)
managed_smoke() (
  set -euo pipefail
  umask 077
  managed_env
  private_dir /var/lib/goldenhoop-installer
  exec 9</var/lib/goldenhoop-installer
  flock -n 9 || die 'Another installation or maintenance operation is running' '另一个安装或维护操作正在进行'
  cd /var/lib/goldenhoop-installer/docker
  verify_files "$2"
  local profile image tag result sandbox='' proof observed stopped
  profile=$(jq -er '.profile | select(.=="local-gvisor")' receipt)
  image=$(accepted_image "$1" "$2" agent)
  [[ $image == "$(jq -er .workload_image receipt)" ]] || die 'The verified agent differs from the running instance.' '验收 Agent 与运行实例不同。'
  tag=$(docker image inspect "$image" | jq -er '.[0].RepoTags | map(select(test("^goldenhoop-host-install-agent:[0-9]+-[0-9]+$"))) | select(length==1) | .[0]')
  cli() { compose_managed exec -T api goldenhoop "$@"; }
  trap 'if [[ -n $sandbox ]]; then cli delete "$sandbox" >/dev/null || notice "Check cleanup of test sandbox %s.\n" "请检查验收沙箱 %s 的回收状态。\n" "$sandbox" >&2; fi' EXIT
  result=$(cli create --profile "$profile" --image "$tag" --ttl 180 --cpu-millis 250 --memory-bytes 402653184 --pids 128)
  sandbox=$(jq -er '.sandbox.id | select(test("^[0-9a-f-]{36}$"))' <<<"$result")
  observed=$(docker ps -q --filter "label=dev.goldenhoop.sandbox=$sandbox" --filter label=dev.goldenhoop.role=sandbox)
  [[ $observed =~ ^[a-f0-9]{12,64}$ && $(docker inspect -f '{{.HostConfig.Runtime}}' "$observed") == runsc ]] ||
    die 'Did not observe runsc for this sandbox.' '未观察到本次沙箱使用 runsc。'
  proof=$(openssl rand -hex 16)
  printf '%s' "$proof" | cli file-put "$sandbox" /dev/stdin install-proof
  [[ $(cli exec "$sandbox" -- /bin/cat /workspace/install-proof) == "$proof" ]] || die 'The sandbox command did not read back the expected data.' '沙箱命令没有读回写入内容。'
  [[ $(compose_managed exec -T api sh -ec 'dir=$(mktemp -d); trap '\''rm -rf -- "$dir"'\'' EXIT
       goldenhoop file-get "$1" install-proof "$dir/proof"; cat "$dir/proof"' smoke "$sandbox") == "$proof" ]] ||
    die 'Downloaded data differs from the data written.' '从沙箱下载的内容与写入不同。'
  cli delete "$sandbox" >/dev/null
  stopped=$(cli get "$sandbox")
  jq -e --arg id "$sandbox" '.id==$id and .state=="terminated" and .cleanup=="complete"' <<<"$stopped" >/dev/null ||
    die 'Sandbox cleanup was not confirmed.' '未确认验收沙箱已回收。'
  [[ -z $(docker ps -aq --filter "label=dev.goldenhoop.sandbox=$sandbox") ]] || die 'Matching Docker containers remain.' '仍有对应 Docker 容器。'
  notice 'Verified file upload, execution, readback and cleanup in a real runsc sandbox. API http://127.0.0.1:18080. See GOLDENHOOP_API_TOKEN in %s/.env.\n' '已验证真实 runsc 沙箱：写入、执行、读回、回收均成功。API http://127.0.0.1:18080，令牌在 %s/.env 的 GOLDENHOOP_API_TOKEN。\n' "$PWD"
  sandbox=''
)
require_drained() {
  local api=$1 page cursor='' next
  local -a args=()
  while :; do
    page=$(docker exec "$api" goldenhoop list --limit 100 "${args[@]}") ||
      die 'Cannot verify sandbox state. Start or repair the service first.' '无法核实沙箱状态，请先启动或修复服务。'
    jq -e '(.items | type == "array") and all(.items[]; .cleanup == "complete")' <<<"$page" >/dev/null ||
      die 'Sandboxes still need cleanup. Pause submissions and drain tasks.' '还有沙箱待回收，请先暂停提交并排空任务。'
    next=$(jq -er '.next_cursor // ""' <<<"$page")
    [[ -n $next ]] || return 0
    [[ $next =~ ^[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}$ && $next > $cursor ]] ||
      die 'Cannot verify sandbox pagination. Operation cancelled.' '无法确认沙箱分页结果，已取消操作。'
    cursor=$next
    args=(--after "$cursor")
  done
}
managed_lifecycle() {
  local id labels service api='' worker='' ids
  ids=$(docker ps -aq --no-trunc --filter label=com.docker.compose.project=goldenhoop-managed)
  # A project name alone can collide with another checkout. Validate both
  # containers before touching either, then address only immutable IDs.
  while IFS= read -r id; do
    [[ -n $id ]] || break
    [[ $id =~ ^[a-f0-9]{64}$ ]] || die 'Missing managed containers. Check service status first.' '未找到本实例的完整容器，请先查看服务状态。'
    labels=$(docker inspect --type container --format '{{json .Config.Labels}}' "$id")
    service=$(jq -er --arg root "$PWD" '
      select(.["com.docker.compose.project"] == "goldenhoop-managed" and
             .["com.docker.compose.project.working_dir"] == $root and
             (.["com.docker.compose.project.config_files"] == ($root + "/compose.yaml") or
              .["com.docker.compose.project.config_files"] == ($root + "/compose.yaml," + $root + "/volumes.json"))) |
      .["com.docker.compose.service"]' <<<"$labels") || die 'Container ownership is unclear. Operation cancelled.' '检测到归属不明的容器，已取消操作。'
    case $service in
      api) [[ -z $api ]] || die 'Duplicate API container.' '发现重复 API 容器。'; api=$id;;
      worker) [[ -z $worker ]] || die 'Duplicate worker container.' '发现重复 worker 容器。'; worker=$id;;
      *) die 'The set of containers for this instance changed.' '本实例的容器集合发生变化。';;
    esac
  done <<<"$ids"
  if [[ $1 == repair ]]; then
    compose_managed up --pull never -d
    managed_ready
    return 0
  fi
  [[ -n $worker && -n $api ]] || die 'Managed service incomplete. Run diagnostics.' '受管服务不完整，请先诊断。'
  if [[ $1 != start ]]; then
    local api_running worker_running
    api_running=$(docker inspect --type container --format '{{.State.Running}}' "$api")
    worker_running=$(docker inspect --type container --format '{{.State.Running}}' "$worker")
    if [[ $api_running == true ]]; then
      require_drained "$api"
    elif [[ $api_running != false || $worker_running != false ]]; then
      die 'API unavailable. Cannot verify background tasks have drained. Repair the service first.' 'API 不可用，无法确认后台任务已排空。请先修复服务。'
    fi
    if [[ $1 == uninstall ]]; then
      compose_managed down
      notice 'Services removed. Volumes, credentials and installation records were kept.\n' '已卸载服务。数据卷、登录信息和安装记录已保留。\n'
      return 0
    fi
    docker stop "$worker" >/dev/null
    docker stop "$api" >/dev/null
  fi
  if [[ $1 != stop ]]; then
    docker start "$api" >/dev/null
    docker start "$worker" >/dev/null
    managed_ready
  else notice 'Managed Docker services stopped. Configuration and volumes were kept.\n' '已停止受管 Docker 服务，配置和数据卷已保留。\n'; fi
}
managed_action() (
  umask 077
  managed_env
  [[ $1 == /var/lib/goldenhoop-installer/docker ]] || die 'Unknown installation directory' '未知安装目录'
  private_dir /var/lib/goldenhoop-installer
  exec 9</var/lib/goldenhoop-installer; flock -n 9 || die 'Another operation is running' '另一个操作正在进行'
  private_dir "$1"; cd "$1"; verify_files "$2"
  case $3 in
    status) compose_managed ps && compose_managed exec -T api goldenhoop doctor --limit 1;;
    start|stop|restart|repair|uninstall) managed_lifecycle "$3";;
    export-plan|check-plan|reapply-plan)
      local path=${4:-} parent expected actual
      [[ $path == /* && $path != */ && $path != *$'\n'* ]] || die 'Specify an absolute plan path.' '需要计划文件的绝对路径。'
      parent=${path%/*}; [[ -n $parent ]] || parent=/
      private_dir "$parent"
      # Only a fixed allowlist of public configuration leaves the installation.
      expected=$(jq -ecS '
        select(.kind == "goldenhoop-managed-docker" and
          (.version | type == "string") and
          (.profile == "local-gvisor" or .profile == "local-runc-dev") and
          (.compose_sha256 | type == "string" and test("^[0-9a-f]{64}$")) and
          (.workload_image | type == "string" and test("^sha256:[0-9a-f]{64}$"))) |
        {format: 1, kind: "goldenhoop-docker-management-plan", version, profile, compose_sha256, workload_image}
      ' receipt) || die 'Installation receipt does not match the plan format.' '安装收据不符合计划格式。'
      if [[ $3 == export-plan ]]; then
        (set -C; printf '%s\n' "$expected" > "$path") || die 'Plan file already exists or cannot be created.' '计划文件已存在或无法创建。'
        notice 'Exported Docker plan without credentials.\n' '已导出无凭据的 Docker 配置计划。\n'
      else
        [[ -f $path && ! -L $path && $(stat -c %u:%a -- "$path") == 0:600 ]] || die 'Plan file must be a regular file owned by root with mode 0600.' '计划文件必须为 root 所有的普通文件（0600）。'
        [[ $(stat -c %s -- "$path") -le 16384 ]] || die 'Plan file is too large.' '计划文件过大。'
        actual=$(jq -ecS 'select(type == "object" and
          (keys == ["compose_sha256", "format", "kind", "profile", "version", "workload_image"]) and
          .format == 1 and .kind == "goldenhoop-docker-management-plan")' "$path") || die 'Invalid plan format.' '计划格式无效。'
        [[ $actual == "$expected" ]] || die 'Plan differs from the verified local configuration. No changes applied.' '计划与本机已验证配置不一致；未修改服务。'
        if [[ $3 == reapply-plan ]]; then
          compose_managed up --pull never -d && managed_ready
        else notice 'Plan matches the local configuration. No changes applied.\n' '计划与本机配置一致；未修改服务。\n'; fi
      fi;;
    *) die 'Unknown maintenance action.' '未知维护操作';;
  esac
)
case ${1:-} in
  load-accepted-server) [[ $# == 3 ]] || die 'expected directory and version'; managed_env; accepted_image "$2" "$3" server;;
  load-accepted-agent) [[ $# == 3 ]] || die 'expected directory and version'; managed_env; accepted_image "$2" "$3" agent;;
  install-accepted) [[ $# == 3 || $# == 4 ]] || die 'expected directory, version and optional mode'; managed_install "${@:2}";;
  smoke-accepted) [[ $# == 3 ]] || die 'expected directory and version'; managed_smoke "${@:2}";;
  manage) [[ $# == 4 || $# == 5 ]] || die 'expected directory, version, action and optional plan'; managed_action "$2" "$3" "$4" "${5:-}";;
  up) [[ $# == 2 || $# == 3 ]] || die "Usage: $0 up vX.Y.Z [--trusted-local]"
      install_server "${@:2}";;
  resolve-agent) [[ $# == 3 ]] || die "Usage: $0 resolve-agent IMAGE EXPECTED_CONFIG_ID"
                 resolve_agent "$2" "$3";;
  *) die "Usage: $0 up vX.Y.Z [--trusted-local]";;
esac
