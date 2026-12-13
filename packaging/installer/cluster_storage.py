"""Private persistent PostgreSQL and S3 for the single-node cluster installer."""

import base64
from pathlib import Path
import secrets
from urllib.parse import urlsplit

from bootstrap import atomic, protected, require


# The offline system bundle carries these same OCI files under shorter names.
IMAGES = {"postgres.oci.tar": "goldenhoop-postgres-linux-amd64.oci.tar",
          "s3.oci.tar": "goldenhoop-rustfs-linux-amd64.oci.tar"}
POSTGRES = "docker.io/library/postgres@sha256:c7a16500f728a9c09731e772f228ee7a29615585e8019772f05b620522f62d03"
S3 = "docker.io/rustfs/rustfs@sha256:ee717072290bec9b11abfc0365f8310b00df1cd9b3639943edae47bdef05044a"
PINNED = {"postgres.oci.tar": POSTGRES, "s3.oci.tar": S3}
EXTERNAL = {"metadataUrlFile", "journalUrlFile", "s3Endpoint", "s3Bucket", "s3Region",
            "s3AccessKeyFile", "s3SecretKeyFile"}


def secret(path, bytes_=32):
    if not path.exists():
        atomic(path, secrets.token_hex(bytes_).encode() + b"\n")
    require(protected(path).st_mode & 0o077 == 0, "秘密文件必须由 root 独占。")
    return path.read_text().strip()


def private_config(c, path):
    spec = c.read(Path(path))
    require(set(spec) == EXTERNAL and all(isinstance(x, str) and x.isprintable() for x in spec.values()),
            "外部存储配置需要独立的元数据/分配数据库及 S3 的地址、桶、区域和私有凭据文件。")
    for name in ("metadataUrlFile", "journalUrlFile", "s3AccessKeyFile", "s3SecretKeyFile"):
        c.installed_private_file(spec[name])
    return spec


