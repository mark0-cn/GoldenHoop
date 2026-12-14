"""Offline maintenance for the launcher's dedicated Linux Docker volumes."""

import contextlib
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import uuid


ROOT = Path("/var/lib/goldenhoop-installer")
ACTIVE = ROOT / "docker"
BACKUPS = ROOT / "docker-backups"
STAGED = ROOT / "docker-candidates"
PROJECT = "goldenhoop-managed"
ROLES = ("state", "artifacts")
CONFIG = (".env", "receipt", "compose.yaml")
ENV = {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
       "DOCKER_HOST": "unix:///var/run/docker.sock"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def private(path, directory=True):
    info = path.lstat()
    require(path.resolve(strict=True) == path and info.st_uid == 0 and
            ((stat.S_ISDIR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o700) if directory else
             (stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and stat.S_IMODE(info.st_mode) == 0o600)),
            f"需要 root 独占的常规文件或目录 · {path.name}")


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as stream:
        while data := stream.read(1024 * 1024):
            value.update(data)
    return value.hexdigest()


def put(path, data):
    with path.open("xb") as out:
        out.write(data)
        out.flush()
        os.fsync(out.fileno())


def save(path, value):
    put(path, json.dumps(value, sort_keys=True).encode() + b"\n")


def docker(*args):
    # Credentials and database contents never enter a command line.
    process = subprocess.run(["docker", *args], env=ENV, stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=600)
    require(process.returncode == 0, f"Docker {args[0]} 操作失败，请检查本地服务和资源归属。")
    return process.stdout.decode().strip()


def version_order(value):
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-(alpha|beta|rc)\.([1-9]\d*))?", value)
    require(m, "版本格式无效。")
    return (*(int(k) for k in m.groups()[:3]), ("alpha", "beta", "rc", None).index(m[4]), int(m[5] or 0))


def config(folder):
    private(folder)
    for name in CONFIG:
        private(folder / name, False)
    receipt = json.loads((folder / "receipt").read_bytes())
    require(receipt["kind"] == "goldenhoop-managed-docker" and
            receipt["profile"] in ("local-gvisor", "local-runc-dev") and
            receipt["compose_sha256"] == digest(folder / "compose.yaml"), "实例收据与部署文件不一致。")
    version_order(receipt["version"])
    lines = (folder / ".env").read_text("ascii").splitlines()
    env = dict(row.split("=", 1) for row in lines)
    require(len(lines) == len(env) and set(env) == {
        "GOLDENHOOP_VERSION", "GOLDENHOOP_SERVER_IMAGE", "GOLDENHOOP_AGENT_LOCAL_ID", "GOLDENHOOP_API_TOKEN",
        "GOLDENHOOP_DOCKER_GID", "GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT", "GOLDENHOOP_PORT"} and
        env["GOLDENHOOP_VERSION"] == "v" + receipt["version"] and
        env["GOLDENHOOP_AGENT_LOCAL_ID"] == receipt["workload_image"] and
        env["GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT"] == str(int(receipt["profile"] == "local-runc-dev")) and
        env["GOLDENHOOP_PORT"] == "18080" and env["GOLDENHOOP_DOCKER_GID"].isdigit() and
        re.fullmatch("[0-9a-f]{64}", env["GOLDENHOOP_API_TOKEN"]) and
        all(re.fullmatch("sha256:[a-f0-9]{64}", env[name]) for name in
            ("GOLDENHOOP_SERVER_IMAGE", "GOLDENHOOP_AGENT_LOCAL_ID")), "实例配置与收据不匹配。")
    require(("volume_set" in receipt) == os.path.lexists(folder / "volumes.json"),
            "发现未登记的卷映射，或已登记的映射缺失。")
    if "volume_set" in receipt:
        require(re.fullmatch("[a-f0-9]{32}", receipt["volume_set"]), "数据卷编号无效。")
        private(folder / "volumes.json", False)
        require(json.loads((folder / "volumes.json").read_bytes()) == overrides(receipt["volume_set"]) and
                digest(folder / "volumes.json") == receipt["volumes_sha256"], "卷映射不一致。")
    return receipt, env


def volume_name(role, group):
    return f"{PROJECT}_{role}" + ("_" + group if group else "")


def overrides(group):
    return {"volumes": {role: {"external": True, "name": volume_name(role, group)} for role in ROLES}}


