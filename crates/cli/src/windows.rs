//! Explicit Kubernetes operator commands for ephemeral Windows desktops.
//! An approved, preinstalled PVC stays read-only under a KubeVirt copy-on-write disk.
//! This adapter does not issue Linux sandbox credentials or claim guest readiness.
use super::*;
use serde_json::{Value, json};
use std::process::{Command as Process, Stdio};

#[derive(clap::Args)]
pub(super) struct Options {
    /// Always select a reviewed Kubernetes context and a workload namespace explicitly.
    #[arg(long)]
    context: String,
    #[arg(long)]
    namespace: String,
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Print a KubeVirt manifest only. No cluster access.
    Manifest(Shape),
    /// Verify PVC and admission, then create a new virtual machine instance.
    Start(Shape),
    /// Inspect the actual VMI phase, binding and Kubernetes UID.
    Status { id: Uuid },
    /// Start the installed virtctl VNC viewer after checking the original UID.
    Connect {
        id: Uuid,
        #[arg(long)]
        uid: Uuid,
    },
    /// Delete only the original UID and wait for confirmed VMI removal.
    Stop {
        id: Uuid,
        #[arg(long)]
        uid: Uuid,
    },
}

#[derive(clap::Args)]
struct Shape {
    /// Generate a UUID once per desktop, then retain it to query uncertain submissions.
    #[arg(long)]
    id: Uuid,
    /// Operator-prepared licensed Windows installation on a filesystem PVC.
    #[arg(long)]
    pvc: String,
    #[arg(long,default_value_t=2,value_parser=clap::value_parser!(u32).range(1..=32))]
    cores: u32,
    #[arg(long,default_value_t=4,value_parser=clap::value_parser!(u32).range(2..=128))]
    memory_gib: u32,
    #[arg(long)]
    uefi: bool,
}

fn valid(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn name(id: Uuid) -> String {
    format!("goldenhoop-win-{id}")
}
fn manifest(namespace: &str, spec: &Shape) -> CliResult<Value> {
    if !valid(namespace) || !valid(&spec.pvc) || spec.id.is_nil() {
        return Err("use a nonzero instance UUID and DNS labels for namespace and PVC".into());
    }
    let mut v = json!({"apiVersion":"kubevirt.io/v1","kind":"VirtualMachineInstance",
        "metadata":{"name":name(spec.id),"namespace":namespace,"labels":{"app.kubernetes.io/managed-by":"goldenhoop","goldenhoop.io/windows-id":spec.id,"kubevirt.io/os":"windows"}},
        "spec":{"terminationGracePeriodSeconds":60,
            "domain":{"cpu":{"cores":spec.cores},"resources":{"requests":{"memory":format!("{}Gi",spec.memory_gib)}},
                "devices":{"autoattachPodInterface":false,"disks":[{"name":"system","disk":{"bus":"sata"}}]},
                "clock":{"utc":{}},"features":{"acpi":{}}},
            "volumes":[{"name":"system","ephemeral":{"persistentVolumeClaim":{"claimName":spec.pvc}}}]}
    });
    if spec.uefi {
        v["spec"]["domain"]["firmware"] = json!({"bootloader":{"efi":{}}});
    }
    Ok(v)
}
fn runner(program: &str, context: &str, namespace: &str) -> Process {
    let mut c = Process::new(program);
    c.arg(format!("--context={context}"))
        .arg(format!("--namespace={namespace}"))
        .env_remove("GOLDENHOOP_API_TOKEN")
        .env_remove("GOLDENHOOP_WEBHOOK_SECRET");
    c
}
fn kubectl(opt: &Options, args: &[&str], body: Option<&Value>) -> CliResult<Value> {
    let mut child = runner("kubectl", &opt.context, &opt.namespace)
        .arg("--request-timeout=30s")
        .args(args)
        .stdin(if body.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .spawn()?;
    if let Some(data) = body {
        serde_json::to_writer(child.stdin.take().ok_or("kubectl input unavailable")?, data)?;
    }
    let result = child.wait_with_output()?;
    if !result.status.success() {
        return Err(
            "kubectl operation not confirmed, query the original ID before retrying".into(),
        );
    }
    if result.stdout.is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&result.stdout)?)
}
fn check(v: &Value, namespace: &str, id: Uuid) -> CliResult<Uuid> {
    let m = &v["metadata"];
    if v["kind"] != "VirtualMachineInstance"
        || m["name"] != name(id)
        || m["namespace"] != namespace
        || m["labels"]["app.kubernetes.io/managed-by"] != "goldenhoop"
        || m["labels"]["goldenhoop.io/windows-id"] != id.to_string()
    {
        return Err("unrecognized VMI ownership".into());
    }
    let uid: Uuid = m["uid"].as_str().ok_or("missing VMI UID")?.parse()?;
    if uid.is_nil() {
        return Err("invalid VMI UID".into());
    }
    Ok(uid)
}
fn get(opts: &Options, id: Uuid) -> CliResult<Value> {
    kubectl(
        opts,
        &[
            "get",
            "virtualmachineinstance.kubevirt.io",
            &name(id),
            "--ignore-not-found",
            "-o",
            "json",
        ],
        None,
    )
}
fn summary(opts: &Options, id: Uuid, data: &Value) -> CliResult<()> {
    let uid = check(data, &opts.namespace, id)?;
    print_json(
        &json!({"id":id,"uid":uid,"phase":data["status"]["phase"],"node":data["status"]["nodeName"],
        "disk":"ephemeral","guest_verified":false}),
    )
}

