//! Optional, explicit reuse of a verified warm sandbox. The selected pool
//! (including "no pool") is durable before dispatch. A response lost during
//! claim cannot change pools or allocate a second sandbox on retry.
use super::*;
use goldenhoop_protocol::{
    Capability, CreateSandbox, NetworkPolicy, SandboxPoolClaim, SandboxPoolPage,
};

fn compatible(
    s: &Settings,
    profile: &str,
    image: &str,
    pids: u32,
    template: &CreateSandbox,
) -> bool {
    s.prefer_warm
        && s.idle_seconds == 0
        && s.retention_seconds == 0
        && template.profile == profile
        && template.image == image
        && template.network == NetworkPolicy::default()
        && template.volumes.is_empty()
        && template.child_budget.is_none()
        && template.feature_limit.is_none()
        && template.gpu_count.is_none()
        && template.resources.cpu_millis == s.cpu_millis
        && template.resources.memory_bytes == s.memory_mib << 20
        && template.resources.pids == pids
        && template.ttl_seconds <= s.ttl_seconds
        && template.metadata.keys().all(|k| {
            matches!(
                k.as_str(),
                "goldenhoop.pool.min_idle" | "goldenhoop.pool.forecast"
            )
        })
}
impl Unified {
    pub(super) async fn try_warm(&self, hub: &Hub, w: &mut Workspace) -> Result<(), Fault> {
        let member = self.dev_member()?;
        if member.direct.is_none() || w.sandbox.is_some() {
            return Ok(());
        }
        let s = &w.settings;
        let vm = if s.vm() { Some(hub.vm_image(s)?) } else { None };
        let profile = if let Some(im) = &vm {
            im.profile()
        } else if s.memory {
            "local-firecracker"
        } else {
            self.catalog_profile()
        };
        let vm_ref = vm
            .as_ref()
            .map(|im| im.reference())
            .transpose()
            .map_err(vm::fault)?;
        let image = if vm_ref.is_some() {
            vm_ref.as_ref()
        } else if s.memory || s.environment == "base" {
            member.images.get(profile)
        } else {
            member.catalog.get(&s.environment)
        }
        .ok_or_else(missing)?;
        let profiles = self
            .store()?
            .runtime_profiles()
            .await
            .map_err(|_| internal())?;
        let Some(runtime) = profiles
            .iter()
            .find(|p| p.id == profile && p.capabilities.contains(&Capability::WarmPool))
        else {
            return if w.warm_pool.is_some() {
                Err(Fault::conflict("Warm pool status unavailable"))
            } else {
                Ok(())
            };
        };
        let pids = if s.memory || s.vm() {
            256
        } else {
            runtime.max_resources.pids
        };
        if !w.warm_checked {
            let mut cursor = None::<Uuid>;
            for _ in 0..8 {
                let url = cursor.map_or_else(
                    || "/v1/sandbox-pools?limit=50".to_owned(),
                    |id| format!("/v1/sandbox-pools?limit=50&after={id}"),
                );
                let page: SandboxPoolPage = member.exchange(Method::GET, &url, None).await?;
                if let Some(pool) = page.items.iter().find(|p| {
                    p.retired_at.is_none()
                        && p.ready > 0
                        && p.spec.min_remaining_seconds >= if s.memory { 600 } else { 120 }
                        && compatible(s, profile, image, pids, &p.spec.template)
                }) {
                    w.warm_pool = Some(pool.id);
                    break;
                }
                if page.next_cursor.is_none() {
                    break;
                }
                cursor = page.next_cursor;
            }
            w.warm_checked = true;
            hub.update(w).await?;
        }
        let Some(pool) = w.warm_pool else {
            return Ok(());
        };
        let key = format!("workbench-pool-{}-{}", w.id, w.lease);
        let reply: Result<SandboxPoolClaim, _> = member
            .submit_scoped(
                Some(w),
                &format!("/v1/sandbox-pools/{pool}/claims"),
                &key,
                &json!({}),
            )
            .await;
        let result = match reply {
            Ok(claim) => claim,
            // No claim committed. Continue with a fresh sandbox of the same type.
            Err(Fault(StatusCode::TOO_MANY_REQUESTS, _)) => {
                w.warm_pool = None;
                hub.update(w).await?;
                return Ok(());
            }
            Err(other) => return Err(other),
        };
        let b = result.allocation.sandbox;
        if result.pool_id != pool
            || b.profile != profile
            || b.image != *image
            || b.resources.cpu_millis != s.cpu_millis
            || b.resources.memory_bytes != s.memory_mib << 20
            || b.resources.pids != pids
            || result.allocation.operation.resource_id != b.id
        {
            return Err(Fault::conflict(
                "Warm sandbox identity differs from the requested environment",
            ));
        }
        w.generation = w.generation.checked_add(1).ok_or_else(invalid)?;
        w.sandbox = Some(b.id);
        w.expires_at = Some(b.expires_at.to_rfc3339());
        hub.update(w).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn warm_admission_requires_the_same_image_budget_permissions_and_opt_in() {
        let mut s: Settings = serde_json::from_value(
            json!({"name":"test","environment":"python","cpu_millis":1000,"memory_mib":1024}),
        )
        .unwrap();
        let mut spec = CreateSandbox::new("kubernetes-gvisor", "pin");
        let ok =
            |s: &Settings, t: &CreateSandbox| compatible(s, "kubernetes-gvisor", "pin", 256, t);
        assert!(!ok(&s, &spec));
        s.prefer_warm = true;
        assert!(ok(&s, &spec));
        spec.resources.cpu_millis += 1;
        assert!(!ok(&s, &spec));
        spec.resources.cpu_millis -= 1;
        spec.image = "other".into();
        assert!(!ok(&s, &spec));
        spec.image = "pin".into();
        spec.metadata
            .insert("startup".into(), "out of scope".into());
        assert!(!ok(&s, &spec));
    }
}