def volume(role, group):
    name = volume_name(role, group)
    row, = json.loads(docker("volume", "inspect", name))
    labels = row["Labels"]
    require(row["Name"] == name and row["Driver"] == "local" and row["Scope"] == "local" and not row["Options"]
            and labels.get("com.docker.compose.project") == PROJECT and
            labels.get("com.docker.compose.volume") == role and
            (not group or labels.get("dev.goldenhoop.backup") == group), "只支持本实例独占的本地命名卷。")
    path = Path(row["Mountpoint"])
    require(path.is_absolute() and path.resolve(strict=True) == path and path.is_dir()
            and path.name == "_data" and path.parent.name == name, "Docker 卷路径无法核实。")
    require(not docker("ps", "-aq", "--filter", "volume=" + name), "数据卷仍被容器挂载。请先停写并移除服务容器。")
    return path


def inventory(root):
    result = {}
    device = root.stat().st_dev
    for folder, dirs, files in os.walk(root, followlinks=False, onerror=raise_error):
        for name in [*dirs, *files]:
            path = Path(folder) / name
            info = path.lstat()
            require(info.st_dev == device and not path.is_mount() and
                    (stat.S_ISDIR(info.st_mode) or (stat.S_ISREG(info.st_mode) and info.st_nlink == 1)),
                    "卷中含链接、嵌套挂载或特殊文件。")
            item = [stat.S_IMODE(info.st_mode), info.st_uid, info.st_gid]
            if stat.S_ISREG(info.st_mode):
                item.append(digest(path))
            result[path.relative_to(root).as_posix()] = item
    return result


def raise_error(error):
    raise error


def copy_tree(source, destination):
    expected = inventory(source)
    require(not any(destination.iterdir()), "恢复目标必须为空。")
    for relative, entry in sorted(expected.items()):
        src, dst = source / relative, destination / relative
        mode, uid, gid = entry[:3]
        require(mode <= 0o777, "卷文件含特殊权限位。")
        if len(entry) == 3:
            dst.mkdir(mode=0o700)
        else:
            with src.open("rb") as old, dst.open("xb") as new:
                shutil.copyfileobj(old, new, 1024 * 1024)
                new.flush()
                os.fsync(new.fileno())
        os.chown(dst, uid, gid)
        dst.chmod(mode)
    info = source.stat()
    os.chown(destination, info.st_uid, info.st_gid)
    destination.chmod(stat.S_IMODE(info.st_mode))
    require(expected == inventory(source) == inventory(destination), "复制期间数据发生变化或校验失败。")
    return expected


def database(directory):
    db = directory / "control.db"
    require(db.is_file() and not db.is_symlink() and db.stat().st_nlink == 1, "未找到受管 SQLite 数据库。")
    require(not any(os.path.lexists(str(db) + s) for s in ("-wal", "-shm", "-journal")),
            "SQLite 仍有待恢复的日志，请用原版本正常关闭服务。")
    with contextlib.closing(sqlite3.connect(db.as_uri() + "?immutable=1&mode=ro", uri=True)) as conn:
        require(conn.execute("pragma integrity_check").fetchall() == [("ok",)], "SQLite 完整性检查失败。")
        meta = dict(conn.execute("SELECT key,value FROM meta WHERE key IN ('installation_id','schema_version')"))
        ident = uuid.UUID(meta["installation_id"])
        require(ident.int != 0, "无效的安装身份。")
        for table, clause in (
            ("sandboxes", "cleanup <> 'complete' OR handle IS NOT NULL"),
            ("operations", "state NOT IN ('succeeded','failed','cancelled')"),
            ("executions", "state IN ('pending','running','unknown')"),
            ("sandbox_pools", "retired_at IS NULL"),
            ("managed_volume_attachments", "closed=0"),
            ("artifacts", "NOT ((state='available' AND desired='available') OR "
                          "(state IN ('deleted','failed') AND cleanup='complete'))"),
        ):
            require(not conn.execute(f"SELECT 1 FROM {table} WHERE {clause} LIMIT 1").fetchone(),
                    f"仍有未排空资源 · {table}")
    return {"installation": str(ident), "schema": int(meta["schema_version"]), "database_sha256": digest(db)}


