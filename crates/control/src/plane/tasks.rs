//! One permission-filtered, stable cursor across commands and disk operations.
//! A typed subject remains available for controlled retry and inspection.
use super::*;
use axum::extract::Query;
use goldenhoop_protocol::KeyResources;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    limit: Option<u32>,
    after: Option<String>,
}
fn bound(after: Option<String>) -> Result<(i64, String), StatusCode> {
    let Some(after) = after else {
        return Ok((i64::MAX, String::new()));
    };
    let bad = StatusCode::BAD_REQUEST;
    let (ts, key) = after.split_once('.').ok_or(bad)?;
    let ts = ts.parse::<i64>().ok().filter(|t| *t > 0).ok_or(bad)?;
    let (id, kind) = key.split_once('.').ok_or(bad)?;
    if !matches!(kind, "command" | "disk") || Uuid::parse_str(id).is_err() || id.len() != 36 {
        return Err(bad);
    }
    Ok((ts, key.to_owned()))
}

impl Unified {
    pub(super) async fn task_page(
        &self,
        config: &Config,
        uri: &Uri,
    ) -> Result<Response, StatusCode> {
        let Query(page) = Query::<Page>::try_from_uri(uri).map_err(|_| StatusCode::BAD_REQUEST)?;
        let limit = page.limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let before = bound(page.after)?;
        let store = self.store()?;
        let allowed = self
            .caller
            .as_ref()
            .map_or(&KeyResources::All, |k| &k.resources);
        let rows = store
            .task_commands(allowed, (before.0, &before.1), limit + 1)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let mut entries:Vec<_>=rows.into_iter().map(|(time,job)|{
            ((time,format!("{}.command",job.id)),json!({"kind":"command","id":job.id,"state":job.phase,"created_at":job.created_at,
                "updated_at":job.updated_at,"job":job}))
        }).collect();
        // A project or sandbox API credential never expands into a disk grant.
        if (self.caller.is_none()
            || self.principal.is_some() && matches!(allowed, KeyResources::Sandboxes(_)))
            && let Some(registry) = config.dev.as_ref().and_then(|h| h.qemu.as_ref())
        {
            let me = self.dev_actor();
            let mut disks = registry
                .disk_tasks(me)
                .map_err(|_| UNAVAILABLE)?
                .into_iter()
                .map(|d| {
                    (
                        (d.created_at.timestamp_micros(), format!("{}.disk", d.id)),
                        d,
                    )
                })
                .filter(|(k, _)| k < &before)
                .collect::<Vec<_>>();
            disks.sort_unstable_by(|a, b| b.0.cmp(&a.0));
            disks.truncate(limit as usize + 1);
            let ids = disks.iter().map(|(_, d)| d.id).collect::<Vec<_>>();
            let seen = store
                .disk_observations(me, &ids)
                .await
                .map_err(|_| UNAVAILABLE)?
                .into_iter()
                .map(|v| (v.id, v))
                .collect::<BTreeMap<_, _>>();
            entries.extend(disks.into_iter().map(|(cursor,d)|{
                let last=seen.get(&d.id);
                let state=if d.complete(){"succeeded"}else if d.failed(){"failed"}else if d.needs_attention(){"attention"}else if d.started_at.is_none(){"scheduled"}else{"running"};
                (cursor,json!({"kind":"disk","id":d.id,"state":state,"created_at":d.created_at,"updated_at":d.updated_at.unwrap_or(d.created_at),
                    "disk":d,"observation":last.map(|v|json!({"worker":v.worker,"observed":v.observed,"phase":v.phase}))}))
            }));
        }
        entries.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        let cursor = if entries.len() > limit as usize {
            let (ts, uid) = &entries[limit as usize - 1].0;
            Some(format!("{ts}.{uid}"))
        } else {
            None
        };
        let items = entries
            .into_iter()
            .take(limit as usize)
            .map(|(_, v)| v)
            .collect::<Vec<_>>();
        Ok(Json(json!({"items":items,"next_cursor":cursor})).into_response())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_page_boundary_cannot_merge_another_category_or_accept_an_invalid_id() {
        let id = Uuid::new_v4();
        let key = |kind: &str| Some(format!("1200.{id}.{kind}"));
        assert!(bound(key("disk")).unwrap() > bound(key("command")).unwrap());
        for raw in [
            key("unknown"),
            Some("3...".into()),
            Some("0.bad.disk".into()),
        ] {
            assert!(bound(raw).is_err())
        }
    }
}