def pods(c, kube, plan, state, owner):
    n = plan["namespace"] + "-data"
    namespace = c.resource("v1", "Namespace", n, owner)
    namespace["metadata"]["labels"] = {"pod-security.kubernetes.io/enforce": "baseline"}
    c.create(kube, namespace)
    port = plan["ports"]
    password = secret(state / "database-admin")
    access, s3secret = secret(state / "s3-access", 12), secret(state / "s3-secret")
    wire = {k: base64.b64encode(v.encode()).decode() for k, v in
            {"POSTGRES_PASSWORD": password, "RUSTFS_ACCESS_KEY": access, "RUSTFS_SECRET_KEY": s3secret}.items()}
    c.create(kube, c.resource("v1", "Secret", "storage-auth", owner, n, type="Opaque", data=wire))
    c.create(kube, c.resource("networking.k8s.io/v1", "NetworkPolicy", "goldenhoop-storage-deny", owner, n,
                              spec={"podSelector": {}, "policyTypes": ["Ingress", "Egress"]}))
    c.create(kube, c.resource("v1", "ServiceAccount", "forward", owner, n, automountServiceAccountToken=False))
    c.create(kube, c.resource("rbac.authorization.k8s.io/v1", "Role", "forward", owner, n, rules=[
        {"apiGroups": [""], "resources": ["pods"], "resourceNames": ["postgres-0", "s3-0"], "verbs": ["get"]},
        {"apiGroups": [""], "resources": ["pods/portforward"], "resourceNames": ["postgres-0", "s3-0"],
         "verbs": ["get", "create"]}]))
    c.create(kube, c.resource("rbac.authorization.k8s.io/v1", "RoleBinding", "forward", owner, n,
                              roleRef={"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "forward"},
                              subjects=[{"kind": "ServiceAccount", "name": "forward", "namespace": n}]))
    kubeconfig = c.service_credentials(kube, state, owner, n, "forward")

    for name, image, target, data_path, mounts, settings in (
        ("postgres", POSTGRES, 5432, "/var/lib/postgresql/data", [],
         {"PGDATA": "/var/lib/postgresql/data/pgdata"}),
        ("s3", S3, 9000, "/data", [{"name": "logs", "mountPath": "/logs"}, {"name": "tmp", "mountPath": "/tmp"}],
         {"RUSTFS_CONSOLE_ENABLE": "false", "RUSTFS_OBS_LOG_DIRECTORY": "/logs", "RUSTFS_OBS_LOGGER_LEVEL": "error"}),
    ):
        is_pg = name == "postgres"
        c.recovery.checkpoint(c, state, 6 if is_pg else 7)
        selector = {"app.kubernetes.io/name": name, "app.kubernetes.io/instance": owner}
        c.create(kube, c.resource("v1", "Service", name, owner, n,
                                  spec={"clusterIP": "None", "selector": selector,
                                        "ports": [{"name": name, "port": target, "targetPort": target}]}))
        env = [{"name": k, "value": v} for k, v in settings.items()]
        for key in (["POSTGRES_PASSWORD"] if is_pg else ["RUSTFS_ACCESS_KEY", "RUSTFS_SECRET_KEY"]):
            env.append({"name": key, "valueFrom": {"secretKeyRef": {"name": "storage-auth", "key": key}}})
        container = {"name": name, "image": image, "imagePullPolicy": "Never",
                     "env": env, "ports": [{"containerPort": target, "name": name}],
                     "volumeMounts": [{"name": "data", "mountPath": data_path}, *mounts],
                     "securityContext": {"allowPrivilegeEscalation": False},
                     "readinessProbe": {"tcpSocket": {"port": target}, "periodSeconds": 3, "failureThreshold": 3},
                     "resources": {"requests": {"memory": "128Mi", "cpu": "100m"},
                                   "limits": {"memory": "1Gi", "cpu": "2"}}}
        pod = {"automountServiceAccountToken": False,
               "securityContext": {"seccompProfile": {"type": "RuntimeDefault"}},
               "nodeSelector": {"kubernetes.io/hostname": plan["hostname"]}, "containers": [container]}
        if not is_pg:
            pod["volumes"] = [{"name": v, "emptyDir": {"sizeLimit": "32Mi"}} for v in ("logs", "tmp")]
            pod["securityContext"].update(runAsUser=10001, runAsGroup=10001, fsGroup=10001, runAsNonRoot=True)
            container.update(args=["/data"])
            container["securityContext"].update(capabilities={"drop": ["ALL"]}, readOnlyRootFilesystem=True)
        c.create(kube, c.resource("apps/v1", "StatefulSet", name, owner, n, spec={
            "serviceName": name, "replicas": 1, "selector": {"matchLabels": selector},
            "template": {"metadata": {"labels": selector}, "spec": pod},
            "volumeClaimTemplates": [{"metadata": {"name": "data"}, "spec": {
                "storageClassName": plan["storage_class"], "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "2Gi"}}}}],
        }))
        kube.cmd("rollout", "status", "statefulset/" + name, "-n", n, "--timeout=360s", timeout=390)
        service = f"goldenhoop-{owner}-{name}.service"
        # The forwarder can read or forward only the two installer-owned pods.
        c.systemd_start(service, [kube.base[0], "--kubeconfig", kubeconfig, "-n", n, "port-forward",
                                 "--address=127.0.0.1", f"pod/{name}-0", f"{port[name]}:{target}"],
                        after=plan["after"])

    for db in ("metadata", "allocation"):
        value = secret(state / f"{db}-password")
        admin = f"postgresql://postgres:{password}@127.0.0.1:{port['postgres']}/postgres?sslmode=disable"
        c.wait(lambda: sql_ready(c, admin), 45, "专用 PostgreSQL 尚未就绪。")
        if not c.services.sql(c.rules, admin, f"SELECT 1 FROM pg_roles WHERE rolname='gh_{db}'"):
            c.services.sql(c.rules, admin, f"CREATE ROLE gh_{db} LOGIN PASSWORD '{value}'")
        if not c.services.sql(c.rules, admin, f"SELECT 1 FROM pg_database WHERE datname='gh_{db}'"):
            c.services.sql(c.rules, admin, f"CREATE DATABASE gh_{db} OWNER gh_{db}")
        url = f"postgresql://gh_{db}:{value}@127.0.0.1:{port['postgres']}/gh_{db}?sslmode=disable"
        c.keep(state / f"{db}.url", (url + "\n").encode())
        require(c.services.sql(c.rules, url, "SELECT current_user") == f"gh_{db}", "专用数据库身份不符。")
    spec = {"metadataUrlFile": str(state / "metadata.url"), "journalUrlFile": str(state / "allocation.url"),
            "s3Endpoint": "http://127.0.0.1:" + str(port["s3"]), "s3Bucket": "goldenhoop-" + owner,
            "s3Region": "us-east-1", "s3AccessKeyFile": str(state / "s3-access"), "s3SecretKeyFile": str(state / "s3-secret")}
    c.wait(lambda: bucket_ready(c, spec, access, s3secret), 75, "专用 S3 尚未就绪或桶验证失败。")
    return spec


def sql_ready(c, url):
    try:
        return c.services.sql(c.rules, url, "SELECT 1") == "1"
    except c.rules.Refused:
        return False


def bucket_ready(c, spec, access, token):
    try:
        c.services.check_bucket(c.rules, spec, access, token, provision=True)
        return True
    except c.rules.Refused:
        return False


def journal(c, spec, sql_file):
    database = Path(spec["journalUrlFile"]).read_text().strip()
    c.services.database(c.rules, database)
    present = c.services.sql(c.rules, database, "SELECT to_regclass('goldenhoop_kube_allocations_v1') IS NOT NULL")
    if present == "t":
        return
    # The schema comes from the verified candidate, applied only to the selected allocation database.
    c.services.sql(c.rules, database, sql_file.read_text())
