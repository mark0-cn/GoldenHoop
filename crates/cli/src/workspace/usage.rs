//! Report reserved capacity and elapsed time. Billing inputs come from the operator.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, serde::Serialize)]
struct Team {
    projects: u64,
    compute_leases: u64,
    reserved_cpu_core_hours: f64,
    reserved_memory_gib_hours: f64,
    retained_disk_gib: f64,
    estimate: f64,
}
#[derive(Default, serde::Serialize)]
struct Agent {
    jobs: u64,
    completed: u64,
    attempts: u64,
    observed_execution_ms: u64,
}

pub(super) async fn run(client: &Client, cpu: f64, memory: f64) -> CliResult<()> {
    if ![cpu, memory]
        .iter()
        .all(|n| n.is_finite() && (0.0..=1e9).contains(n))
    {
        return Err("use finite non-negative prices per reserved core-hour and GiB-hour".into());
    }
    let mut organizations = BTreeMap::<String, Team>::new();
    let mut agents = BTreeMap::<String, BTreeMap<String, Agent>>::new();
    let mut cursor = None;
    let mut seen = BTreeSet::new();
    loop {
        let page = client.projects(cursor).await?;
        for project in page.items {
            if !seen.insert(project.id) {
                return Err("duplicate project while aggregating".into());
            }
            let record = organizations.entry(project.spec.organization).or_default();
            record.projects += 1;
            record.compute_leases += project.sessions;
            record.reserved_cpu_core_hours += project.cpu_millis_seconds as f64 / 3_600_000.0;
            record.reserved_memory_gib_hours += project.memory_mib_seconds as f64 / 3_686_400.0;
            if project.volume.state != VolumeState::Collected {
                record.retained_disk_gib += project.volume.capacity_bytes as f64 / 1_073_741_824.0;
            }
            record.estimate =
                cpu * record.reserved_cpu_core_hours + memory * record.reserved_memory_gib_hours;
        }
        let Some(next) = page.next_cursor else { break };
        if cursor >= Some(next) {
            return Err("project cursor did not advance".into());
        }
        cursor = Some(next);
    }
    cursor = None;
    seen.clear();
    loop {
        let page = client.jobs(None, cursor).await?;
        for job in page.items {
            if !seen.insert(job.id) {
                return Err("duplicate job while aggregating".into());
            }
            let record = agents
                .entry(job.project)
                .or_default()
                .entry(job.agent)
                .or_default();
            record.jobs += 1;
            record.completed += u64::from(job.phase == JobPhase::Succeeded);
            record.attempts += job.attempts.len() as u64;
            record.observed_execution_ms =
                record.observed_execution_ms.saturating_add(job.elapsed_ms);
        }
        let Some(next) = page.next_cursor else { break };
        if cursor >= Some(next) {
            return Err("job cursor did not advance".into());
        }
        cursor = Some(next);
    }
    print_json(
        &json!({"generated_at":chrono::Utc::now(),"rates":{"per_core_hour":cpu,"per_gib_hour":memory},
        "scope":"project compute reservations only, excludes storage and ordinary sandboxes. User-supplied labels are not verified identities.",
        "organizations":organizations,"jobs_by_project_and_agent_label":agents}),
    )
}
