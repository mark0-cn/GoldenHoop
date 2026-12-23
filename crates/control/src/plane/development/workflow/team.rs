//! Project ownership, roles and version-bound grants. The administrator can
//! distribute platform images without inheriting another team's files.
use super::*;
use goldenhoop_protocol::workflow::team::{Abilities, Change, MemberRole, Revision};
use goldenhoop_store::team::{ALL, DELEGATE, MAINTAIN, SNAPSHOT, USE};
use std::collections::BTreeMap;
mod assignments;
mod images;
mod lifecycle;
mod members;
mod requests;
mod sharing;
mod templates;
pub(super) use lifecycle::purge_due;
type Users = BTreeMap<Uuid, (String, bool)>;

struct Access {
    role: String,
    state: String,
    revision: i64,
    title: String,
    owner: Uuid,
    quota: Option<i64>,
    external: bool,
    platform: bool,
}
impl Access {
    fn owner(&self) -> bool {
        self.role == "owner"
    }
    fn manage(&self) -> bool {
        self.owner() || self.role == "maintainer"
    }
    fn member(&self) -> bool {
        self.role != "platform"
    }
    fn active(&self) -> bool {
        self.state == "active"
    }
}

fn parse_role(s: &str) -> bool {
    matches!(s, "editor" | "tester" | "maintainer" | "reader")
}
fn retention(value: Option<String>) -> i64 {
    value
        .and_then(|s| s.parse().ok())
        .filter(|v| (1..=3650).contains(v))
        .unwrap_or(30)
}

