//! Kubernetes reservation submission and original placement reconciliation.
use kube::{Config, api::PostParams};

use super::*;
use super::{release::release_original_pod, request::ReservationUpdate};

#[derive(Clone, Debug)]
pub struct NodeVmProgress {
    pub reservation: NodeVmReservation,
    pub boot: Option<NodeVmRecord>,
}

/// The reader and writer are separately scoped Kubernetes identities.
/// The writer must exclusively own reservation creates in this namespace.
pub struct NodeVmController {
    journal: NodeVmJournal,
    reader: Client,
    writer: Client,
    scope: NodeVmScope,
    pub(super) scope_digest: String,
}

impl NodeVmController {
    pub fn new(
        journal: NodeVmJournal,
        mut reader: Config,
        mut writer: Config,
        scope: NodeVmScope,
    ) -> Result<Self, NodeVmWorkerError> {
        if journal.installation() != scope.installation
            || !nonnil(scope.namespace_uid)
            || !dns_name(&scope.namespace)
        {
            return Err(NodeVmWorkerError::Intent);
        }
        let mut digest = Sha256::new();
        digest.update(b"goldenhoop.kubernetes-firecracker.reservation.v1\0");
        digest.update(serde_json::to_vec(&scope).map_err(|_| NodeVmWorkerError::Intent)?);
        let scope_digest = format!("{:x}", digest.finalize());
        crate::reservation::configure_kube_tls();
        reader.default_retry = false;
        writer.default_retry = false;
        let reader = Client::try_from(reader).map_err(NodeVmPlacementError::from)?;
        let writer = Client::try_from(writer).map_err(NodeVmPlacementError::from)?;
        Ok(Self {
            journal,
            reader,
            writer,
            scope,
            scope_digest,
        })
    }

    pub async fn prepare(
        &self,
        request: &NodeVmLaunchRequest,
    ) -> Result<NodeVmReservation, NodeVmWorkerError> {
        self.journal
            .prepare_reservation(&self.scope_digest, request)
            .await
    }

    pub async fn request_stop(
        &self,
        sandbox: Uuid,
    ) -> Result<NodeVmReservation, NodeVmWorkerError> {
        self.journal
            .update_reservation(&self.scope_digest, sandbox, ReservationUpdate::Stop)
            .await
    }

    pub async fn reservation(&self, sandbox: Uuid) -> Result<NodeVmReservation, NodeVmWorkerError> {
        self.journal
            .read_reservation(&self.scope_digest, sandbox)
            .await
    }

    #[cfg(feature = "runtime")]
    pub(crate) async fn fence_unopened(
        &self,
        sandbox: Uuid,
    ) -> Result<Option<NodeVmReservation>, NodeVmWorkerError> {
        self.journal
            .fence_reservation_creation(&self.scope_digest, sandbox)
            .await
    }

    #[cfg(feature = "runtime")]
    pub(crate) async fn active(
        &self,
        generation: u64,
        expired_only: bool,
    ) -> Result<Vec<NodeVmReservation>, NodeVmWorkerError> {
        self.journal
            .active_reservations(&self.scope_digest, generation, expired_only)
            .await
    }

