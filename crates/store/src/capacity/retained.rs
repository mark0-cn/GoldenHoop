//! Bill running or retained resources to the *original* sandbox identity.
//! A released sandbox no longer uses compute, but retained data is still
//! charged to its owner and environment until physical cleanup completes.
use super::*;

fn readout(v: &mut Usage, k: Metric) -> &mut u64 {
    match k {
        Metric::Jobs => &mut v.jobs,
        Metric::Checkpoints => &mut v.checkpoints,
        Metric::Artifacts => &mut v.artifacts,
        Metric::Contexts => &mut v.contexts,
        Metric::CodeRuns => &mut v.code_runs,
        _ => unreachable!("unsupported counter"),
    }
}

pub(super) async fn usage(
    c: &mut sqlx::AnyConnection,
    t: &mut Totals,
    k: Metric,
) -> Result<(), ApiError> {
    macro_rules! aggregate{
        ($active:literal)=>{concat!("WITH counted AS (",$active,") SELECT COUNT(*), COALESCE(m.value,'') FROM counted LEFT JOIN meta m ON m.key='capacity-run.' || counted.sid GROUP BY 2")};
    }
    let sql = match k {
        Metric::Jobs => aggregate!(
            "SELECT CASE WHEN r.key LIKE 'job-v1.%' THEN json_extract(r.value,'$.job.sandbox_id') END AS sid FROM meta i JOIN meta r ON r.key='job-v1.' || substr(i.key,10) WHERE i.key>='job-live.' AND i.key<'job-live/'"
        ),
        Metric::Checkpoints => aggregate!(
            "SELECT source_sandbox_id AS sid FROM snapshots WHERE NOT(state IN('collected','failed') AND json_extract(payload,'$.cleanup')='complete')"
        ),
        Metric::Artifacts => aggregate!(
            "SELECT sandbox_id AS sid FROM artifacts WHERE NOT(state IN('deleted','failed') AND cleanup='complete')"
        ),
        Metric::Contexts => {
            aggregate!("SELECT sandbox_id AS sid FROM code_contexts WHERE cleanup!='complete'")
        }
        Metric::CodeRuns => aggregate!(
            "SELECT c.sandbox_id AS sid FROM code_runs r JOIN code_contexts c ON c.id=r.context_id WHERE r.settled=0"
        ),
        _ => return Err(internal()),
    };
    let rows: Vec<(i64, String)> = sqlx::query_as(sql).fetch_all(c).await.map_err(db)?;
    for (n, tag) in rows {
        let amount = u64::try_from(n).map_err(|_| internal())?;
        *readout(&mut t.installation, k) += amount;
        if !tag.is_empty() {
            let a: Scope = decode(&tag)?;
            *readout(t.owners.entry(a.owner).or_default(), k) += amount;
            *readout(t.templates.entry(a.template).or_default(), k) += amount;
        }
    }
    Ok(())
}

pub(crate) async fn check_retained(
    tx: &mut MetadataTx<'_>,
    id: Uuid,
    metric: Metric,
) -> Result<(), ApiError> {
    let mut b = budget(tx).await?;
    if matches!(
        metric,
        Metric::Jobs | Metric::Checkpoints | Metric::Artifacts
    ) {
        if b.observation.is_none() || !b.automatic.contains_key(&metric) {
            b.automatic.entry(metric).or_insert(256);
        }
    } else if b.inactive() {
        return Ok(());
    }
    if matches!(metric, Metric::Artifacts | Metric::Checkpoints) {
        b.require_fresh()?
    }
    let mut totals = Totals::default();
    usage(tx, &mut totals, metric).await?;
    let tag = charged(tx, id).await?;
    totals.check(
        &b,
        tag.as_ref().map_or(Uuid::nil(), |a| a.owner),
        tag.as_ref().map_or("", |a| a.template.as_str()),
        metric,
        1,
    )
}