impl Context<'_> {
    fn platform(&self) -> bool {
        self.user.caller.is_none() && self.actor == self.root.id
    }
    fn human(&self) -> bool {
        self.platform()
            || self.user.principal.is_some() && self.user.browser_web.is_some() && !self.bound()
    }
    pub(super) async fn people(&self) -> R<Users> {
        let mut out = Users::new();
        for a in accounts::recipients(self.root.store()?)
            .await
            .map_err(vm::fault)?
        {
            if a["enabled"] == true && a["activated"] == true {
                out.insert(
                    uuid(a["id"].as_str().ok_or_else(internal)?)?,
                    (
                        a["email"].as_str().ok_or_else(internal)?.to_owned(),
                        a["role"] == "developer",
                    ),
                );
            }
        }
        out.insert(self.root.id, ("平台管理员".to_owned(), true));
        Ok(out)
    }
    async fn access(&self, tx: &mut Tx<'_>, write: bool) -> R<Access> {
        let sql="SELECT s.title,s.owner,s.lifecycle,s.revision,s.run_quota,s.external_sharing,coalesce(m.team_role,m.role) AS role
            FROM flow_spaces s LEFT JOIN flow_members m ON m.space=s.id AND m.subject=$1
            WHERE s.id=$2 AND s.id<>s.owner AND s.lifecycle NOT IN ('purged','purging')";
        if write {
            let _: String = sqlx::query_scalar(
                "SELECT id FROM flow_spaces WHERE id=$1 AND id<>owner FOR UPDATE",
            )
            .bind(self.space.to_string())
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(gone)?;
        }
        let row = sqlx::query(sql)
            .bind(self.actor.to_string())
            .bind(self.space.to_string())
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(gone)?;
        let owner = uuid(row.try_get("owner")?)?;
        let platform = self.platform();
        let state: String = row.try_get("lifecycle")?;
        let role = if owner == self.actor {
            "owner".to_owned()
        } else if let Some(r) = row
            .try_get::<Option<String>, _>("role")?
            .filter(|r| parse_role(r))
        {
            r
        } else if platform {
            "platform".to_owned()
        } else {
            return Err(gone());
        };
        if state == "trashed" && owner != self.actor {
            return Err(gone());
        }
        Ok(Access {
            title: row.try_get("title")?,
            owner,
            state,
            role,
            platform,
            revision: row.try_get("revision")?,
            quota: row.try_get("run_quota")?,
            external: row.try_get("external_sharing")?,
        })
    }

    pub(super) async fn team_index(&self) -> R<Value> {
        if self.bound() {
            return Err(denied());
        }
        let rows=sqlx::query("SELECT s.id,s.title,s.owner,s.lifecycle,s.revision,s.removed_at,coalesce(m.team_role,m.role) AS role
             FROM flow_spaces s LEFT JOIN flow_members m ON m.space=s.id AND m.subject=$1
             WHERE s.id<>s.owner AND s.lifecycle IN ('active','archived','trashed')
             AND (s.owner=$1 OR (s.lifecycle<>'trashed' AND (m.subject IS NOT NULL OR $2=1))) ORDER BY s.title,s.id")
            .bind(self.actor.to_string()).bind(i32::from(self.platform())).fetch_all(self.db()).await?;
        let mut spaces = Vec::new();
        for row in rows {
            let owner = uuid(row.try_get("owner")?)?;
            let role = if owner == self.actor {
                "owner".to_owned()
            } else {
                row.try_get::<Option<String>, _>("role")?
                    .unwrap_or("platform".into())
            };
            spaces.push(json!({"id":row.try_get::<String,_>("id")?,"name":row.try_get::<String,_>("title")?,
                "state":row.try_get::<String,_>("lifecycle")?,"role":role,"revision":row.try_get::<i64,_>("revision")?,"removed_at":row.try_get::<Option<i64>,_>("removed_at")?}));
        }
        let days = retention(
            sqlx::query_scalar("SELECT value FROM meta WHERE key='team-retention-days.v1'")
                .fetch_optional(self.db())
                .await?,
        );
        Ok(json!({"items":spaces,"days":days,"platform":self.platform()}))
    }
    pub(super) async fn team_route(&self, req: Request<Body>, rest: &[&str]) -> R<Response> {
        if self.bound() {
            return Err(denied());
        }
        let value = match (req.method(), rest) {
            (&Method::GET, []) => self.team_view().await?,
            (&Method::GET, ["impact"]) => {
                let mut tx = writer(self.db()).await?;
                let access = self.access(&mut tx, false).await?;
                if !access.owner() || !self.human() {
                    return Err(denied());
                }
                self.impact(&mut tx).await?
            }
            (&Method::GET, ["members", subject, "images"]) => {
                let who = canonical(subject)?;
                let mut tx = writer(self.db()).await?;
                let a = self.access(&mut tx, false).await?;
                if !self.human() || !a.active() || (!a.manage() && !a.platform && who != self.actor)
                {
                    return Err(denied());
                }
                if who != a.owner {
                    let member: bool = sqlx::query_scalar(
                        "SELECT EXISTS(SELECT 1 FROM flow_members WHERE space=$1 AND subject=$2)",
                    )
                    .bind(self.space.to_string())
                    .bind(who.to_string())
                    .fetch_one(&mut *tx)
                    .await?;
                    if !member {
                        return Err(gone());
                    }
                }
                let active = self.people().await?.get(&who).is_some_and(|u| u.1);
                let current = goldenhoop_store::team::image_actions(&mut tx, self.space, who, None)
                    .await
                    .map_err(vm::fault)?;
                let items:Vec<_>=current.into_iter().map(|((image,_),permissions)|json!({"id":image,"rights":if active{permissions.current}else{0}})).collect();
                json!({"space":self.space,"member":who,"revision":a.revision,"items":items,"developer":active})
            }
            (&Method::GET, ["directory"]) => {
                let mut tx = writer(self.db()).await?;
                let a = self.access(&mut tx, false).await?;
                if !self.human() || !a.manage() || !a.active() {
                    return Err(denied());
                }
                drop(tx);
                let who = self.people().await?;
                json!({"items":who.into_iter().filter(|(id,_)|*id!=self.actor).map(|(id,(label,developer))|json!({"id":id,"label":label,"developer":developer})).collect::<Vec<_>>()})
            }
            (&Method::POST, []) => {
                let key = goldenhoop_control::http::idempotency_key(req.headers())
                    .map_err(|_| invalid())?
                    .to_owned();
                let input: Revision = presets::json_body(req, 256 * 1024).await?;
                self.change_team(&key, input).await?
            }
            _ => return Err(invalid()),
        };
        Ok(Json(value).into_response())
    }
    async fn team_view(&self) -> R<Value> {
        let mut tx = writer(self.db()).await?;
        let a = self.access(&mut tx, false).await?;
        let mut view = json!({"id":self.space,"name":a.title,"state":a.state,"role":a.role,"revision":a.revision,
            "manage":a.manage()&&a.active()&&self.human(),"platform":a.platform,"owner":a.owner,"run_quota":a.quota,"external_sharing":a.external});
        if a.state == "trashed" {
            return Ok(view);
        }
        let sid = self.space.to_string();
        let rows:Vec<(String,String,String)>=sqlx::query_as("SELECT subject,label,coalesce(team_role,role) FROM flow_members WHERE space=$1 ORDER BY label")
            .bind(&sid).fetch_all(&mut *tx).await?;
        let owner_label = if self.human() {
            self.people().await?.remove(&a.owner).map(|p| p.0)
        } else {
            None
        };
        let mut members = vec![
            json!({"id":a.owner,"role":"owner","label":owner_label.as_deref().unwrap_or("项目负责人")}),
        ];
        for (id, label, role) in rows {
            members.push(json!({"id":id,"role":role,"label":label}));
        }
        let mut groups = Vec::new();
        for row in sqlx::query("SELECT g.id,g.label,coalesce(json_agg(m.subject) FILTER(WHERE m.subject IS NOT NULL),'[]')::text AS members
                FROM flow_groups g LEFT JOIN flow_group_members m ON m.group_id=g.id AND m.space=g.space WHERE g.space=$1 GROUP BY g.space,g.id ORDER BY g.label")
            .bind(&sid).fetch_all(&mut *tx).await?{
            groups.push(json!({"id":row.try_get::<String,_>("id")?,"name":row.try_get::<String,_>("label")?,"members":decode::<Value>(row.try_get("members")?)?}));
        }
        let mut roles = BTreeMap::new();
        for r in ["editor", "maintainer", "tester", "reader", "owner"] {
            roles.insert(r.to_owned(), Abilities::defaults(r));
        }
        for (r,share_files,publish_templates,process_tests) in sqlx::query_as::<_,(String,bool,bool,bool)>("SELECT role,share_files,publish_templates,process_tests FROM flow_team_policy WHERE space=$1")
          .bind(&sid).fetch_all(&mut *tx).await?{
            roles.insert(r,Abilities{share_files,publish_templates,process_tests});
        }
        view["abilities"] = json!(
            roles
                .get(&a.role)
                .copied()
                .unwrap_or(Abilities::defaults("reader"))
        );
        if self.human() {
            view["members"] = json!(members);
            view["groups"] = json!(groups);
            view["roles"] = json!(roles);
        } else {
            view["members"] = json!([]);
            view["groups"] = json!([]);
            view["roles"] = json!({});
        }
        view["images"] = self.team_images(&mut tx, &a).await?;
        if a.member() {
            view["templates"] = self.project_templates(&mut tx, &a).await?;
            view["usage"] = self.impact(&mut tx).await?;
            let requests:Vec<String>=sqlx::query_scalar("SELECT json_build_object('id',id,'actor',actor,'purpose',purpose,'object',object,'phase',phase,'created',created)::text FROM flow_team_requests WHERE space=$1 AND (actor=$2 OR $3=1) ORDER BY (phase='pending') DESC,created DESC")
             .bind(&sid).bind(self.actor.to_string()).bind(i32::from(a.manage())).fetch_all(&mut *tx).await?;
            view["requests"] = json!(
                requests
                    .iter()
                    .map(|r| decode::<Value>(r))
                    .collect::<R<Vec<_>>>()?
            );
        }
        tx.commit().await?;
        Ok(view)
    }
    pub(in crate::plane::development::workflow) async fn abilities(&self) -> R<Abilities> {
        if self.actor == self.space {
            return Ok(Abilities::defaults("owner"));
        }
        let mut tx = writer(self.db()).await?;
        let a = self.access(&mut tx, false).await?;
        if !a.active() || !a.member() {
            return Err(denied());
        }
        let row:Option<(bool,bool,bool)>=sqlx::query_as("SELECT share_files,publish_templates,process_tests FROM flow_team_policy WHERE space=$1 AND role=$2")
            .bind(self.space.to_string()).bind(&a.role).fetch_optional(&mut *tx).await?;
        Ok(row.map_or_else(
            || Abilities::defaults(&a.role),
            |(share_files, publish_templates, process_tests)| Abilities {
                share_files,
                publish_templates,
                process_tests,
            },
        ))
    }
    async fn change_team(&self, key: &str, input: Revision) -> R<Value> {
        use Change::*;
        let leave = matches!(input.change, Leave);
        self.rights(!leave, false)?;
        if !self.human() && !matches!(input.change, Claim { .. } | Assign { .. } | Request { .. }) {
            return Err(denied());
        }
        let action = serde_json::to_value(&input.change).map_err(|_| invalid())?["action"]
            .as_str()
            .ok_or_else(internal)?
            .to_owned();
        let id = self.claim(key, &input).await?;
        let mut tx = writer(self.db()).await?;
        let mut a =
            if self.space == self.actor && matches!(input.change, Share { .. } | Revoke { .. }) {
                let revision: i64 = sqlx::query_scalar(
                    "SELECT revision FROM flow_spaces WHERE id=$1 AND owner=$1 FOR UPDATE",
                )
                .bind(self.space.to_string())
                .fetch_one(&mut *tx)
                .await?;
                Access {
                    role: "owner".into(),
                    state: "active".into(),
                    revision,
                    title: String::new(),
                    owner: self.actor,
                    quota: None,
                    external: true,
                    platform: self.platform(),
                }
            } else {
                self.access(&mut tx, true).await?
            };
        let sid = self.space.to_string();
        let last:Option<String>=sqlx::query_scalar("SELECT receipt FROM flow_actions WHERE actor=$1 AND space=$2 AND request_key=$3 FOR UPDATE")
            .bind(self.actor.to_string()).bind(&sid).bind(key).fetch_one(&mut *tx).await?;
        if let Some(last) = last {
            return decode(&last);
        }
        if a.revision != input.revision {
            return Err(busy());
        }
        if !a.active() && !matches!(input.change, Restore | Trash { .. } | Leave) {
            return Err(busy());
        }
        // Hold distribution locks in deterministic order until commit.
        // Retirement and publication take the same per-version lock.
        let mut _distribution = Vec::new();
        if let LinkImages {
            images,
            confirmed_clean_sha256,
            ..
        } = &input.change
        {
            if !a.platform {
                return Err(denied());
            }
            let checked: BTreeSet<_> = images.iter().map(|v| v.sha256.clone()).collect();
            if &checked != confirmed_clean_sha256 {
                return Err(denied());
            }
            let registry = self.hub.qemu.as_ref().ok_or_else(offline)?;
            for image in images.iter().map(|v| v.id).collect::<BTreeSet<_>>() {
                _distribution.push(registry.distribution_lock(image).map_err(vm::fault)?);
            }
            for v in images {
                crate::plane::vm_images::reviewed(
                    &v.sha256,
                    confirmed_clean_sha256.get(&v.sha256).map(String::as_str),
                )
                .map_err(vm::fault)?;
            }
        }
        let mut value = match input.change {
            LinkImages {
                images, ceiling, ..
            } if a.platform => self.link_images(&mut tx, &images, ceiling).await?,
            ImageDefaults {
                image,
                cpu_millis,
                memory_mib,
            } if a.member() => {
                self.set_defaults(&mut tx, image, cpu_millis, memory_mib)
                    .await?
            }
            UnlinkImage { image } if a.platform => self.unlink_image(&mut tx, image).await?,
            Authorize { images, patches } => {
                self.authorize_images(&mut tx, &a, &images, &patches)
                    .await?
            }
            Retention { days } if a.platform && (1..=3650).contains(&days) => {
                sqlx::query("INSERT INTO meta(key,value) VALUES('team-retention-days.v1',$1) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind(days.to_string()).execute(&mut *tx).await?;
                json!({"days":days})
            }
            _ if !a.member() => return Err(denied()),
            Archive { impact } if a.owner() => {
                self.transition(&mut tx, "archived", &impact).await?
            }
            Trash { impact } if a.owner() => self.transition(&mut tx, "trashed", &impact).await?,
            Restore if a.owner() => self.restore_space(&mut tx, &a).await?,
            Detach { workspace } if a.active() => self.detach_workspace(&mut tx, workspace).await?,
            Leave if !a.owner() => self.remove_member(&mut tx, self.actor).await?,
            Rename { name } if a.manage() && required_name(&name) => {
                let old = a.title.clone();
                sqlx::query("UPDATE flow_spaces SET title=$2 WHERE id=$1")
                    .bind(&sid)
                    .bind(name.clone())
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| busy())?;
                json!({"name":name,"previous":old})
            }
            UpdatePolicy {
                run_quota,
                external_sharing,
            } if a.owner() && run_quota.is_none_or(|v| v >= 0) => {
                sqlx::query("UPDATE flow_spaces SET run_quota=$2,external_sharing=$3 WHERE id=$1")
                    .bind(&sid)
                    .bind(run_quota)
                    .bind(external_sharing)
                    .execute(&mut *tx)
                    .await?;
                if !external_sharing {
                    self.restrict_external(&mut tx).await?;
                }
                json!({"run_quota":run_quota,"external_sharing":external_sharing})
            }
            Transfer { member } if a.owner() => self.transfer_owner(&mut tx, &a, member).await?,
            Member { member, role } if a.manage() => {
                self.edit_member(&mut tx, &a, member, role).await?
            }
            Group {
                group,
                label,
                members,
            } if a.manage() => {
                self.edit_group(
                    &mut tx,
                    group.unwrap_or(id),
                    group.is_some(),
                    label,
                    members,
                )
                .await?
            }
            RemoveGroup { group } if a.manage() => self.remove_group(&mut tx, group).await?,
            RolePolicy { role, rights } if a.owner() && role != MemberRole::Reader => {
                sqlx::query("INSERT INTO flow_team_policy(space,role,share_files,publish_templates,process_tests) VALUES($1,$2,$3,$4,$5) ON CONFLICT(space,role) DO UPDATE SET share_files=excluded.share_files,publish_templates=excluded.publish_templates,process_tests=excluded.process_tests")
                    .bind(&sid).bind(role.name()).bind(rights.share_files).bind(rights.publish_templates).bind(rights.process_tests).execute(&mut *tx).await?;
                json!({"role":role,"rights":rights})
            }
            Template {
                template,
                expected_version,
                title,
                definition,
                publish,
            } => {
                self.save_template(
                    &mut tx,
                    &a,
                    templates::Draft {
                        id: template.unwrap_or(id),
                        version: expected_version,
                        title,
                        spec: *definition,
                        publish,
                    },
                )
                .await?
            }
            ReviewTemplate {
                template,
                version,
                approve,
            } if a.manage() => {
                self.review_template(&mut tx, template, version, approve)
                    .await?
            }
            RetireTemplate { template } if a.manage() => {
                self.retire_template(&mut tx, template).await?
            }
            Request { purpose, object } => {
                self.request_access(&mut tx, id, purpose, object).await?
            }
            ResolveRequest { request, approve } if a.manage() => {
                self.decide_access(&mut tx, &a, request, approve).await?
            }
            Assign {
                run,
                assignee,
                expected_revision,
            } => {
                self.assign(&mut tx, &a, run, assignee, expected_revision, false)
                    .await?
            }
            Claim {
                run,
                expected_revision,
            } => {
                self.assign(&mut tx, &a, run, self.actor, expected_revision, true)
                    .await?
            }
            Share {
                kind,
                object,
                version,
                recipient,
                hours,
            } => {
                self.share_asset(
                    &mut tx,
                    &a,
                    sharing::Offer {
                        id,
                        kind,
                        object,
                        version,
                        recipient,
                        hours,
                    },
                )
                .await?
            }
            Revoke { share } => self.revoke_asset(&mut tx, &a, share).await?,
            _ => return Err(denied()),
        };
        a.revision = sqlx::query_scalar(
            "UPDATE flow_spaces SET revision=revision+1 WHERE id=$1 RETURNING revision",
        )
        .bind(&sid)
        .fetch_one(&mut *tx)
        .await?;
        value["revision"] = json!(a.revision);
        value["space"] = json!(self.space);
        sqlx::query("INSERT INTO flow_events(id,space,actor,at_ms,action,target,detail) VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(id.to_string()).bind(&sid).bind(self.actor.to_string()).bind(now()).bind(format!("team_{action}")).bind(id.to_string()).bind(format!("revision {}",a.revision)).execute(&mut *tx).await?;
        sqlx::query(
            "UPDATE flow_actions SET receipt=$1 WHERE actor=$2 AND space=$3 AND request_key=$4",
        )
        .bind(encode(&value)?)
        .bind(self.actor.to_string())
        .bind(&sid)
        .bind(key)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(value)
    }
}
