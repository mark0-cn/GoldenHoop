//! Render Kubernetes objects without applying them, and run one verified task in a fresh
//! named environment. The submitter Pod and sandbox always have different credentials.
use super::*;
use serde_json::Value;

#[derive(clap::Args)]
pub(crate) struct Schedule {
    #[arg(long)]
    namespace: String,
    #[arg(long)]
    name: String,
    /// Standard Kubernetes five-field calendar expression.
    #[arg(long)]
    cron: String,
    /// Pinned image containing the release-matched CLI, available as goldenhoop.
    #[arg(long)]
    image: String,
    /// Existing Secret with endpoint and token keys. No values go into the manifest.
    #[arg(long)]
    secret: String,
    /// Existing ConfigMap with a job.yaml key.
    #[arg(long)]
    config_map: String,
    #[arg(long)]
    environment: String,
    #[arg(long, default_value = "Etc/UTC")]
    timezone: String,
}

#[derive(clap::Args)]
pub(crate) struct Tenant {
    #[arg(long)]
    namespace: String,
    #[arg(long)]
    organization: String,
    #[arg(long,default_value_t=8,value_parser=clap::value_parser!(u32).range(1..=1000))]
    pods: u32,
    #[arg(long,default_value_t=8,value_parser=clap::value_parser!(u32).range(1..=65536))]
    cores: u32,
    #[arg(long,default_value_t=16,value_parser=clap::value_parser!(u32).range(1..=65536))]
    memory_gib: u32,
    #[arg(long,default_value_t=64,value_parser=clap::value_parser!(u32).range(1..=65536))]
    storage_gib: u32,
    /// Existing Kubernetes group for read-only status. Cannot read secrets, logs or exec.
    #[arg(long)]
    observers: String,
}

