//! The desktop helper runs as the workload user over the ordinary command API.
//! Arguments are individual argv entries; none are evaluated by a shell.
use super::*;

const HELPER: &str = "/usr/local/bin/goldenhoop-desktop";
const FRAME_LIMIT: u64 = 4 * 1024 * 1024;

fn valid_chord(chord: &str) -> bool {
    let mut parts = chord.split('+').rev();
    let key = parts.next().unwrap_or_default();
    let symbol = key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric()
        || matches!(
            key,
            "Return"
                | "Escape"
                | "Tab"
                | "BackSpace"
                | "Delete"
                | "Insert"
                | "Home"
                | "End"
                | "Left"
                | "Right"
                | "Up"
                | "Down"
                | "Page_Up"
                | "Page_Down"
                | "space"
        )
        || matches!(
            key,
            "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8" | "F9" | "F10" | "F11" | "F12"
        );
    let mut seen = [false; 4];
    symbol
        && parts.enumerate().all(|(n, p)| {
            n < 3
                && ["ctrl", "alt", "shift", "super"]
                    .iter()
                    .position(|m| p.eq_ignore_ascii_case(m))
                    .is_some_and(|index| !std::mem::replace(&mut seen[index], true))
        })
}
fn command(args: &[&str], timeout: u64, max: u64) -> CommandSpec {
    let mut spec = CommandSpec::new(std::iter::once(HELPER).chain(args.iter().copied()));
    spec.timeout_seconds = timeout;
    spec.max_output_bytes = max;
    spec
}
fn checked_output(reply: RunOutput) -> Result<Vec<u8>> {
    if reply.execution.state != ExecutionState::Succeeded
        || reply.execution.exit_code != Some(0)
        || reply.execution.output_truncated
    {
        return Err(Error::Observation(
            reply.execution.id,
            Box::new(Error::Protocol(
                "desktop helper failed or its output was truncated",
            )),
        ));
    }
    Ok(reply.stdout)
}
fn checked_png(frame: Vec<u8>, region: Option<(u16, u16)>) -> Result<Vec<u8>> {
    if frame.len() < 45
        || frame.len() > FRAME_LIMIT as usize
        || !frame.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || !frame.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
    {
        return Err(Error::Protocol("desktop helper returned an incomplete PNG"));
    }
    let shape = (
        u32::from_be_bytes(frame[16..20].try_into().unwrap()),
        u32::from_be_bytes(frame[20..24].try_into().unwrap()),
    );
    let valid = match region {
        Some((w, h)) => shape == (w.into(), h.into()),
        None => matches!(shape, (1024, 768) | (1280, 720) | (1600, 900)),
    };
    if !valid {
        return Err(Error::Protocol("unexpected desktop screenshot dimensions"));
    }
    Ok(frame)
}
impl Client {
    /// Start the desktop service in an existing local Firecracker sandbox. Use the
    /// installation's desktop image and keep this key to retry the same start.
    /// An execution ID confirms admission only; enroll after the display is ready.
    pub async fn start_desktop_service(
        &self,
        sandbox: Uuid,
        timeout_seconds: u64,
        key: &str,
    ) -> Result<Execution> {
        self.start_sized_desktop_service(sandbox, timeout_seconds, key, DesktopSize::default())
            .await
    }

    pub(super) async fn start_sized_desktop_service(
        &self,
        sandbox: Uuid,
        timeout_seconds: u64,
        key: &str,
        size: DesktopSize,
    ) -> Result<Execution> {
        if sandbox.is_nil() || !(1..=86400).contains(&timeout_seconds) {
            return Err(Error::Protocol(
                "invalid sandbox or desktop service timeout",
            ));
        }
        let s = self.sandbox(sandbox).await?;
        if s.profile != "local-firecracker"
            || s.state != SandboxState::Running
            || s.desired_state != DesiredState::Running
        {
            return Err(Error::Protocol(
                "desktop service requires a running local Firecracker sandbox",
            ));
        }
        self.start(
            sandbox,
            &command(size.arguments(), timeout_seconds, 16384),
            key,
        )
        .await
    }
    /// Ask the worker to verify the configured image and the live guest display,
    /// then register this original sandbox as generation one.
    pub async fn enroll_workspace_desktop(&self, sandbox: Uuid) -> Result<WorkspaceDesktop> {
        if sandbox.is_nil() {
            return Err(Error::Protocol("sandbox ID is nil"));
        }
        let desktop: WorkspaceDesktop = Self::json(
            self.send(
                Method::POST,
                &format!("v1/sandboxes/{sandbox}/desktop"),
                None,
                None,
            )
            .await?,
        )
        .await?;
        if desktop.workspace_id != sandbox
            || desktop.sandbox_id != sandbox
            || desktop.generation.get() != 1
        {
            return Err(Error::Protocol("desktop enrollment identity mismatch"));
        }
        Ok(desktop)
    }

