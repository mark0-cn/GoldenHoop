//! The image catalogue and the member editor share the same rows. Patches
//! preserve mixed values; all subjects and all digests are checked before commit.
use super::*;
use goldenhoop_protocol::{
    qemu,
    workflow::team::{GrantPatch, ImageVersion},
};

struct ChangeBits {
    mask: u8,
    on: u8,
}
impl ChangeBits {
    fn from_patch(p: &GrantPatch) -> Self {
        let mut mask = 0;
        let mut on = 0;
        for (v, k) in [
            (p.use_image, USE),
            (p.snapshot, SNAPSHOT),
            (p.maintain, MAINTAIN),
            (p.delegate, DELEGATE),
        ] {
            if let Some(value) = v {
                mask |= k;
                if value {
                    on |= k
                }
            }
        }
        if p.snapshot == Some(true) {
            mask |= USE;
            on |= USE
        }
        if p.use_image == Some(false) {
            mask |= SNAPSHOT;
            on &= !(USE | SNAPSHOT)
        }
        Self { mask, on }
    }
}
impl Context<'_> {
    fn approved(&self, v: &ImageVersion) -> R<qemu::Image> {
        let image = self
            .hub
            .qemu
            .as_ref()
            .ok_or_else(offline)?
            .version_info(&qemu::environment(v.id))
            .map_err(vm::fault)?;
        if image.id != v.id
            || image.sha256.as_deref() != Some(v.sha256.as_str())
            || !image.selectable(true)
            || !image.admin_only
            || image.spec.managed
            || image.spec.os != qemu::Guest::Windows
        {
            return Err(busy());
        }
        Ok(image)
    }

    pub(super) async fn team_images(&self, tx: &mut Tx<'_>, a: &Access) -> R<Value> {
        let sid = self.space.to_string();
        let mut grants: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let privileges = goldenhoop_store::team::image_actions(tx, self.space, self.actor, None)
            .await
            .map_err(vm::fault)?;
        if self.human()
            && (a.owner() || a.platform || privileges.values().any(|p| p.delegable != 0))
        {
            for p in sqlx::query("SELECT image,subject,allowed,denied,expires FROM flow_image_permissions WHERE space=$1 ORDER BY image,subject")
                .bind(&sid).fetch_all(&mut **tx).await?{
                grants.entry(p.try_get("image")?).or_default().push(json!({"subject":p.try_get::<String,_>("subject")?,"allowed":p.try_get::<i64,_>("allowed")?,
                    "denied":p.try_get::<i64,_>("denied")?,"expires":p.try_get::<Option<i64>,_>("expires")?}));
            }
        }
        let mut items = Vec::new();
        for row in sqlx::query("SELECT image,label,version,sha,ceiling,boot_defaults FROM flow_images WHERE space=$1 ORDER BY label,version,image")
            .bind(&sid).fetch_all(&mut **tx).await?{
            let id=uuid(row.try_get("image")?)?;
            let sha:String=row.try_get("sha")?;
            let ceiling:i64=row.try_get("ceiling")?;
            let version=ImageVersion{id,sha256:sha.clone()};
            let ready=self.approved(&version).ok();
            let permission=privileges.get(&(id,sha.clone())).copied().unwrap_or_default();
            let mask=permission.current;
            let grantable=if !a.active()||!self.human(){0}else if a.platform||a.owner(){ceiling as u8}else{permission.delegable};
            let mut value=json!({"id":id,"title":row.try_get::<String,_>("label")?,"version":row.try_get::<Option<String>,_>("version")?,
                "bytes":ready.as_ref().and_then(|v|v.virtual_bytes),"available":ready.is_some(),"rights":mask,"grantable":grantable,"ceiling":ceiling});
            value["boot_defaults"]=json!(row.try_get::<Option<String>,_>("boot_defaults")?.map(|s|decode::<goldenhoop_control::qemu::BootDefaults>(&s)).transpose()?);
            if grantable!=0{
                value["sha256"]=json!(sha);
                value["grants"]=json!(grants.remove(&id.to_string()).unwrap_or_default());
            }
            items.push(value);
        }
        Ok(json!(items))
    }

    pub(super) async fn set_defaults(
        &self,
        tx: &mut Tx<'_>,
        image: Uuid,
        cpu: Option<u32>,
        memory: Option<u64>,
    ) -> R<Value> {
        let scope = self.space.to_string();
        let sha: String =
            sqlx::query_scalar("SELECT sha FROM flow_images WHERE space=$1 AND image=$2")
                .bind(&scope)
                .bind(image.to_string())
                .fetch_optional(&mut **tx)
                .await?
                .ok_or_else(gone)?;
        if goldenhoop_store::team::image_rights(tx, self.space, self.actor, image, &sha)
            .await
            .map_err(vm::fault)?
            & MAINTAIN
            == 0
        {
            return Err(denied());
        }
        self.approved(&ImageVersion {
            id: image,
            sha256: sha,
        })?;
        let defaults = match (cpu, memory) {
            (Some(cpu_millis), Some(memory_mib)) => {
                let next = goldenhoop_control::qemu::BootDefaults {
                    cpu_millis,
                    memory_mib,
                };
                next.validate().map_err(vm::fault)?;
                Some(encode(&next)?)
            }
            (None, None) => None,
            _ => return Err(invalid()),
        };
        sqlx::query("UPDATE flow_images SET boot_defaults=$3 WHERE space=$1 AND image=$2")
            .bind(&scope)
            .bind(image.to_string())
            .bind(defaults)
            .execute(&mut **tx)
            .await?;
        Ok(json!({"image":image,"cpu_millis":cpu,"memory_mib":memory}))
    }

    pub(super) async fn link_images(
        &self,
        tx: &mut Tx<'_>,
        versions: &[ImageVersion],
        ceiling: u8,
    ) -> R<Value> {
        if !self.platform()
            || versions.is_empty()
            || ceiling & USE == 0
            || !goldenhoop_store::team::valid_rights(ceiling)
        {
            return Err(invalid());
        }
        let sid = self.space.to_string();
        let mut unique = BTreeSet::new();
        for v in versions {
            if !unique.insert(v.id) {
                return Err(invalid());
            }
            let image = self.approved(v)?;
            let result=sqlx::query("INSERT INTO flow_images(space,image,sha,label,version,ceiling) VALUES($1,$2,$3,$4,$5,$6)
                ON CONFLICT(space,image) DO UPDATE SET ceiling=excluded.ceiling,version=excluded.version,label=excluded.label WHERE flow_images.sha=excluded.sha")
                .bind(&sid).bind(v.id.to_string()).bind(&v.sha256).bind(image.spec.name).bind(image.image_version)
                .bind(i64::from(ceiling)).execute(&mut **tx).await?;
            if result.rows_affected() != 1 {
                return Err(busy());
            }
            sqlx::query("UPDATE flow_image_permissions SET allowed=allowed & $3 WHERE space=$1 AND image=$2")
                .bind(&sid).bind(v.id.to_string()).bind(i64::from(ceiling)).execute(&mut **tx).await?;
        }
        Ok(json!({"linked":unique}))
    }
    pub(super) async fn unlink_image(&self, tx: &mut Tx<'_>, image: Uuid) -> R<Value> {
        let sid = self.space.to_string();
        let env = qemu::environment(image);
        let occupied:bool=sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM workspaces w LEFT JOIN sandboxes b ON b.id=w.sandbox
             WHERE w.record::jsonb ->> 'space'=$1 AND w.record::jsonb#>>'{settings,environment}'=$2 AND
              (coalesce(b.cleanup,'')<>'complete' OR w.record::jsonb#>>'{settings,temporary}' IS DISTINCT FROM 'true'))")
            .bind(&sid).bind(env).fetch_one(&mut **tx).await?;
        if occupied {
            return Err(Fault::conflict("Project image still in use"));
        }
        if sqlx::query("DELETE FROM flow_images WHERE space=$1 AND image=$2")
            .bind(&sid)
            .bind(image.to_string())
            .execute(&mut **tx)
            .await?
            .rows_affected()
            != 1
        {
            return Err(gone());
        }
        Ok(json!({"unlinked":image}))
    }
    async fn check_subject(&self, tx: &mut Tx<'_>, subject: &str) -> R<()> {
        let (kind, name) = subject.split_once(':').ok_or_else(invalid)?;
        if kind == "role" && matches!(name, "editor" | "tester" | "maintainer") {
            return Ok(());
        }
        let sql = match kind {
            "user" => {
                "SELECT subject FROM flow_members WHERE space=$1 AND subject=$2 AND role='editor'"
            }
            "group" => "SELECT id FROM flow_groups WHERE space=$1 AND id=$2",
            _ => return Err(invalid()),
        };
        let _: String = sqlx::query_scalar(sql)
            .bind(self.space.to_string())
            .bind(uuid(name)?.to_string())
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(gone)?;
        Ok(())
    }
    pub(super) async fn authorize_images(
        &self,
        tx: &mut Tx<'_>,
        a: &Access,
        images: &[ImageVersion],
        patches: &[GrantPatch],
    ) -> R<Value> {
        if images.is_empty() || patches.is_empty() {
            return Err(invalid());
        }
        let sid = self.space.to_string();
        let mut subjects = BTreeSet::new();
        for p in patches {
            if !subjects.insert(&p.subject)
                || p.expires.is_some_and(|ts| ts <= now() || p.clear_expiry)
                || p.use_image == Some(false) && p.snapshot == Some(true)
            {
                return Err(invalid());
            }
            self.check_subject(tx, &p.subject).await?;
        }
        let mut ids = BTreeSet::new();
        let mut applied = 0;
        let privileges = goldenhoop_store::team::image_actions(tx, self.space, self.actor, None)
            .await
            .map_err(vm::fault)?;
        for v in images {
            if !ids.insert(v.id) {
                return Err(invalid());
            }
            let max: i64 = sqlx::query_scalar(
                "SELECT ceiling FROM flow_images WHERE space=$1 AND image=$2 AND sha=$3",
            )
            .bind(&sid)
            .bind(v.id.to_string())
            .bind(&v.sha256)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(gone)?;
            let grant = if a.platform || a.owner() {
                max as u8
            } else {
                privileges
                    .get(&(v.id, v.sha256.clone()))
                    .map(|p| p.delegable)
                    .filter(|mask| *mask != 0)
                    .ok_or_else(denied)?
            };
            let mut verified = false;
            for p in patches {
                let change = ChangeBits::from_patch(p);
                if change.mask == 0 && p.deny.is_none() && !p.clear_expiry && p.expires.is_none() {
                    return Err(invalid());
                }
                if p.deny.is_some() && !p.subject.starts_with("user:") {
                    return Err(invalid());
                }
                if change.on & !grant != 0
                    || !a.owner()
                        && !a.platform
                        && (p.delegate.is_some()
                            || p.deny.is_some()
                            || p.expires.is_some()
                            || p.clear_expiry
                            || change.mask & !grant != 0 && p.use_image != Some(false))
                {
                    return Err(denied());
                }
                let old:Option<(i64,i64,Option<i64>)>=sqlx::query_as("SELECT allowed,denied,expires FROM flow_image_permissions WHERE space=$1 AND image=$2 AND subject=$3")
                    .bind(&sid).bind(v.id.to_string()).bind(&p.subject).fetch_optional(&mut **tx).await?;
                let (allow, deny, expires) = old.unwrap_or_default();
                if !a.owner() && !a.platform && (allow as u8 & change.mask & !grant != 0) {
                    return Err(denied());
                }
                let allow = (allow as u8 & !change.mask) | change.on;
                let deny = p
                    .deny
                    .map_or(deny as u8, |block| if block { ALL } else { 0 });
                let end = if p.clear_expiry {
                    None
                } else {
                    p.expires.or(expires)
                };
                if !goldenhoop_store::team::valid_rights(allow) || allow & !(max as u8) != 0 {
                    return Err(invalid());
                }
                if !verified
                    && (change.on != 0
                        || p.deny == Some(false)
                        || p.clear_expiry
                        || p.expires.is_some())
                {
                    self.approved(v)?;
                    verified = true;
                }
                if allow == 0 && deny == 0 {
                    sqlx::query("DELETE FROM flow_image_permissions WHERE space=$1 AND image=$2 AND subject=$3")
                        .bind(&sid).bind(v.id.to_string()).bind(&p.subject).execute(&mut **tx).await?;
                } else {
                    sqlx::query("INSERT INTO flow_image_permissions(space,image,subject,allowed,denied,expires) VALUES($1,$2,$3,$4,$5,$6)
                         ON CONFLICT(space,image,subject) DO UPDATE SET allowed=excluded.allowed,denied=excluded.denied,expires=excluded.expires")
                        .bind(&sid).bind(v.id.to_string()).bind(&p.subject).bind(i64::from(allow)).bind(i64::from(deny)).bind(end).execute(&mut **tx).await?;
                }
                applied += 1;
            }
        }
        Ok(json!({"images":ids,"subjects":subjects,"updated":applied}))
    }
}