def stop_drained(receipt):
    # Validate the actual Compose scope before bringing it down. A failed
    # preflight or an active workload must not interrupt a running service.
    compose = ["compose", "-p", PROJECT, "--project-directory", str(ACTIVE),
               "--env-file", str(ACTIVE / ".env"), "-f", str(ACTIVE / "compose.yaml")]
    if receipt.get("volume_set"):
        compose.extend(("-f", str(ACTIVE / "volumes.json")))
    containers = docker("ps", "-aq", "--no-trunc", "--filter", "label=com.docker.compose.project=" + PROJECT)
    if not containers:
        return
    ids = containers.splitlines()
    require(len(ids) <= 2 and all(re.fullmatch("[0-9a-f]{64}", x) for x in ids), "受管项目存在未知容器。")
    for row in json.loads(docker("inspect", *ids)):
        labels = row["Config"]["Labels"]
        require(labels["com.docker.compose.project.working_dir"] == str(ACTIVE)
                and labels["com.docker.compose.service"] in ("api", "worker"), "拒绝停止其他安装的容器。")
    if docker(*compose, "ps", "--status", "running", "-q"):
        cursor = None
        while True:
            args = ["--after", cursor] if cursor else []
            page = json.loads(docker(*compose, "exec", "-T", "api", "goldenhoop", "list", "--limit", "100", *args))
            require(all(item["cleanup"] == "complete" for item in page["items"]), "请先排空运行中的沙箱。")
            next_id = page.get("next_cursor")
            if not next_id:
                break
            require(not cursor or next_id > cursor, "分页游标无效。")
            cursor = str(uuid.UUID(next_id))
    docker(*compose, "down")


def archive():
    receipt, _ = config(ACTIVE)
    group = receipt.get("volume_set")
    sources = {r: volume(r, group) for r in ROLES}
    lock_path = sources["state"] / "control.worker.lock"
    require(lock_path.is_file() and not lock_path.is_symlink() and lock_path.stat().st_nlink == 1,
            "缺少原 worker 锁。")
    with lock_path.open("r+b") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        original = database(sources["state"])
        identifier = uuid.uuid4().hex
        with tempfile.TemporaryDirectory(dir=BACKUPS) as temp:
            stage = Path(temp)
            instance = stage / "instance"
            instance.mkdir()
            for name in CONFIG + (("volumes.json",) if group else ()):
                put(instance / name, (ACTIVE / name).read_bytes())
            for role, source in sources.items():
                target = stage / role
                target.mkdir()
                copy_tree(source, target)
                require(volume(role, group) == source, "备份期间挂载点发生变化。")
            require(database(stage / "state") == original == database(sources["state"]), "备份数据库不匹配。")
            for role, source in sources.items():
                require(inventory(source) == inventory(stage / role), "备份期间原卷发生变化。")
            manifest = {"format": 1, **original, "version":receipt["version"], "files":inventory(stage)}
            save(stage / "manifest.json", manifest)
            stage.rename(BACKUPS / identifier)
    print(f"备份编号 {identifier}，安装 ID {original['installation']}。请保护目录内的凭据。")
    return identifier


def verify(identifier):
    require(re.fullmatch("[0-9a-f]{32}", identifier), "备份编号无效。")
    folder = BACKUPS / identifier
    private(folder)
    private(folder / "manifest.json", False)
    manifest = json.loads((folder / "manifest.json").read_bytes())
    files = inventory(folder)
    files.pop("manifest.json")
    require(manifest["format"] == 1 and files == manifest["files"], "备份清单与本地文件不一致。")
    receipt, env = config(folder / "instance")
    observed = database(folder / "state")
    require(receipt["version"] == manifest["version"] and all(manifest[k] == v for k,v in observed.items()),
            "数据库或配置与备份身份不匹配。")
    return folder, manifest, receipt, env


def stage_restore(identifier, assets, version):
    folder, manifest, previous, env = verify(identifier)
    current, active_env = config(ACTIVE)
    require(previous["profile"] == current["profile"] and version_order(version) >= version_order(previous["version"]),
            "不能更换隔离模式或将备份交给更早的程序。")
    old_state = volume("state", current.get("volume_set"))
    volume("artifacts", current.get("volume_set"))
    before = database(old_state)
    require(before["installation"] == manifest["installation"], "备份归属另一安装。")
    env["GOLDENHOOP_API_TOKEN"] = active_env["GOLDENHOOP_API_TOKEN"]
    group = uuid.uuid4().hex
    stage = STAGED / group
    stage.mkdir()
    save(stage / "intent.json", {"original":before, "backup":identifier, "group":group,
                                  "current_config":inventory(ACTIVE),
                                  "current_artifacts":inventory(volume("artifacts",current.get("volume_set")))})
    try:
        prepare_volumes(group, folder, assets, version, manifest, previous, env)
    except Exception:
        # Preserve the small intent if an external mount prevents verified cleanup.
        discard(group)
        raise
    print(f"新卷和迁移副本已验证。候选编号 {group}。原实例仍处于停写状态。")
    return group