fn label(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn namespace(s: &str) -> bool {
    label(s) && s != "default" && !s.starts_with("kube-")
}

pub(super) fn schedule(s: &Schedule) -> CliResult<Value> {
    if !namespace(&s.namespace)
        || ![&s.name, &s.secret, &s.config_map, &s.environment]
            .iter()
            .all(|v| label(v))
        || s.name.len() > 52
        || s.cron.split_whitespace().count() != 5
        || s.cron.chars().any(char::is_control)
        || !s.image.rsplit_once("@sha256:").is_some_and(|(p, d)| {
            !p.is_empty()
                && d.len() == 64
                && d.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    {
        return Err("supply valid names, dedicated namespace, calendar expression and digest-pinned CLI image".into());
    }
    let secret =
        |name: &str| json!({"valueFrom":{"secretKeyRef":{"name":s.secret,"key":name}},"name":name});
    Ok(json!({"apiVersion":"batch/v1","kind":"CronJob",
    "metadata":{"namespace":s.namespace,"name":s.name,"labels":{"app.kubernetes.io/managed-by":"goldenhoop"}},
    "spec":{"schedule":s.cron,"timeZone":s.timezone,"concurrencyPolicy":"Forbid","startingDeadlineSeconds":300,
      "successfulJobsHistoryLimit":3,"failedJobsHistoryLimit":5,
      "jobTemplate":{"spec":{"backoffLimit":0,"activeDeadlineSeconds":1800,"template":{"spec":{
        "restartPolicy":"Never","automountServiceAccountToken":false,
        "securityContext":{"runAsNonRoot":true,"runAsUser":65532,"seccompProfile":{"type":"RuntimeDefault"}},
        "volumes":[{"name":"task","configMap":{"name":s.config_map,"items":[{"key":"job.yaml","path":"job.yaml"}]}}],
        "containers":[{"name":"submit","image":s.image,"command":["goldenhoop","workspace","run-once",&s.environment,"/etc/goldenhoop/job.yaml"],
          "env":[secret("GOLDENHOOP_ENDPOINT"),secret("GOLDENHOOP_API_TOKEN")],
          "volumeMounts":[{"name":"task","mountPath":"/etc/goldenhoop","readOnly":true}],
          "securityContext":{"allowPrivilegeEscalation":false,"readOnlyRootFilesystem":true,"capabilities":{"drop":["ALL"]}},
          "resources":{"requests":{"cpu":"50m","memory":"64Mi"},"limits":{"cpu":"1","memory":"256Mi"}}}]
      }}}}}}))
}

pub(super) fn tenant(t: &Tenant) -> CliResult<Value> {
    if !namespace(&t.namespace)
        || !label(&t.organization)
        || t.observers.trim().is_empty()
        || t.observers.starts_with("system:")
        || t.observers.chars().any(char::is_control)
    {
        return Err(
            "provide a dedicated namespace, organization label and a non-system Kubernetes group"
                .into(),
        );
    }
    let metadata = json!({"namespace":t.namespace,"name":"goldenhoop-tenant","labels":{"goldenhoop.io/organization":t.organization}});
    Ok(json!({"apiVersion":"v1","kind":"List","items":[
        {"apiVersion":"v1","kind":"Namespace","metadata":{"name":t.namespace,
         "labels":{"goldenhoop.io/organization":t.organization,"pod-security.kubernetes.io/enforce":"baseline"}}},
        {"apiVersion":"v1","kind":"ResourceQuota","metadata":metadata,"spec":{"hard":{
            "pods":t.pods.to_string(),"requests.cpu":t.cores.to_string(),
            "requests.memory":format!("{}Gi",t.memory_gib),"requests.storage":format!("{}Gi",t.storage_gib)}}},
        {"apiVersion":"rbac.authorization.k8s.io/v1","kind":"Role","metadata":metadata,"rules":[
            {"apiGroups":[""],"resources":["pods","resourcequotas","persistentvolumeclaims"],"verbs":["get","list","watch"]}]},
        {"apiVersion":"rbac.authorization.k8s.io/v1","kind":"RoleBinding","metadata":metadata,
         "subjects":[{"kind":"Group","apiGroup":"rbac.authorization.k8s.io","name":t.observers}],
         "roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"Role","name":"goldenhoop-tenant"}}
    ]}))
}

pub(super) fn load(path: &std::path::Path) -> CliResult<JobSpec> {
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(65537)
        .read_to_end(&mut data)?;
    if data.len() > 65536 {
        return Err("job definition exceeds 64 KiB".into());
    }
    Ok(serde_yaml_ng::from_slice(&data)?)
}
pub(super) async fn once(
    client: &Client,
    environment: &str,
    path: &std::path::Path,
) -> CliResult<u8> {
    let spec = load(path)?;
    if spec.runs != 1
        || spec.interval_seconds.is_some()
        || spec.start_at.is_some()
        || spec.approval
        || spec.command.timeout_seconds > 900
    {
        return Err("calendar jobs require one immediate pre-approved command with a timeout up to 900 seconds".into());
    }
    let allocation = Uuid::new_v4().to_string();
    print_json(&json!({"request_key":allocation,"environment":environment}))?;
    let mut lease = client.lease_environment(environment, &allocation).await?;
    if !lease.is_owned() {
        return Err(format!("check recovered sandbox {} before use", lease.id()).into());
    }
    let id = lease.id();
    let result = tokio::time::timeout(Duration::from_secs(1050), async {
        let mut job = client
            .submit_job(id, &spec, &format!("schedule-{allocation}"))
            .await?;
        print_json(&json!({"sandbox_id":id,"job_id":job.id}))?;
        while matches!(
            job.phase,
            JobPhase::Scheduled | JobPhase::Running | JobPhase::Cancelling
        ) {
            tokio::time::sleep(Duration::from_secs(2)).await;
            job = client
                .jobs(Some(id), None)
                .await?
                .items
                .into_iter()
                .find(|j| j.id == job.id)
                .ok_or("job receipt missing")?;
        }
        Ok::<Job, Box<dyn std::error::Error>>(job)
    })
    .await;
    if let Err(error) = lease.close().await {
        return Err(format!("sandbox {id} cleanup unconfirmed: {error}").into());
    }
    let job = result.map_err(|_| "job deadline exceeded, sandbox collected")??;
    print_json(&json!({"job":job,"sandbox_cleanup":"complete"}))?;
    Ok(u8::from(job.phase != JobPhase::Succeeded))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifests_use_explicit_tenants_and_no_inline_secrets() {
        let mut options = Schedule {
            namespace: "jobs".into(),
            name: "reports".into(),
            cron: "0 9 * * *".into(),
            image: format!("example/cli@sha256:{}", "1".repeat(64)),
            secret: "cli".into(),
            config_map: "report".into(),
            environment: "python".into(),
            timezone: "Asia/Shanghai".into(),
        };
        let value = schedule(&options).unwrap();
        assert_eq!(value["spec"]["concurrencyPolicy"], "Forbid");
        let pod = &value["spec"]["jobTemplate"]["spec"]["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(
            pod["containers"][0]["env"][1]["valueFrom"]["secretKeyRef"]["name"],
            "cli"
        );
        options.image = "example:latest".into();
        assert!(schedule(&options).is_err());
        let mut team = Tenant {
            namespace: "kube-system".into(),
            organization: "engineering".into(),
            pods: 6,
            cores: 4,
            memory_gib: 8,
            storage_gib: 32,
            observers: "research".into(),
        };
        assert!(tenant(&team).is_err());
        team.namespace = "research".into();
        let policy = tenant(&team).unwrap();
        assert_eq!(policy["items"][1]["spec"]["hard"]["pods"], "6");
        assert!(!policy.to_string().contains("secrets"));
    }
}
