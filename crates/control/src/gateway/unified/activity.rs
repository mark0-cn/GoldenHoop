//! Most recent events from a fixed high-water mark per installation.
//! A per-stream cursor avoids duplicate rows when the next page itself emits audit events.
use super::*;
use goldenhoop_protocol::AuditPage;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivityQuery {
    before: Option<String>,
}

const PAGE: u32 = 80;

impl Unified {
    pub(super) async fn activity(&self, uri: &Uri) -> Result<Response, StatusCode> {
        let axum::extract::Query(query) = axum::extract::Query::<ActivityQuery>::try_from_uri(uri)
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let mut cursors = if let Some(raw) = query.before {
            let mut cursors = BTreeMap::new();
            for pair in raw.split(',') {
                let (id, n) = pair.split_once(':').ok_or(StatusCode::BAD_REQUEST)?;
                let id = Uuid::parse_str(id).map_err(|_| StatusCode::BAD_REQUEST)?;
                let n = n.parse::<u64>().map_err(|_| StatusCode::BAD_REQUEST)?;
                if n > i64::MAX as u64 || cursors.insert(id, n).is_some() {
                    return Err(StatusCode::BAD_REQUEST);
                }
            }
            if cursors.len() != self.members.len() + 1 {
                return Err(StatusCode::CONFLICT);
            }
            Some(cursors)
        } else {
            None
        };
        let store = self.routing.as_ref().ok_or(UNAVAILABLE)?;
        let mut remaining = BTreeMap::new();
        let mut items = Vec::new();
        let map = self.key_aliases().await?;
        for member in self.members.iter().map(Some).chain(std::iter::once(None)) {
            let id = member.map_or(self.id, |m| m.installation);
            let until = if let Some(cursor) = &mut cursors {
                cursor.remove(&id).ok_or(StatusCode::CONFLICT)?
            } else if let Some(m) = member {
                m.exchange::<AuditPage>(Method::GET, "/v1/audit?after=0&limit=1", None)
                    .await?
                    .through_sequence
            } else {
                store
                    .audit_page(0, 1)
                    .await
                    .map_err(|_| UNAVAILABLE)?
                    .through_sequence
            };
            let start = until.saturating_sub(PAGE.into());
            remaining.insert(id, start);
            if until == 0 {
                continue;
            }
            let page = if let Some(m) = member {
                m.exchange::<AuditPage>(
                    Method::GET,
                    &format!("/v1/audit?after={start}&through={until}&limit={PAGE}"),
                    None,
                )
                .await?
            } else {
                store
                    .audit_page_through(start, PAGE, Some(until))
                    .await
                    .map_err(|_| UNAVAILABLE)?
            };
            if page.through_sequence != until {
                return Err(OFFLINE);
            }
            for row in page.items {
                let timestamp = row.timestamp;
                let mut v = serde_json::to_value(&row).map_err(|_| OFFLINE)?;
                // The gateway emits one creation/revocation per logical key.
                if let Some(target) = row.event.target_id
                    && map.contains_key(&(id, target))
                    && matches!(v["action"].as_str(), Some("key_create" | "key_revoke"))
                {
                    continue;
                }
                if let Some(child) = row.event.key_id
                    && let Some(key) = map.get(&(id, child))
                {
                    v["key_id"] = json!(key);
                }
                v["installation_id"] = json!(id);
                items.push((timestamp, v));
            }
        }
        items.sort_by_key(|item| std::cmp::Reverse(item.0));
        let next = remaining.values().any(|n| *n > 0).then(|| {
            remaining
                .iter()
                .map(|(id, n)| format!("{id}:{n}"))
                .collect::<Vec<_>>()
                .join(",")
        });
        Ok(([(header::CACHE_CONTROL,"no-store")],Json(json!({"items":items.into_iter().map(|(_,v)|v).collect::<Vec<_>>(),"next_before":next}))).into_response())
    }
}
