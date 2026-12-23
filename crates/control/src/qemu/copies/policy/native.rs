//! Reserve RAM-sized state before QMP starts writing to the node. This
//! receipt contains no VM data. Only QEMU's own table is a restore source.
use super::*;
use crate::qemu::desktop::{Phase, Target, View};
use std::collections::BTreeSet;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Charge {
    actor: Uuid,
    image: Uuid,
    vmi: Uuid,
    memory_mib: u64,
    ids: BTreeSet<Uuid>,
}
type Book = BTreeMap<Uuid, Charge>;

impl Charge {
    fn apply(&self, usage: &mut Use) {
        usage.snapshots = usage.snapshots.saturating_add(self.ids.len() as u64);
        usage.disk_mib = usage.disk_mib.saturating_add(self.mib());
    }
    fn mib(&self) -> u64 {
        self.memory_mib.saturating_mul(self.ids.len() as u64)
    }
}

fn check_caps(
    usage: &Ledger,
    policy: &goldenhoop_protocol::capacity::Policy,
    actor: Uuid,
    image: Uuid,
    cost: u64,
) -> Result<()> {
    let check = |scope: &str, caps: &Caps, used: &Use| {
        use goldenhoop_store::capacity::check;
        check(scope, caps, Metric::Snapshots, used.snapshots, 1)?;
        check(scope, caps, Metric::DiskMib, used.disk_mib, cost)
    };
    check("global", &policy.global, &usage.global)?;
    if let Some(caps) = policy.users.get(&actor) {
        check(
            "user",
            caps,
            usage.users.get(&actor).unwrap_or(&Use::default()),
        )?
    }
    let key = environment(image);
    if let Some(caps) = policy.templates.get(&key) {
        check(
            "template",
            caps,
            usage.templates.get(&key).unwrap_or(&Use::default()),
        )?
    }
    Ok(())
}

impl Registry {
    /// A reservation includes an unconfirmed save. It is never proof that a
    /// point can be restored. The caller must authorize this exact instance.
    pub fn native_reservation(&self, sandbox: Uuid, actor: Uuid) -> Result<(usize, u64)> {
        Ok(self
            .charges()?
            .get(&sandbox)
            .filter(|c| c.actor == actor)
            .map_or((0, 0), |c| (c.ids.len(), c.mib())))
    }
    fn charges(&self) -> Result<Book> {
        let path = self.root().join("native-points.json");
        if path.try_exists().map_err(io)? {
            read(&path)
        } else {
            Ok(Book::new())
        }
    }
    fn write_charges(&self, book: &Book) -> Result<()> {
        atomic(&self.root().join("native-points.json"), book)
    }
    pub(super) fn reserved_memory(&self) -> Result<u64> {
        let native = self
            .charges()?
            .values()
            .fold(0u64, |n, v| n.saturating_add(v.mib()));
        Ok(self
            .retained_layers()?
            .iter()
            .fold(native, |n, d| n.saturating_add(d.ram_mib)))
    }
    pub(super) fn include_native(&self, l: &mut Ledger) -> Result<()> {
        for v in self.charges()?.values() {
            v.apply(&mut l.global);
            v.apply(l.users.entry(v.actor).or_default());
            v.apply(l.templates.entry(environment(v.image)).or_default());
        }
        Ok(())
    }
    /// Reserve one full memory image. A lost response keeps its reservation
    /// until a verified terminal inventory or confirmed launcher removal.
    pub fn reserve_native(
        &self,
        t: &Target,
        actor: Uuid,
        image: Uuid,
        memory_mib: u64,
        id: Uuid,
    ) -> Result<()> {
        let _guard = lock(&self.root().join("registry.lock"))?;
        self.match_desktop(t)?;
        let mut book = self.charges()?;
        let used = self.reserved_memory()?;
        let entry = book.entry(t.sandbox).or_insert_with(|| Charge {
            actor,
            image,
            memory_mib,
            vmi: t.vmi,
            ids: BTreeSet::new(),
        });
        if entry.vmi != t.vmi
            || entry.actor != actor
            || entry.image != image
            || entry.memory_mib != memory_mib
            || memory_mib == 0
        {
            return Err(conflict("Native snapshot identity changed"));
        }
        if !entry.ids.insert(id) {
            return Ok(());
        }
        if self
            .cluster
            .config
            .desktop
            .as_ref()
            .is_none_or(|n| used.saturating_add(memory_mib) > n.budget)
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Native snapshot storage budget reached",
            ));
        }
        let b = self.plan()?;
        b.require_fresh()?;
        check_caps(
            &self.ledger()?,
            &b.document.policy,
            actor,
            image,
            memory_mib,
        )?;
        self.write_charges(&book)
    }
    /// Do not release reservations for a busy, moved or unverifiable guest.
    pub fn reconcile_native(&self, t: &Target, view: &View) -> Result<()> {
        if !view.native || view.job.is_some_and(|j| j.phase == Phase::Pending) {
            return Ok(());
        }
        let _guard = lock(&self.root().join("registry.lock"))?;
        self.match_desktop(t)?;
        let mut book = self.charges()?;
        let Some(v) = book.get_mut(&t.sandbox) else {
            return if view.points.is_empty() {
                Ok(())
            } else {
                Err(conflict("Native snapshot has no reservation"))
            };
        };
        let ids = view.points.iter().map(|p| p.id).collect::<BTreeSet<_>>();
        if v.vmi != t.vmi || !ids.is_subset(&v.ids) {
            return Err(conflict("Native snapshot table changed"));
        }
        if v.ids == ids {
            return Ok(());
        }
        if ids.is_empty() {
            book.remove(&t.sandbox);
        } else {
            v.ids = ids
        }
        self.write_charges(&book)
    }
    pub(in crate::qemu) fn clear_native(&self, sandbox: Uuid) -> Result<()> {
        if !self
            .root()
            .join("native-points.json")
            .try_exists()
            .map_err(io)?
        {
            return Ok(());
        }
        let _guard = lock(&self.root().join("registry.lock"))?;
        let mut book = self.charges()?;
        if book.remove(&sandbox).is_some() {
            self.write_charges(&book)?
        }
        Ok(())
    }
}