def discard(group):
    require(re.fullmatch("[0-9a-f]{32}", group), "候选编号无效。")
    stage = STAGED / group
    private(stage)
    private(stage / "intent.json", False)
    receipt, _ = config(ACTIVE)
    intent = json.loads((stage / "intent.json").read_bytes())
    require(receipt.get("volume_set") != group and intent["group"] == group
            and intent["current_config"] == inventory(ACTIVE), "已切换或配置变化，禁止清理。")
    if (stage / "instance" / "receipt").exists():
        require(json.loads((stage / "instance" / "receipt").read_bytes()).get("volume_set") == group,
                "此目录已保留原实例，禁止清理。")
    for role in ROLES:
        name = volume_name(role, group)
        if docker("volume","ls","-q","--filter",f"name=^{name}$") == name:
            volume(role, group)
            docker("volume","rm",name)
    shutil.rmtree(stage)


def prepare_volumes(group, folder, assets, version, manifest, previous, env):
    stage = STAGED / group
    for role in ROLES:
        name = volume_name(role, group)
        require(not docker("volume", "ls", "-q", "--filter", f"name=^{name}$"), "目标卷已存在。")
        docker("volume","create","--driver","local","--label",f"com.docker.compose.project={PROJECT}",
               "--label",f"com.docker.compose.volume={role}","--label","dev.goldenhoop.task=restore",
               "--label",f"dev.goldenhoop.backup={group}",name)
        copy_tree(folder / role, volume(role, group))
    state = volume("state", group)
    require(database(state) == {k:manifest[k] for k in ("installation","schema","database_sha256")},
            "恢复的数据与原始备份不匹配。")
    require(all((state / name).stat().st_uid == 65532 for name in ("control.db","control.worker.lock")),
            "恢复卷的数据库所有者与受管服务账户不符。")
    for path in (state, state / "control.db", state / "control.worker.lock"):
        path.chmod(0o700 if path == state else 0o600)
    staged = stage / "instance"
    staged.mkdir()
    compose = assets / "goldenhoop-compose.yaml"
    launcher = assets / "goldenhoop-docker.sh"
    def load(role):
        value = subprocess.check_output(["bash",launcher, "load-accepted-" + role, assets, version],
                                        env={**ENV, "GOLDENHOOP_LANG": os.environ.get("GOLDENHOOP_LANG", "zh-CN")},
                                        timeout=700).decode().strip()
        require(re.fullmatch("sha256:[0-9a-f]{64}",value), "无效的候选镜像。")
        return value
    server, agent = load("server"), load("agent")
    compose_sha = digest(compose)
    labels = json.loads(docker("image","inspect","--format","{{json .Config.Labels}}",server))
    require(labels["dev.goldenhoop.compose-sha256"] == compose_sha, "候选 Compose 与镜像不匹配。")
    env.update(GOLDENHOOP_VERSION="v"+version, GOLDENHOOP_SERVER_IMAGE=server,
               GOLDENHOOP_AGENT_LOCAL_ID=agent, GOLDENHOOP_DOCKER_GID=str(Path("/var/run/docker.sock").stat().st_gid))
    put(staged/".env", "".join(f"{k}={v}\n" for k,v in env.items()).encode())
    put(staged/"compose.yaml",compose.read_bytes())
    save(staged/"volumes.json",overrides(group))
    save(staged/"receipt", dict(kind=previous["kind"],profile=previous["profile"],version=version,
         workload_image=agent,compose_sha256=compose_sha,volume_set=group,volumes_sha256=digest(staged/"volumes.json")))
    config(staged)
    # Run the shipped offline migrator against the new state volume only.
    docker("run","--rm","--network","none","--read-only","--cap-drop","ALL",
           "--security-opt","no-new-privileges","--label","dev.goldenhoop.task=offline-migration",
           "--label",f"dev.goldenhoop.backup={group}","--mount",
           f"type=volume,src={volume_name('state',group)},dst=/var/lib/goldenhoop",
           server,"--database","/var/lib/goldenhoop/control.db","prepare-sqlite-upgrade",
           "--installation",manifest["installation"],"--from-schema",str(manifest["schema"]),
           "--output","/var/lib/goldenhoop/migration")
    migration = state / "migration"
    proof = json.loads((migration / "upgrade.json").read_bytes())
    require(proof["installation"] == manifest["installation"] and proof["prepared_by_version"] == version
            and proof["source_sha256"] == proof["backup_sha256"] == manifest["database_sha256"]
            and proof["migrated_sha256"] == digest(migration / "migrated.sqlite3"), "迁移证明与备份不匹配。")
    (migration / "migrated.sqlite3").replace(state / "control.db")
    require(database(state)["installation"] == manifest["installation"], "候选数据库身份发生变化。")
    put(stage / "upgrade.json", (migration / "upgrade.json").read_bytes())
    (migration / "upgrade.json").unlink()
    (migration / "backup.sqlite3").unlink()
    migration.rmdir()
    docker("compose","-p",PROJECT,"--env-file",str(staged/".env"),"-f",str(staged/"compose.yaml"),
           "-f",str(staged/"volumes.json"),"config","--quiet")
    # Keep the original volumes until the operator has accepted the new installation.
    save(stage / "prepared.json", {"files": inventory(staged), "state":inventory(state),
                                    "artifacts":inventory(volume("artifacts",group))})


