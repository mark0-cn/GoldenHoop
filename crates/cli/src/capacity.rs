//! Read Kubernetes node metrics and publish optional scheduling hints.
//! The default scheduler still enforces actual requested resources and taints.
use super::*;
use serde_json::{Value, json};
use std::process::Command as Kubectl;

const LABEL: &str = "goldenhoop.dev.node-restriction.kubernetes.io/capacity";

#[derive(clap::Args)]
pub(super) struct Options {
    #[arg(long)]
    context: String,
    /// Limit updates to a named, operator-selected pool.
    #[arg(long)]
    selector: String,
    #[arg(long,default_value_t=1000,value_parser=clap::value_parser!(u32).range(1..))]
    cpu_millis: u32,
    #[arg(long,default_value_t=1024,value_parser=clap::value_parser!(u32).range(1..))]
    memory_mib: u32,
    #[arg(long)]
    apply: bool,
}

fn quantity(value: &Value) -> Option<f64> {
    let text = value.as_str()?;
    let idx = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let factor = match &text[idx..] {
        "n" => 1e-9,
        "u" => 1e-6,
        "m" => 1e-3,
        "" => 1.0,
        "k" | "K" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "Ki" => 1024.0,
        "Mi" => 1048576.0,
        "Gi" => 1073741824.0,
        "Ti" => 1099511627776.0,
        _ => return None,
    };
    let x = text[..idx].parse::<f64>().ok()? * factor;
    x.is_finite().then_some(x)
}

fn grade(node: &Value, metrics: &Value, options: &Options) -> Option<(&'static str, u64)> {
    let status = &node["status"];
    let conditions = status["conditions"].as_array()?;
    let is = |name: &str, state: &str| {
        conditions
            .iter()
            .any(|c| c["type"] == name && c["status"] == state)
    };
    if !is("Ready", "True")
        || node["spec"]["unschedulable"] == true
        || !node["metadata"]["deletionTimestamp"].is_null()
        || !["MemoryPressure", "DiskPressure", "PIDPressure"]
            .iter()
            .all(|n| is(n, "False"))
    {
        return Some(("blocked", 0));
    }
    let observed = chrono::DateTime::parse_from_rfc3339(metrics["timestamp"].as_str()?).ok()?;
    let age = chrono::Utc::now()
        .signed_duration_since(observed)
        .num_seconds();
    if !(-10..=120).contains(&age) {
        return None;
    }
    let cpu = quantity(&status["allocatable"]["cpu"])?;
    let ram = quantity(&status["allocatable"]["memory"])?;
    if cpu <= 0.0 || ram <= 0.0 {
        return None;
    }
    let free_cpu = (cpu - quantity(&metrics["usage"]["cpu"])?).max(0.0);
    let free_ram = (ram - quantity(&metrics["usage"]["memory"])?).max(0.0);
    let slots = ((free_cpu * 1000.0 / f64::from(options.cpu_millis))
        .min(free_ram / 1048576.0 / f64::from(options.memory_mib)))
    .floor() as u64;
    let spare = (free_cpu / cpu).min(free_ram / ram);
    let tier = if slots == 0 {
        "full"
    } else if spare >= 0.6 {
        "high"
    } else if spare >= 0.3 {
        "medium"
    } else {
        "low"
    };
    Some((tier, slots))
}

fn read(context: &str, args: &[&str]) -> CliResult<Value> {
    let output = Kubectl::new("kubectl")
        .arg("--request-timeout=15s")
        .arg("--context")
        .arg(context)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err("kubectl failed to read nodes or metrics.k8s.io".into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

pub(super) fn run(options: Options) -> CliResult<u8> {
    if options.selector.trim().is_empty() || options.context.trim().is_empty() {
        return Err("an explicit context and nonempty pool selector are required".into());
    }
    let nodes = read(
        &options.context,
        &["get", "nodes", "-l", &options.selector, "-o", "json"],
    )?;
    let metrics = read(
        &options.context,
        &["get", "--raw", "/apis/metrics.k8s.io/v1beta1/nodes"],
    )?;
    let metrics = metrics["items"]
        .as_array()
        .ok_or("invalid metrics inventory")?;
    let mut total = 0;
    let mut items = vec![];
    for node in nodes["items"].as_array().ok_or("invalid node inventory")? {
        let name = node["metadata"]["name"]
            .as_str()
            .ok_or("missing node name")?;
        let observation = metrics
            .iter()
            .find(|m| m["metadata"]["name"] == name)
            .unwrap_or(&Value::Null);
        let estimate = grade(node, observation, &options);
        let (tier, slots) = estimate.unwrap_or(("unknown", 0));
        total += slots;
        if options.apply {
            let sampled = observation["timestamp"]
                .as_str()
                .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
                .map_or(0, |v| v.timestamp());
            let sample = format!(
                "{LABEL}-sample={sampled}.{}.{}.{slots}",
                options.cpu_millis, options.memory_mib
            );
            let version = node["metadata"]["resourceVersion"]
                .as_str()
                .ok_or("missing node revision")?;
            let result = Kubectl::new("kubectl")
                .args([
                    "--request-timeout=15s",
                    "--context",
                    &options.context,
                    "label",
                    "node",
                    name,
                    &format!("{LABEL}={tier}"),
                    &sample,
                    "--overwrite",
                    "--resource-version",
                    version,
                ])
                .stdout(std::process::Stdio::null())
                .status()?;
            if !result.success() {
                return Err(
                    format!("could not update {name}; rerun to reconcile this pool").into(),
                );
            }
        }
        items.push(json!({"node":name,"tier":tier,"slots":estimate.map(|e|e.1)}));
    }
    print_json(
        &json!({"items":items,"observed_slots":total,"applied":options.apply,
        "cpu_millis":options.cpu_millis,"memory_mib":options.memory_mib}),
    )?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capacity_accounts_for_pressure_and_missing_observations() {
        let options = Options {
            context: "test".into(),
            selector: "pool=a".into(),
            cpu_millis: 500,
            memory_mib: 512,
            apply: false,
        };
        let mut node = json!({"status":{"conditions":[{"type":"Ready","status":"True"},
            {"type":"DiskPressure","status":"False"},{"type":"MemoryPressure","status":"False"},
            {"type":"PIDPressure","status":"False"}],"allocatable":{"cpu":"4","memory":"4Gi"}}});
        let metrics =
            json!({"timestamp":chrono::Utc::now(),"usage":{"cpu":"1250000000n","memory":"1536Mi"}});
        assert_eq!(grade(&node, &metrics, &options), Some(("high", 5)));
        assert_eq!(grade(&node, &Value::Null, &options), None);
        node["status"]["conditions"][1]["status"] = json!("True");
        assert_eq!(grade(&node, &metrics, &options), Some(("blocked", 0)));
    }
}