    /// Drive one observation or the single authorized Kubernetes POST. A
    /// submitted name that cannot yet be observed stays uncertain; neither
    /// its TTL nor a new controller session can grant another POST.
    pub async fn reconcile(&self, sandbox: Uuid) -> Result<NodeVmProgress, NodeVmWorkerError> {
        let mut row = self.reservation(sandbox).await?;
        if !row.stop_requested && row.intent.expires_at <= Utc::now() {
            row = self.request_stop(sandbox).await?;
        }
        match row.phase {
            NodeVmReservationPhase::Prepared => {
                self.namespace(true).await?;
                let expected = self.scope.reservation_pod(&row.intent)?;
                if self
                    .journal
                    .claim_reservation(&self.scope_digest, sandbox)
                    .await?
                {
                    let pod =
                        kube_wait(self.writer().create(&PostParams::default(), &expected)).await?;
                    row = self.record(&row, &pod, &expected).await?;
                } else {
                    row = self.reservation(sandbox).await?;
                }
            }
            NodeVmReservationPhase::Submitting => {
                self.namespace(false).await?;
                let name = reservation_name(row.intent.submission);
                if let Some(pod) = kube_wait(self.reader().get_opt(&name)).await? {
                    row = self
                        .record(&row, &pod, &self.scope.reservation_shape(&row.intent)?)
                        .await?;
                }
            }
            _ => {}
        }

        if !matches!(
            row.phase,
            NodeVmReservationPhase::Recorded | NodeVmReservationPhase::Released
        ) {
            return Ok(NodeVmProgress {
                reservation: row,
                boot: None,
            });
        }
        let mut boot = self.original_boot(&row).await?;
        if row.phase != NodeVmReservationPhase::Recorded {
            return Ok(NodeVmProgress {
                reservation: row,
                boot,
            });
        }
        let pod_uid = row.pod_uid.ok_or(NodeVmWorkerError::Conflict)?;
        if row.stop_requested {
            // The stop and the first boot insertion are serialized by the
            // same reservation row. No native boot can now appear if absent.
            if boot.is_none()
                || boot
                    .as_ref()
                    .is_some_and(|vm| vm.phase == NodeVmPhase::Closed)
            {
                let absent =
                    release_original_pod(&self.writer, &self.scope, row.intent.submission, pod_uid)
                        .await?;
                if absent {
                    row = self
                        .journal
                        .update_reservation(&self.scope_digest, sandbox, ReservationUpdate::Release)
                        .await?;
                }
            }
        } else if boot.is_none()
            && let Some(placement) = tokio::time::timeout(
                KUBERNETES_BUDGET,
                self.scope.observe(&self.reader, &row.intent, pod_uid),
            )
            .await
            .map_err(|_| NodeVmWorkerError::Unconfirmed)??
        {
            boot = Some(
                self.journal
                    .bind_reservation(&self.scope_digest, sandbox, placement)
                    .await?,
            );
        }
        Ok(NodeVmProgress {
            reservation: row,
            boot,
        })
    }

    async fn original_boot(
        &self,
        row: &NodeVmReservation,
    ) -> Result<Option<NodeVmRecord>, NodeVmWorkerError> {
        match self.journal.read(row.intent.sandbox).await {
            Ok(boot)
                if boot.boot.intent == row.intent
                    && Some(boot.boot.placement.pod_uid) == row.pod_uid
                    && boot.boot.placement.namespace_uid == self.scope.namespace_uid =>
            {
                Ok(Some(boot))
            }
            Ok(_) => Err(NodeVmWorkerError::Conflict),
            Err(NodeVmWorkerError::Missing) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn record(
        &self,
        row: &NodeVmReservation,
        observed: &Pod,
        expected: &Pod,
    ) -> Result<NodeVmReservation, NodeVmWorkerError> {
        let uid = reservation_uid(observed, expected)?;
        self.journal
            .update_reservation(
                &self.scope_digest,
                row.intent.sandbox,
                ReservationUpdate::Record(uid),
            )
            .await
    }

    async fn namespace(&self, require_live: bool) -> Result<(), NodeVmWorkerError> {
        let namespaces = Api::<Namespace>::all(self.reader.clone());
        let original = kube_wait(namespaces.get(&self.scope.namespace)).await?;
        if object_uid(original.metadata.uid.as_deref()) != Some(self.scope.namespace_uid)
            || require_live && original.metadata.deletion_timestamp.is_some()
        {
            return Err(NodeVmWorkerError::Ownership);
        }
        Ok(())
    }

    fn writer(&self) -> Api<Pod> {
        Api::namespaced(self.writer.clone(), &self.scope.namespace)
    }

    fn reader(&self) -> Api<Pod> {
        Api::namespaced(self.reader.clone(), &self.scope.namespace)
    }
}

async fn kube_wait<T>(
    operation: impl std::future::Future<Output = Result<T, kube::Error>>,
) -> Result<T, NodeVmWorkerError> {
    Ok(tokio::time::timeout(KUBERNETES_BUDGET, operation)
        .await
        .map_err(|_| NodeVmWorkerError::Unconfirmed)?
        .map_err(NodeVmPlacementError::from)?)
}