pub(super) fn run(options: Options) -> CliResult<u8> {
    let opt = &options;
    if opt.context.trim().is_empty()
        || opt.context.chars().any(char::is_control)
        || !valid(&opt.namespace)
    {
        return Err("provide the exact context and namespace".into());
    }
    match &opt.action {
        Action::Manifest(spec) => print_json(&manifest(&opt.namespace, spec)?)?,
        Action::Start(spec) => {
            let v = manifest(&opt.namespace, spec)?;
            let pvc = kubectl(opt, &["get", "pvc", &spec.pvc, "-o", "json"], None)?;
            if pvc["status"]["phase"] != "Bound"
                || pvc["spec"]["volumeMode"] != "Filesystem"
                || !pvc["metadata"]["deletionTimestamp"].is_null()
            {
                return Err("prepare a bound filesystem PVC containing a Windows disk".into());
            }
            let reviewed = kubectl(
                opt,
                &["create", "-f", "-", "--dry-run=server", "-o", "json"],
                Some(&v),
            )?;
            if reviewed["spec"]["domain"]["devices"]["autoattachPodInterface"] != false
                || reviewed["spec"]["volumes"][0]["ephemeral"]["persistentVolumeClaim"]["claimName"]
                    != spec.pvc
                || reviewed["spec"]["volumes"]
                    .as_array()
                    .is_none_or(|volumes| volumes.len() != 1)
                || reviewed["spec"]["networks"]
                    .as_array()
                    .is_some_and(|networks| !networks.is_empty())
            {
                return Err("KubeVirt admission changed the offline guest plan".into());
            }
            let created = kubectl(opt, &["create", "-f", "-", "-o", "json"], Some(&v))?;
            summary(opt, spec.id, &created)?;
        }
        Action::Status { id } => summary(opt, *id, &get(opt, *id)?)?,
        Action::Connect { id, uid } => {
            let value = get(opt, *id)?;
            if check(&value, &opt.namespace, *id)? != *uid
                || value["status"]["phase"] != "Running"
                || !value["metadata"]["deletionTimestamp"].is_null()
            {
                return Err("original Windows VMI is not running".into());
            }
            if !runner("virtctl", &opt.context, &opt.namespace)
                .args(["vnc", &name(*id)])
                .status()?
                .success()
            {
                return Err("viewer could not connect".into());
            }
        }
        Action::Stop { id, uid } => {
            let v = get(opt, *id)?;
            if !v.is_null() {
                if check(&v, &opt.namespace, *id)? != *uid {
                    return Err("refusing to remove a replacement VMI".into());
                }
                let path = format!(
                    "/apis/kubevirt.io/v1/namespaces/{}/virtualmachineinstances/{}",
                    opt.namespace,
                    name(*id)
                );
                kubectl(
                    opt,
                    &["delete", "--raw", &path, "-f", "-"],
                    Some(
                        &json!({"kind":"DeleteOptions","apiVersion":"v1","preconditions":{"uid":uid}}),
                    ),
                )?;
                let deadline = std::time::Instant::now() + Duration::from_secs(180);
                loop {
                    let current = get(opt, *id)?;
                    if current.is_null() {
                        break;
                    }
                    if check(&current, &opt.namespace, *id)? != *uid
                        || std::time::Instant::now() >= deadline
                    {
                        return Err("cannot confirm removal of original VMI".into());
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
            print_json(&json!({"id":id,"uid":uid,"vmi_absent":true}))?;
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_desktop_keeps_pvc_and_validates_ownership() {
        let shape = Shape {
            id: Uuid::new_v4(),
            pvc: "golden-windows".into(),
            cores: 2,
            memory_gib: 4,
            uefi: true,
        };
        let mut v = manifest("work", &shape).unwrap();
        assert_eq!(
            v["spec"]["domain"]["devices"]["autoattachPodInterface"],
            false
        );
        assert_eq!(
            v["spec"]["volumes"][0]["ephemeral"]["persistentVolumeClaim"]["claimName"],
            "golden-windows"
        );
        assert!(manifest("../other", &shape).is_err());
        let uid = Uuid::new_v4();
        v["metadata"]["uid"] = json!(uid);
        assert_eq!(check(&v, "work", shape.id).unwrap(), uid);
        assert!(check(&v, "work", Uuid::new_v4()).is_err());
    }
}
