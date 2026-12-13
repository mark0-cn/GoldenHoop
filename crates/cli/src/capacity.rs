//! Read Kubernetes node metrics and publish optional scheduling hints.
//! The default scheduler still enforces actual requested resources and taints.
use super::*;
use serde_json::{Value, json};
use std::process::Command as Kubectl;

const LABEL: &str = "goldenhoop.dev.node-restriction.kubernetes.io/capacity";
const NUMA: &str = "goldenhoop.dev.node-restriction.kubernetes.io/numa";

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
    /// Also limit projected slots by the node's unrequested ephemeral storage.
    #[arg(long, default_value_t = 0)]
    ephemeral_mib: u32,
    /// Prefer fresh cache hits on the selected nodes (at most 32 pinned images each).
    #[arg(long)]
    image_cache: bool,
    /// Read NodeResourceTopology and publish a soft single-zone fit hint.
    #[arg(long)]
    numa: bool,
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
    ephemeral: f64,
}

impl Resources {
    fn read(request: &Value) -> Option<Self> {
        let parse = |v: &Value| if v.is_null() { Some(0.0) } else { quantity(v) };
        Some(Self {
            cpu: parse(&request["cpu"])?,
            memory: parse(&request["memory"])?,
            ephemeral: parse(&request["ephemeral-storage"])?,
        })
    }

    fn add(&mut self, other: Self) {
        self.cpu += other.cpu;
        self.memory += other.memory;
        self.ephemeral += other.ephemeral;
    }