def activate(group, version, *, rollback=False):
    require(re.fullmatch("[0-9a-f]{32}", group), "候选编号无效。")
    stage = STAGED / group
    private(stage)
    for name in ("intent.json", "prepared.json"):
        private(stage / name, False)
    intent = json.loads((stage / "intent.json").read_bytes())
    proof = json.loads((stage / "prepared.json").read_bytes())
    retained = stage / "instance"
    original, candidate = (retained, ACTIVE) if rollback else (ACTIVE, retained)
    current, _ = config(original)
    new, _ = config(candidate)
    require(intent["group"] == group == new.get("volume_set") and new["version"] == version
            and current.get("volume_set") != group and inventory(original) == intent["current_config"]
            and proof["files"] == inventory(candidate), "候选已切换或实例记录不匹配。")
    for role in ROLES:
        require(inventory(volume(role,group)) == proof[role], "候选卷已变化。")
        volume(role,current.get("volume_set"))
    require(database(volume("state",current.get("volume_set"))) == intent["original"], "准备后原实例产生新写入。")
    require(inventory(volume("artifacts",current.get("volume_set"))) == intent["current_artifacts"],
            "准备后原实例制品发生变化。")
    # Atomic directory exchange prevents a torn .env / receipt / compose update.
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.renameat2(-100, os.fsencode(ACTIVE), -100, os.fsencode(retained), 2):
        raise OSError(ctypes.get_errno(), "无法原子切换实例目录")
    for directory in (ROOT,stage):
        fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    if rollback:
        print(f"已回滚至 {current['version']}，请用原版向导启动服务。候选 {group} 仍处于停写状态。")
    else:
        print(f"已切换至 {version}。原配置在 {retained}，原卷保留。")


def main(action, identifier, assets, version):
    os.umask(0o077)
    require(os.geteuid() == 0 and Path("/var/run/docker.sock").is_socket(), "需要受管的本机 Docker。")
    private(ROOT)
    with contextlib.ExitStack() as resources:
        lock = os.open(ROOT, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        resources.callback(os.close, lock)
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        for directory in (BACKUPS, STAGED):
            directory.mkdir(exist_ok=True)
            private(directory)
        if action == "verify":
            verify(identifier)
            print("备份与清单、数据库及实例配置一致。")
        elif action in ("backup","restore","upgrade"):
            current, _ = config(ACTIVE)
            if action == "restore":
                _, _, saved, _ = verify(identifier)
                require(saved["profile"] == current["profile"] and version_order(version) >= version_order(saved["version"]),
                        "请核对原实例版本和隔离模式。")
            if action == "upgrade":
                require(version_order(version) > version_order(current["version"]), "请使用较新版本的向导升级。")
            stop_drained(current)
            if action in ("backup", "upgrade"):
                identifier = archive()
            if action != "backup":
                stage_restore(identifier,Path(assets),version)
        elif action in ("activate", "switch", "rollback"):
            activate(identifier, version, rollback=action == "rollback")
        elif action == "discard":
            discard(identifier)
            print("已移除未启用的候选卷。原配置和数据卷已保留。")
        else:
            raise ValueError("未知维护操作。")


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except (ValueError, OSError, sqlite3.Error, subprocess.SubprocessError, KeyError, TypeError) as error:
        raise SystemExit(f"维护未完成 · {error}" if type(error) is ValueError
                         else f"维护未完成 · {type(error).__name__}，请核对实例和卷后重试。") from None
