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
    /// Refresh the selected pool continuously at this interval in seconds.
    #[arg(long, value_parser=clap::value_parser!(u64).range(15..=90))]
    watch_seconds: Option<u64>,
    /// CPU headroom kept free on every selected node, in millicores.
    #[arg(long, default_value_t = 0)]
    reserve_cpu_millis: u32,
    /// Memory headroom kept free on every selected node, in MiB.
    #[arg(long, default_value_t = 0)]
    reserve_memory_mib: u32,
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

#[derive(Clone, Copy, Default)]
struct Resources {
    cpu: f64,
    memory: f64,
}

impl Resources {
    fn read(request: &Value) -> Option<Self> {
        let parse = |v: &Value| if v.is_null() { Some(0.0) } else { quantity(v) };
        Some(Self {
            cpu: parse(&request["cpu"])?,
            memory: parse(&request["memory"])?,
        })
    }

    fn add(&mut self, other: Self) {
        self.cpu += other.cpu;
        self.memory += other.memory;
    }

    fn max(&mut self, other: Self) {
        self.cpu = self.cpu.max(other.cpu);
        self.memory = self.memory.max(other.memory);
    }
}

// Restartable init containers remain running alongside later init and app containers.
fn pod_requests(spec: &Value) -> Option<Resources> {
    let mut sidecars = Resources::default();
    let mut peak = Resources::default();
    for container in spec["initContainers"].as_array().into_iter().flatten() {
        let request = Resources::read(&container["resources"]["requests"])?;
        let mut active = sidecars;
        active.add(request);
        peak.max(active);
        if container["restartPolicy"] == "Always" {
            sidecars.add(request);
        }
    }
    for container in spec["containers"].as_array()? {
        sidecars.add(Resources::read(&container["resources"]["requests"])?);
    }
    peak.max(sidecars);
    peak.max(Resources::read(&spec["resources"]["requests"])?);
    peak.add(Resources::read(&spec["overhead"])?);
    Some(peak)
}

fn reservations(pods: &Value) -> CliResult<std::collections::HashMap<&str, Resources>> {
    let mut used = std::collections::HashMap::<&str, Resources>::new();
    for pod in pods["items"].as_array().ok_or("invalid Pod inventory")? {
        if matches!(
            pod["status"]["phase"].as_str(),
            Some("Succeeded" | "Failed")
        ) {
            continue;
        }
        if let Some(node) = pod["spec"]["nodeName"].as_str() {
            let request = pod_requests(&pod["spec"]).ok_or("unrecognized Pod resource request")?;
            used.entry(node).or_default().add(request);
        }
    }
    Ok(used)
}

fn grade(
    node: &Value,
    metrics: &Value,
    options: &Options,
    requested: Resources,
) -> Option<(&'static str, u64)> {
    let status = &node["status"];
    let conditions = status["conditions"].as_array()?;
    let is = |name: &str, state: &str| {
        conditions
            .iter()
            .any(|c| c["type"] == name && c["status"] == state)
    };
    if !is("Ready", "True")
        || node["spec"]["unschedulable"] == true
        || node["spec"]["taints"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|taint| matches!(taint["effect"].as_str(), Some("NoSchedule" | "NoExecute")))
        })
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
    let cpu_in_use = quantity(&metrics["usage"]["cpu"])?.max(requested.cpu);
    let ram_in_use = quantity(&metrics["usage"]["memory"])?.max(requested.memory);
    let free_cpu = (cpu - cpu_in_use - f64::from(options.reserve_cpu_millis) / 1000.0).max(0.0);
    let free_ram = (ram - ram_in_use - f64::from(options.reserve_memory_mib) * 1048576.0).max(0.0);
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
    let Some(interval) = options.watch_seconds else {
        return sample(&options);
    };
    loop {
        if let Err(error) = sample(&options) {
            eprintln!("capacity sample failed: {error}");
        }
        std::thread::sleep(Duration::from_secs(interval));
    }
}

fn sample(options: &Options) -> CliResult<u8> {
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
    let pods = read(
        &options.context,
        &["get", "pods", "--all-namespaces", "-o", "json"],
    )?;
    let requested = reservations(&pods)?;
    let mut total = 0;
    let mut items = vec![];
    let mut conflicted = Vec::new();
    for node in nodes["items"].as_array().ok_or("invalid node inventory")? {
        let name = node["metadata"]["name"]
            .as_str()
            .ok_or("missing node name")?;
        let observation = metrics
            .iter()
            .find(|m| m["metadata"]["name"] == name)
            .unwrap_or(&Value::Null);
        let used = requested.get(name).copied().unwrap_or_default();
        let estimate = grade(node, observation, options, used);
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
            let until = if slots == 0 {
                0
            } else {
                sampled.saturating_add(120)
            };
            let usage = match (
                quantity(&observation["usage"]["cpu"]),
                quantity(&observation["usage"]["memory"]),
                quantity(&node["status"]["allocatable"]["cpu"]),
                quantity(&node["status"]["allocatable"]["memory"]),
            ) {
                (Some(cpu), Some(ram), Some(cores), Some(memory)) => format!(
                    "{LABEL}-usage={sampled}.{}.{}.{}.{}",
                    (cpu * 1000.0).ceil() as u64,
                    ram.ceil() as u64,
                    (cores * 1000.0).ceil() as u64,
                    memory.floor() as u64
                ),
                _ => format!("{LABEL}-usage-"),
            };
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
                    &format!("{LABEL}-until={until}"),
                    &usage,
                    "--overwrite",
                    "--resource-version",
                    version,
                ])
                .stdout(std::process::Stdio::null())
                .status()?;
            if !result.success() {
                conflicted.push(name);
            }
        }
        items.push(json!({"node":name,"tier":tier,"slots":estimate.map(|e|e.1)}));
    }
    if !conflicted.is_empty() {
        return Err(format!(
            "could not update {} nodes; refresh the selected pool",
            conflicted.len()
        )
        .into());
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
            watch_seconds: None,
            reserve_cpu_millis: 0,
            reserve_memory_mib: 0,
        };
        let mut node = json!({"status":{"conditions":[{"type":"Ready","status":"True"},
            {"type":"DiskPressure","status":"False"},{"type":"MemoryPressure","status":"False"},
            {"type":"PIDPressure","status":"False"}],"allocatable":{"cpu":"4","memory":"4Gi"}}});
        let metrics =
            json!({"timestamp":chrono::Utc::now(),"usage":{"cpu":"1250000000n","memory":"1536Mi"}});
        assert_eq!(
            grade(&node, &metrics, &options, Resources::default()),
            Some(("high", 5))
        );
        assert_eq!(
            grade(&node, &Value::Null, &options, Resources::default()),
            None
        );
        let pods = json!({"items":[{"spec":{"nodeName":"n",
            "containers":[{"resources":{"requests":{"cpu":"1500m"}}}],
            "initContainers":[{"restartPolicy":"Always","resources":{"requests":{"cpu":"500m"}}},
                {"resources":{"requests":{"cpu":"2500m"}}}],
            "overhead":{"cpu":"100m"}}}]});
        let reserved = reservations(&pods).unwrap()["n"];
        assert_eq!(grade(&node, &metrics, &options, reserved), Some(("low", 1)));
        node["status"]["conditions"][1]["status"] = json!("True");
        assert_eq!(
            grade(&node, &metrics, &options, Resources::default()),
            Some(("blocked", 0))
        );
    }
}
