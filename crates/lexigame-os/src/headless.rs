//! Headless / mock implementations of `PlatformOverlay`, `CaptureBackend`,
//! and `HotkeyRouter` (supporting `lexigame-ctl` IPC even without a GUI session).

use async_trait::async_trait;
use lexigame_types::{
    CaptureBackend, CaptureFrame, CaptureStatus, CtlCommand, DockEdge, DockState, HotkeyAction,
    HotkeyRouter, LexiGameError, NormalizedRect, OverlayConfig, OverlayInputEvent, OverlayMode,
    PlatformCapabilities, PlatformOverlay, Result, ScreenRectPx, SessionType, SourceMode,
};

use crate::overlay_state::OverlayWindowState;
use crate::pixel::validate_rgba_or_bgra_len;

/// Headless overlay keeping track of [`OverlayWindowState`] and last presented buffer.
#[derive(Debug)]
pub struct HeadlessOverlay {
    caps: PlatformCapabilities,
    state: OverlayWindowState,
    last_frame_size: Option<(u32, u32)>,
    queued_events: Vec<OverlayInputEvent>,
}

impl HeadlessOverlay {
    pub fn new(caps: PlatformCapabilities, config: OverlayConfig) -> Self {
        let state = OverlayWindowState::new(caps.session_type, config);
        Self {
            caps,
            state,
            last_frame_size: None,
            queued_events: Vec::new(),
        }
    }

    pub fn push_test_event(&mut self, event: OverlayInputEvent) {
        self.queued_events.push(event);
    }

    pub fn state(&self) -> &OverlayWindowState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut OverlayWindowState {
        &mut self.state
    }

    pub fn last_frame_size(&self) -> Option<(u32, u32)> {
        self.last_frame_size
    }
}

impl PlatformOverlay for HeadlessOverlay {
    fn capabilities(&self) -> &PlatformCapabilities {
        &self.caps
    }

    fn set_click_through(&mut self, locked: bool) -> Result<()> {
        self.state.set_click_through(locked);
        Ok(())
    }

    fn set_input_focus(&mut self, mode: OverlayMode) -> Result<()> {
        self.state.set_input_focus(mode);
        Ok(())
    }

    fn set_dock_state(
        &mut self,
        state: DockState,
        edge: DockEdge,
        width_log: u32,
        height_log: u32,
    ) -> Result<()> {
        self.state
            .set_dock_state(state, edge, width_log, height_log);
        Ok(())
    }

    fn self_screen_rect_px(&self) -> Option<ScreenRectPx> {
        self.state.self_screen_rect_px()
    }

    fn present_rgba(&mut self, width: u32, height: u32, rgba_bytes: &[u8]) -> Result<()> {
        validate_rgba_or_bgra_len(width, height, rgba_bytes)?;
        self.last_frame_size = Some((width, height));
        Ok(())
    }

    fn poll_events(&mut self) -> Result<Vec<OverlayInputEvent>> {
        Ok(std::mem::take(&mut self.queued_events))
    }
}

/// Headless capture backend stub returning explicit `Unsupported` when grabbing without a display.
#[derive(Debug, Default)]
pub struct HeadlessCaptureBackend {
    status: CaptureStatus,
    restore_token: Option<String>,
}

impl HeadlessCaptureBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl CaptureBackend for HeadlessCaptureBackend {
    fn name(&self) -> &'static str {
        "headless"
    }

    async fn start(
        &mut self,
        _source_mode: SourceMode,
        _roi_norm: Option<NormalizedRect>,
    ) -> Result<()> {
        self.status = CaptureStatus::Idle;
        Ok(())
    }

    async fn grab_frame(&mut self, _roi_norm: Option<NormalizedRect>) -> Result<CaptureFrame> {
        Err(LexiGameError::Unsupported(
            "screen capture requires an active Wayland, X11, or Win32 display session".into(),
        ))
    }

    async fn stop(&mut self) -> Result<()> {
        self.status = CaptureStatus::Idle;
        Ok(())
    }

    fn status(&self) -> CaptureStatus {
        self.status
    }

    fn restore_token(&self) -> Option<&str> {
        self.restore_token.as_deref()
    }
}

/// IPC-only `HotkeyRouter` backed by `UdsCtlServer` (Unix) or `NamedPipeCtlServer` (Windows).
pub struct IpcOnlyHotkeyRouter {
    #[cfg(unix)]
    uds: Option<crate::ipc::unix_uds::UdsCtlServer>,
    #[cfg(windows)]
    pipe: Option<crate::ipc::windows_pipe::NamedPipeCtlServer>,
    cmd_forwarder: Option<tokio::sync::mpsc::UnboundedSender<CtlCommand>>,
    _session: SessionType,
}

impl IpcOnlyHotkeyRouter {
    pub fn new() -> Self {
        Self {
            #[cfg(unix)]
            uds: None,
            #[cfg(windows)]
            pipe: None,
            cmd_forwarder: None,
            _session: SessionType::Headless,
        }
    }

    /// Configures a channel receiving every [`CtlCommand`] (including `Review`, `Ping`,
    /// `Status`, `Quit`), even when callers consume [`HotkeyRouter::next_action`].
    pub fn with_command_forwarder(
        mut self,
        tx: tokio::sync::mpsc::UnboundedSender<CtlCommand>,
    ) -> Self {
        self.cmd_forwarder = Some(tx);
        self
    }

    /// Receives the next [`CtlCommand`] (including non-hotkey daemon control commands).
    pub async fn next_command(&mut self) -> Result<Option<CtlCommand>> {
        #[cfg(unix)]
        if let Some(uds) = self.uds.as_mut() {
            return Ok(uds.recv_command().await);
        }
        #[cfg(windows)]
        if let Some(pipe) = self.pipe.as_mut() {
            return Ok(pipe.recv_command().await);
        }
        Ok(None)
    }
}

impl Default for IpcOnlyHotkeyRouter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl HotkeyRouter for IpcOnlyHotkeyRouter {
    fn backend_name(&self) -> &'static str {
        if cfg!(windows) {
            "named_pipe"
        } else {
            "uds_ctl"
        }
    }

    async fn register_defaults(&mut self) -> Result<()> {
        #[cfg(unix)]
        if self.uds.is_none() {
            self.uds = Some(crate::ipc::unix_uds::UdsCtlServer::bind_default()?);
        }
        #[cfg(windows)]
        if self.pipe.is_none() {
            self.pipe = Some(crate::ipc::windows_pipe::NamedPipeCtlServer::bind_default()?);
        }
        Ok(())
    }

    async fn next_action(&mut self) -> Result<Option<HotkeyAction>> {
        #[cfg(unix)]
        if let Some(uds) = self.uds.as_mut() {
            while let Some(cmd) = uds.recv_command().await {
                if let Some(tx) = &self.cmd_forwarder {
                    let _ = tx.send(cmd);
                }
                if let Some(act) = cmd.as_hotkey_action() {
                    return Ok(Some(act));
                }
            }
            return Ok(None);
        }
        #[cfg(windows)]
        if let Some(pipe) = self.pipe.as_mut() {
            while let Some(cmd) = pipe.recv_command().await {
                if let Some(tx) = &self.cmd_forwarder {
                    let _ = tx.send(cmd);
                }
                if let Some(act) = cmd.as_hotkey_action() {
                    return Ok(Some(act));
                }
            }
            return Ok(None);
        }
        Ok(None)
    }

    fn is_uipi_blocked(&self) -> bool {
        false
    }
}