    fn max(&mut self, other: Self) {
        self.cpu = self.cpu.max(other.cpu);
        self.memory = self.memory.max(other.memory);
        self.ephemeral = self.ephemeral.max(other.ephemeral);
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
    let mut slots = ((free_cpu * 1000.0 / f64::from(options.cpu_millis))
        .min(free_ram / 1048576.0 / f64::from(options.memory_mib)))
    .floor() as u64;
    if options.ephemeral_mib > 0 {
        let disk = quantity(&status["allocatable"]["ephemeral-storage"])?;
        let available = (disk - requested.ephemeral).max(0.0);
        slots = slots.min((available / (f64::from(options.ephemeral_mib) * 1048576.0)) as u64);
    }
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

fn cache_updates(node: &Value, until: i64) -> Vec<String> {
    let mut cached = std::collections::BTreeSet::new();
    if until > 0 {
        for image in node["status"]["images"].as_array().into_iter().flatten() {
            let Some(key) = image["names"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .find_map(placement::image_cache_key)
            else {
                continue;
            };
            cached.insert(key);
            if cached.len() == 32 {
                break;
            }
        }
    }
    let mut changes: Vec<_> = cached.iter().map(|key| format!("{key}={until}")).collect();
    for key in node["metadata"]["labels"]
        .as_object()
        .into_iter()
        .flat_map(|map| map.keys())
    {
        if key
            .strip_prefix(placement::CACHE_PREFIX)
            .is_some_and(|hash| hash.len() == 56 && hash.bytes().all(|v| v.is_ascii_hexdigit()))
            && !cached.contains(key)
        {
            changes.push(format!("{key}-"));
        }
    }
    changes
}

// Keep CPU and memory paired. Independently maximizing them across zones
// would advertise a combination that no one NUMA node can actually serve.
fn numa_hint(topology: &Value, options: &Options, now: i64) -> Option<(u64, u64, i64)> {
    let updated = topology["metadata"]["managedFields"]
        .as_array()?
        .iter()
        .filter(|field| !field["fieldsV1"]["f:zones"].is_null())
        .filter_map(|field| chrono::DateTime::parse_from_rfc3339(field["time"].as_str()?).ok())
        .map(|time| time.timestamp())
        .max()?;
    if !(-10..=120).contains(&now.saturating_sub(updated)) {
        return None;
    }
    topology["zones"]
        .as_array()?
        .iter()
        .filter(|zone| zone["type"] == "Node")
        .filter_map(|zone| {
            let resources = zone["resources"].as_array()?;
            let available =
                |name: &str| quantity(&resources.iter().find(|r| r["name"] == name)?["available"]);
            let cpu = (available("cpu")? * 1000.0) as u64;
            let memory = (available("memory")? / 1048576.0) as u64;
            Some((cpu, memory, updated.saturating_add(120)))
        })
        .max_by_key(|&(cpu, memory, _)| {
            (cpu / u64::from(options.cpu_millis)).min(memory / u64::from(options.memory_mib))
        })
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
    let topologies = if options.numa {
        read(
            &options.context,
            &[
                "get",
                "noderesourcetopologies.topology.node.k8s.io",
                "--show-managed-fields=true",
                "-o",
                "json",
            ],
        )?
    } else {
        Value::Null
    };
    let topology_by_name: std::collections::HashMap<_, _> = topologies["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((entry["metadata"]["name"].as_str()?, entry)))
        .collect();
    let metrics_by_name: std::collections::HashMap<_, _> = metrics
        .iter()
        .filter_map(|entry| Some((entry["metadata"]["name"].as_str()?, entry)))
        .collect();
    let mut total = 0;
    let mut items = vec![];
    let mut conflicted = Vec::new();
    for node in nodes["items"].as_array().ok_or("invalid node inventory")? {
        let name = node["metadata"]["name"]
            .as_str()
            .ok_or("missing node name")?;
        let observation = metrics_by_name.get(name).copied().unwrap_or(&Value::Null);
        let numa = topology_by_name
            .get(name)
            .and_then(|t| numa_hint(t, options, chrono::Utc::now().timestamp()));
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
            let mut hints = Vec::new();
            if options.image_cache {
                hints.extend(cache_updates(node, until));
            }
            if options.numa {
                let (cpu, memory, expires) = numa.unwrap_or_default();
                hints.extend([
                    format!("{NUMA}-cpu={cpu}"),
                    format!("{NUMA}-memory={memory}"),
                    format!("{NUMA}-until={}", expires.min(until)),
                ]);
            }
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
                .args(hints)
                .stdout(std::process::Stdio::null())
                .status()?;
            if !result.success() {
                conflicted.push(name);
            }
        }
        let mut item = json!({"node":name,"tier":tier,"slots":estimate.map(|e|e.1)});
        if options.numa {
            item["numa_cpu_memory_expiry"] = json!(numa);
        }
        items.push(item);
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
        let mut options = Options {
            context: "test".into(),
            selector: "pool=a".into(),
            cpu_millis: 500,
            memory_mib: 512,
            apply: false,
            watch_seconds: None,
            reserve_cpu_millis: 0,
            reserve_memory_mib: 0,
            ephemeral_mib: 0,
            image_cache: false,
            numa: false,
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
        options.ephemeral_mib = 512;
        assert_eq!(grade(&node, &metrics, &options, reserved), None);
        node["status"]["allocatable"]["ephemeral-storage"] = json!("1024Mi");
        assert_eq!(
            grade(&node, &metrics, &options, Resources::default()),
            Some(("high", 2))
        );
        let topology = json!({
            "metadata":{"managedFields":[{"fieldsV1":{"f:zones":{}}, "time":"2025-01-01T00:00:00Z"}]},
            "zones":[
                {"type":"Node","resources":[{"name":"cpu","available":"5"},{"name":"memory","available":"512Mi"}]},
                {"type":"Node","resources":[{"name":"cpu","available":"2"},{"name":"memory","available":"4Gi"}]}
            ]
        });
        assert_eq!(
            numa_hint(&topology, &options, 1735689600),
            Some((2000, 4096, 1735689720))
        );
        assert_eq!(numa_hint(&topology, &options, 1735689721), None);
        let image = format!("repo/img@sha256:{}", "cd".repeat(32));
        let old = format!("{}{}", placement::CACHE_PREFIX, "ab".repeat(28));
        node["metadata"]["labels"] = json!({ (old.clone()):"1", "example.com/unrelated":"yes" });
        node["status"]["images"] = json!([{"names":["repo/img:latest",image]}]);
        let key = placement::image_cache_key(&image).unwrap();
        assert_eq!(
            cache_updates(&node, 42),
            vec![format!("{key}=42"), format!("{old}-")]
        );
        assert_eq!(cache_updates(&node, 0), vec![format!("{old}-")]);
        node["status"]["conditions"][1]["status"] = json!("True");
        assert_eq!(
            grade(&node, &metrics, &options, Resources::default()),
            Some(("blocked", 0))
        );
    }
}
