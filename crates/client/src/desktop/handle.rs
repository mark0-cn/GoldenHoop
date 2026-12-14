//! A generation-bound desktop session. Desktop controls must never follow a
//! stale handle onto another sandbox without an explicit resume or reconnect.
use super::*;

/// Convenience interface for interactive use. Dropping a handle keeps the workspace.
pub struct Desktop {
    client: Client,
    state: DesktopLifecycleState,
}

impl Desktop {
    /// Create a workspace and wait for enrollment. Keep the key to recover a lost reply.
    pub async fn create(client: &Client, key: &str, size: DesktopSize) -> Result<Self> {
        let state = client.create_desktop_with_size(key, size).await?;
        Ok(Self {
            client: client.clone(),
            state,
        })
    }

    /// Create with explicit idle and retention settings. Retain `key` on uncertain replies.
    pub async fn create_with_options(
        client: &Client,
        key: &str,
        options: DesktopOptions,
    ) -> Result<Self> {
        let state = client.create_desktop_with_options(key, options).await?;
        Ok(Self {
            client: client.clone(),
            state,
        })
    }

    /// Connect and wake a sleeping desktop. This never retries an input action.
    pub async fn connect_or_resume(client: &Client, id: Uuid, timeout: Duration) -> Result<Self> {
        let mut handle = Self::connect(client, id).await?;
        handle.resume(timeout).await?;
        Ok(handle)
    }

    /// Look up a workspace without starting it. Use `resume` to wake it if needed.
    pub async fn connect(client: &Client, id: Uuid) -> Result<Self> {
        let state = client.workspace_desktop_state(id).await?;
        Ok(Self {
            client: client.clone(),
            state,
        })
    }

    pub fn workspace_id(&self) -> Uuid {
        self.state.workspace_id
    }

    /// Control the current Chromium tab inside this desktop's generation.
    pub fn browser(&self) -> Browser<'_> {
        Browser(self)
    }

    async fn binding(&self) -> Result<WorkspaceDesktop> {
        let binding = self.client.workspace_desktop(self.workspace_id()).await?;
        if binding.generation != self.state.generation
            || binding.sandbox_id != self.state.sandbox_id
        {
            return Err(Error::Protocol(
                "desktop changed, reconnect before sending input",
            ));
        }
        Ok(binding)
    }

    /// Issue a fresh one-time connection ticket for this generation.
    pub async fn stream_url(&self) -> Result<DesktopViewerLink> {
        self.client
            .desktop_viewer_link(&self.binding().await?)
            .await
    }

    /// Capture the whole display in PNG format.
    pub async fn screenshot(&self) -> Result<Vec<u8>> {
        self.client
            .desktop_screenshot(&self.binding().await?, &Uuid::new_v4().to_string())
            .await
    }

    /// Capture a rectangle given its left, top, width and height.
    pub async fn screenshot_region(&self, rect: (u16, u16, u16, u16)) -> Result<Vec<u8>> {
        self.client
            .desktop_region(&self.binding().await?, rect, &Uuid::new_v4().to_string())
            .await
    }

    /// Bring a bundled guest application to the foreground.
    pub async fn launch(&self, app: &str) -> Result<()> {
        self.client
            .desktop_launch(&self.binding().await?, app, &Uuid::new_v4().to_string())
            .await
    }

    /// Enter text literally, including tabs and newlines.
    pub async fn type_text(&self, text: &str) -> Result<()> {
        self.client
            .desktop_write(&self.binding().await?, text, &Uuid::new_v4().to_string())
            .await
    }

    /// Send a key or key combination to the focused guest window.
    pub async fn press(&self, chord: &str) -> Result<()> {
        let chord = if chord == "Enter" { "Return" } else { chord };
        self.client
            .desktop_key(&self.binding().await?, chord, &Uuid::new_v4().to_string())
            .await
    }

    /// Scroll up for positive values, down for negative values.
    pub async fn scroll(&self, steps: i16) -> Result<()> {
        self.client
            .desktop_scroll(&self.binding().await?, steps, &Uuid::new_v4().to_string())
            .await
    }

    async fn pointer(&self, action: &str, point: (u16, u16), extra: &[u16]) -> Result<()> {
        let (x, y) = point;
        if x >= 1600 || y >= 900 {
            return Err(Error::Protocol("invalid pointer position"));
        }
        let numbers = [x, y]
            .iter()
            .chain(extra)
            .map(u16::to_string)
            .collect::<Vec<_>>();
        let args = std::iter::once(action)
            .chain(numbers.iter().map(String::as_str))
            .collect::<Vec<_>>();
        self.client
            .desktop_action(
                &self.binding().await?,
                &args,
                4096,
                &Uuid::new_v4().to_string(),
            )
            .await
            .map(drop)
    }

    pub async fn move_to(&self, x: u16, y: u16) -> Result<()> {
        self.pointer("move", (x, y), &[]).await
    }

    pub async fn click(&self, x: u16, y: u16) -> Result<()> {
        self.pointer("click", (x, y), &[1]).await
    }

    pub async fn double_click(&self, x: u16, y: u16) -> Result<()> {
        self.pointer("double", (x, y), &[1]).await
    }

    pub async fn drag(&self, from: (u16, u16), to: (u16, u16)) -> Result<()> {
        if to.0 >= 1600 || to.1 >= 900 {
            return Err(Error::Protocol("invalid drag destination"));
        }
        self.pointer("drag", from, &[to.0, to.1]).await
    }

    /// Wait for a checkpoint. Timeout leaves the durable request in progress.
    pub async fn hibernate(&mut self, timeout: Duration) -> Result<()> {
        self.transition(DesktopPhase::Hibernated, timeout).await
    }

    /// Wake the retained generation and bind to its one replacement.
    pub async fn resume(&mut self, timeout: Duration) -> Result<()> {
        self.transition(DesktopPhase::Active, timeout).await
    }

    /// Permanently collect a hibernated workspace's checkpoint.
    pub async fn discard(&mut self, timeout: Duration) -> Result<()> {
        self.transition(DesktopPhase::Discarded, timeout).await
    }

    async fn transition(&mut self, goal: DesktopPhase, timeout: Duration) -> Result<()> {
        use DesktopPhase::*;
        let id = self.workspace_id();
        let generation = self.state.generation;
        let run = async {
            let mut current = self.client.workspace_desktop_state(id).await?;
            let (initial, pending) = match goal {
                Active => (Hibernated, Resuming),
                Hibernated => (Active, Hibernating),
                Discarded => (Hibernated, Discarding),
                _ => return Err(Error::Protocol("invalid desktop transition")),
            };
            let waking = goal == Active && (current.phase != Active || self.state.phase != Active);
            let expected = if waking {
                generation.get().checked_add(1)
            } else {
                Some(generation.get())
            };
            if current.phase == initial && current.generation == generation {
                current = match goal {
                    Active => self.client.resume_workspace(id, generation).await?,
                    Hibernated => self.client.hibernate_workspace(id, generation).await?,
                    _ => self.client.discard_workspace(id, generation).await?,
                };
            }
            while current.phase == pending && current.generation == generation {
                tokio::time::sleep(Duration::from_millis(500)).await;
                current = self.client.workspace_desktop_state(id).await?;
            }
            if current.phase != goal
                || Some(current.generation.get()) != expected
                || waking == (current.sandbox_id == self.state.sandbox_id)
            {
                return Err(Error::Protocol("unexpected workspace phase or generation"));
            }
            self.state = current;
            Ok(())
        };
        tokio::time::timeout(timeout, run)
            .await
            .map_err(|_| Error::Timeout(id))?
    }
}