    pub(super) async fn desktop_action(
        &self,
        desktop: &WorkspaceDesktop,
        args: &[&str],
        max: u64,
        key: &str,
    ) -> Result<Vec<u8>> {
        if self.workspace_desktop(desktop.workspace_id).await? != *desktop {
            return Err(Error::Protocol("desktop binding is no longer current"));
        }
        let seconds = if matches!(args, ["browser", ..]) {
            30
        } else {
            15
        };
        checked_output(
            self.run_with_key(desktop.sandbox_id, &command(args, seconds, max), key)
                .await?,
        )
    }
    /// Return a PNG captured from this exact desktop generation, via command stdout.
    pub async fn desktop_screenshot(
        &self,
        desktop: &WorkspaceDesktop,
        key: &str,
    ) -> Result<Vec<u8>> {
        checked_png(
            self.desktop_action(desktop, &["screenshot"], FRAME_LIMIT, key)
                .await?,
            None,
        )
    }
    /// Capture exactly the requested (left, top, width, height) area in guest pixels.
    pub async fn desktop_region(
        &self,
        desktop: &WorkspaceDesktop,
        rect: (u16, u16, u16, u16),
        key: &str,
    ) -> Result<Vec<u8>> {
        let (x, y, w, h) = rect;
        if w == 0 || h == 0 || x.saturating_add(w) > 1600 || y.saturating_add(h) > 900 {
            return Err(Error::Protocol("invalid screenshot rectangle"));
        }
        let args = [
            "screenshot",
            "--region",
            &x.to_string(),
            &y.to_string(),
            &w.to_string(),
            &h.to_string(),
        ];
        checked_png(
            self.desktop_action(desktop, &args, FRAME_LIMIT, key)
                .await?,
            Some((w, h)),
        )
    }

    /// Type literal text, including newlines and tabs, as one idempotent action.
    pub async fn desktop_write(
        &self,
        desktop: &WorkspaceDesktop,
        text: &str,
        key: &str,
    ) -> Result<()> {
        if text.is_empty()
            || text.len() > 1024
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(Error::Protocol("invalid desktop text"));
        }
        self.desktop_action(desktop, &["write", "--", text], 4096, key)
            .await
            .map(drop)
    }

    /// Scroll up for positive values and down for negative values.
    pub async fn desktop_scroll(
        &self,
        desktop: &WorkspaceDesktop,
        steps: i16,
        key: &str,
    ) -> Result<()> {
        if !(1..=100).contains(&steps.unsigned_abs()) {
            return Err(Error::Protocol("invalid wheel distance"));
        }
        self.desktop_action(desktop, &["scroll", &steps.to_string()], 4096, key)
            .await
            .map(drop)
    }
    /// Type one line into the focused guest window. Reuse the same key on retry.
    pub async fn desktop_type(
        &self,
        desktop: &WorkspaceDesktop,
        text: &str,
        key: &str,
    ) -> Result<()> {
        if text.is_empty() || text.len() > 1024 || text.chars().any(char::is_control) {
            return Err(Error::Protocol(
                "expected a nonempty single line of at most 1024 UTF-8 bytes",
            ));
        }
        self.desktop_action(desktop, &["type", "--", text], 4096, key)
            .await
            .map(drop)
    }
    /// Press one key or a chord, for example `ctrl+End` or `Return`.
    pub async fn desktop_key(
        &self,
        desktop: &WorkspaceDesktop,
        chord: &str,
        key: &str,
    ) -> Result<()> {
        if !valid_chord(chord) {
            return Err(Error::Protocol("unsupported desktop key or chord"));
        }
        self.desktop_action(desktop, &["key", chord], 4096, key)
            .await
            .map(drop)
    }
    /// Click a pixel in the 1024×768 guest display with button 1, 2 or 3.
    pub async fn desktop_click(
        &self,
        desktop: &WorkspaceDesktop,
        x: u16,
        y: u16,
        button: u8,
        key: &str,
    ) -> Result<()> {
        if x >= 1024 || y >= 768 || !(1..=3).contains(&button) {
            return Err(Error::Protocol(
                "desktop click is outside the supported display or button range",
            ));
        }
        self.desktop_action(
            desktop,
            &["click", &x.to_string(), &y.to_string(), &button.to_string()],
            4096,
            key,
        )
        .await
        .map(drop)
    }
    /// Activate the bundled editor, terminal, Chromium or Firefox in the guest.
    pub async fn desktop_launch(
        &self,
        desktop: &WorkspaceDesktop,
        app: &str,
        key: &str,
    ) -> Result<()> {
        if !matches!(app, "mousepad" | "xterm" | "chromium" | "firefox") {
            return Err(Error::Protocol("unsupported desktop application"));
        }
        self.desktop_action(desktop, &["launch", app], 4096, key)
            .await
            .map(drop)
    }
}
