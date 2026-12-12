use super::*;
mod actions;
mod create;
mod handle;
pub use handle::{Browser, Desktop};

/// Optional automatic policies for a new workspace. Retention permanently
/// removes a hibernated checkpoint after the requested time. Both default off.
#[derive(Clone, Copy, Debug, Default)]
pub struct DesktopOptions {
    pub size: DesktopSize,
    pub idle_seconds: Option<u32>,
    pub retention_seconds: Option<u32>,
}

/// Display size selected when starting the guest X server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DesktopSize {
    #[default]
    X1024x768,
    X1280x720,
    X1600x900,
}

impl DesktopSize {
    fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::X1024x768 => &["serve"],
            Self::X1280x720 => &["serve", "--size", "1280x720"],
            Self::X1600x900 => &["serve", "--size", "1600x900"],
        }
    }
}

/// A single-use browser link for this desktop generation. Pass it directly to
/// your browser; the fragment contains a short-lived secret. Debug omits the URL.
pub struct DesktopViewerLink(Url);

impl DesktopViewerLink {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for DesktopViewerLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DesktopViewerLink([redacted])")
    }
}

impl Client {
    /// Page through enrolled desktop anchors. Requires installation-wide read access.
    pub async fn desktops(&self, after: Option<Uuid>) -> Result<DesktopPage> {
        let mut path = String::from("v1/workspaces");
        if let Some(cursor) = after {
            path.push_str(&format!("?after={cursor}"));
        }
        self.get(&path).await
    }

    /// Verify that `desktop` is still current and request a fresh one-time link.
    /// Requires Read and Execute for the workspace and its active sandbox. The
    /// viewer URL is always built from this client's endpoint and path prefix.
    /// A successful request issues a ticket; it does not connect to the guest.
    pub async fn desktop_viewer_link(
        &self,
        desktop: &WorkspaceDesktop,
    ) -> Result<DesktopViewerLink> {
        if desktop.sandbox_id.is_nil()
            || self.workspace_desktop(desktop.workspace_id).await? != *desktop
        {
            return Err(Error::Protocol("desktop binding is no longer current"));
        }
        let path = format!(
            "v1/workspaces/{}/desktop/{}",
            desktop.workspace_id, desktop.generation
        );
        // Tickets are not idempotent. A lost reply is left to expire, never replayed automatically.
        let response = self
            .send(Method::POST, &format!("{path}/tickets"), None, None)
            .await?;
        let ticket: DesktopTicket = serde_json::from_slice(&Self::body(response, 1024).await?)
            .map_err(|_| Error::Protocol("invalid desktop ticket response"))?;
        let secret = ticket.ticket.as_bytes();
        if secret.len() != 64
            || !secret
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            || self.0.authorization.as_bytes().strip_prefix(b"Bearer ") == Some(secret)
        {
            return Err(Error::Protocol("invalid desktop ticket"));
        }
        let mut url = self.url(&format!("{path}/viewer"))?;
        url.set_fragment(Some(&format!("ticket={}", ticket.ticket)));
        Ok(DesktopViewerLink(url))
    }
}

impl Client {
    /// Read the durable state even when the workspace has no running sandbox.
    pub async fn workspace_desktop_state(
        &self,
        workspace_id: Uuid,
    ) -> Result<DesktopLifecycleState> {
        self.desktop_lifecycle(workspace_id, None).await
    }

    /// Request a memory-and-disk snapshot and collection of the original VM after capture.
    /// Poll [`Self::workspace_desktop_state`] until Hibernated. After a lost response,
    /// retry this generation. A successful request does not mean the VM is already off.
    pub async fn hibernate_workspace(
        &self,
        workspace_id: Uuid,
        generation: std::num::NonZeroU64,
    ) -> Result<DesktopLifecycleState> {
        self.desktop_lifecycle(workspace_id, Some(("hibernate", generation)))
            .await
    }

    /// Restore this generation to its one durable new sandbox. Requires an installation-wide
    /// Write grant. On Active, re-read the desktop binding before requesting a viewer link.
    pub async fn resume_workspace(
        &self,
        workspace_id: Uuid,
        generation: std::num::NonZeroU64,
    ) -> Result<DesktopLifecycleState> {
        self.desktop_lifecycle(workspace_id, Some(("resume", generation)))
            .await
    }

    /// Permanently discard a fully hibernated workspace without restarting it.
    /// Poll until Discarded to confirm its retained checkpoint was collected.
    pub async fn discard_workspace(
        &self,
        workspace_id: Uuid,
        generation: std::num::NonZeroU64,
    ) -> Result<DesktopLifecycleState> {
        let result = self
            .desktop_lifecycle(workspace_id, Some(("discard", generation)))
            .await?;
        if !matches!(
            result.phase,
            DesktopPhase::Discarding | DesktopPhase::Discarded
        ) {
            return Err(Error::Protocol("invalid discard acknowledgement"));
        }
        Ok(result)
    }

    async fn desktop_lifecycle(
        &self,
        workspace_id: Uuid,
        action: Option<(&str, std::num::NonZeroU64)>,
    ) -> Result<DesktopLifecycleState> {
        if workspace_id.is_nil() {
            return Err(Error::Protocol("workspace ID is nil"));
        }
        let s: DesktopLifecycleState = if let Some((op, g)) = action {
            let path = format!("v1/workspaces/{workspace_id}/desktop/{g}/{op}");
            Self::json(self.send(Method::POST, &path, None, None).await?).await?
        } else {
            self.get(&format!("v1/workspaces/{workspace_id}/desktop-state"))
                .await?
        };
        if s.workspace_id != workspace_id
            || s.sandbox_id.is_nil()
            || (s.generation.get() == 1) != (s.sandbox_id == workspace_id)
            || action.is_some_and(|(op, g)| {
                s.generation != g
                    && !(op == "resume" && g.get().checked_add(1) == Some(s.generation.get()))
            })
        {
            return Err(Error::Protocol(
                "desktop lifecycle identity or generation mismatch",
            ));
        }
        Ok(s)
    }
}