/// Guest-local CDP commands. A reconnect is required after a restore.
pub struct Browser<'a>(&'a Desktop);

impl Browser<'_> {
    async fn invoke(&self, action: serde_json::Value) -> Result<Vec<u8>> {
        let binding = self.0.binding().await?;
        self.0
            .client
            .desktop_action(
                &binding,
                &["browser", &action.to_string()],
                4 * 1024 * 1024,
                &Uuid::new_v4().to_string(),
            )
            .await
    }

    async fn action(&self, request: serde_json::Value) -> Result<serde_json::Value> {
        let bytes = self.invoke(request).await?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_| Error::Protocol("invalid Chromium response"))?;
        value
            .get("result")
            .cloned()
            .ok_or(Error::Protocol("missing Chromium result"))
    }

    /// Navigate to an HTTP(S) page and return its committed URL.
    pub async fn goto(&self, url: &str) -> Result<String> {
        let result = self
            .action(serde_json::json!({"action":"goto","url":url}))
            .await?;
        result
            .as_str()
            .map(String::from)
            .ok_or(Error::Protocol("navigation failed"))
    }

    /// Click a unique CSS match once. Do not replay an ambiguous response.
    pub async fn click(&self, selector: &str) -> Result<()> {
        self.action(serde_json::json!({"action":"click","selector":selector}))
            .await
            .map(drop)
    }

    /// Set a single editable field and emit input and change events.
    pub async fn fill(&self, selector: &str, value: &str) -> Result<()> {
        self.action(serde_json::json!({"action":"fill","selector":selector,"value":value}))
            .await
            .map(drop)
    }

    /// Read the visible text of a single CSS match.
    pub async fn text(&self, selector: &str) -> Result<String> {
        let result = self
            .action(serde_json::json!({"action":"text","selector":selector}))
            .await?;
        result
            .as_str()
            .map(String::from)
            .ok_or(Error::Protocol("missing page text"))
    }

    /// Return a bounded page summary with visible text and controls.
    pub async fn snapshot(&self) -> Result<serde_json::Value> {
        self.action(serde_json::json!({"action":"snapshot"})).await
    }

    /// Capture Chromium's viewport as a PNG.
    pub async fn screenshot(&self) -> Result<Vec<u8>> {
        let image = self
            .invoke(serde_json::json!({"action":"screenshot"}))
            .await?;
        if !image.starts_with(b"\x89PNG\r\n\x1a\n") || !image.ends_with(b"IEND\xaeB\x60\x82") {
            return Err(Error::Protocol("incomplete browser screenshot"));
        }
        Ok(image)
    }
}
