use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::geometry::{CaptureFrame, NormalizedRect, ScreenRectPx, SourceMode};

/// Windowing / compositor session kind reported by `lexigame-os`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionType {
    WaylandLayerShell,
    WaylandXdg,
    X11,
    Win32,
    Headless,
}

/// Runtime platform capabilities exposed by `lexigame-os` to `lexigame-ui` (Seam 1).
/// `lexigame-ui` adapts guidance and toggles solely from this struct without importing OS APIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformCapabilities {
    pub os: String,
    pub session_type: SessionType,
    pub supports_noactivate: bool,
    pub supports_click_through: bool,
    pub supports_self_exclusion: bool,
    pub supports_global_hotkeys: bool,
    pub capture_backend: String,
    pub hotkey_backend: String,
    pub audio_backend: String,
    pub uipi_elevated_warning: bool,
}

/// Overlay focus state machine (`os-compatibility.md` §2.1.B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayMode {
    #[default]
    NonActivating,
    TextInputActive,
}

/// 3-state companion dock lifecycle (`ux-and-game-compat.md` §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockState {
    #[default]
    Expanded,
    MiniHud,
    CollapsedPill,
}

/// Horizontal edge anchor for the floating side companion dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdge {
    Left,
    #[default]
    Right,
}

/// Persistent overlay appearance & geometry settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayConfig {
    pub dock_state: DockState,
    pub edge: DockEdge,
    pub width_log: u32,
    pub height_log: u32,
    pub margin_px: i32,
    pub opacity: f32,
    pub font_scale: f32,
    pub click_through: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            dock_state: DockState::Expanded,
            edge: DockEdge::Right,
            width_log: 400,
            height_log: 540,
            margin_px: 16,
            opacity: 0.88,
            font_scale: 1.0,
            click_through: false,
        }
    }
}

/// Logical actions dispatched by OS global hotkeys or `lexigame-ctl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyAction {
    Snip,
    CursorLookup,
    ToggleWatch,
    ToggleClickThrough,
    ToggleDock,
    AnalyzeSentence,
    SaveCard,
    RevealHint,
}

/// Commands accepted by the `lexigame-ctl` IPC listener (extends `HotkeyAction`
/// with daemon lifecycle & UI review controls while preserving backwards compatibility).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CtlCommand {
    Snip,
    CursorLookup,
    ToggleWatch,
    ToggleClickThrough,
    ToggleDock,
    AnalyzeSentence,
    SaveCard,
    RevealHint,
    Review,
    Ping,
    Status,
    Quit,
}

impl From<HotkeyAction> for CtlCommand {
    fn from(action: HotkeyAction) -> Self {
        match action {
            HotkeyAction::Snip => Self::Snip,
            HotkeyAction::CursorLookup => Self::CursorLookup,
            HotkeyAction::ToggleWatch => Self::ToggleWatch,
            HotkeyAction::ToggleClickThrough => Self::ToggleClickThrough,
            HotkeyAction::ToggleDock => Self::ToggleDock,
            HotkeyAction::AnalyzeSentence => Self::AnalyzeSentence,
            HotkeyAction::SaveCard => Self::SaveCard,
            HotkeyAction::RevealHint => Self::RevealHint,
        }
    }
}

impl CtlCommand {
    /// Returns the matching `HotkeyAction` if this command maps to an in-app hotkey action.
    pub const fn as_hotkey_action(&self) -> Option<HotkeyAction> {
        match self {
            Self::Snip => Some(HotkeyAction::Snip),
            Self::CursorLookup => Some(HotkeyAction::CursorLookup),
            Self::ToggleWatch => Some(HotkeyAction::ToggleWatch),
            Self::ToggleClickThrough => Some(HotkeyAction::ToggleClickThrough),
            Self::ToggleDock => Some(HotkeyAction::ToggleDock),
            Self::AnalyzeSentence => Some(HotkeyAction::AnalyzeSentence),
            Self::SaveCard => Some(HotkeyAction::SaveCard),
            Self::RevealHint => Some(HotkeyAction::RevealHint),
            Self::Review | Self::Ping | Self::Status | Self::Quit => None,
        }
    }
}

/// Wire payload accepted by the `lexigame-ctl` UDS / Windows named pipe IPC endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CtlWireMessage {
    Envelope { action: CtlCommand },
    Command { command: CtlCommand },
    Bare(CtlCommand),
}

impl CtlWireMessage {
    pub const fn into_command(self) -> CtlCommand {
        match self {
            Self::Envelope { action } | Self::Command { command: action } | Self::Bare(action) => {
                action
            }
        }
    }
}

/// Acknowledgement JSON returned by the `lexigame-ctl` IPC server.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CtlAck {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CtlCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<HotkeyAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Live capture pipeline state emitted to UI and telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureStatus {
    #[default]
    Idle,
    Active,
    DrmBlackFrame,
    AccessLost,
    PortalCancelled,
    PermissionRequired,
}

/// Platform-neutral input, resize, DPI, and lifecycle events emitted by a `PlatformOverlay`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayInputEvent {
    CloseRequested,
    Configured {
        width_log: u32,
        height_log: u32,
    },
    DpiChanged {
        dpi_scale: f64,
    },
    ModifierPeekChanged(bool),
    PointerMoved {
        x_log: f64,
        y_log: f64,
    },
    PointerButton {
        button: u8,
        pressed: bool,
        x_log: f64,
        y_log: f64,
    },
    PointerScroll {
        horizontal: f64,
        vertical: f64,
    },
    TextInput(String),
    Key {
        code: String,
        pressed: bool,
        repeat: bool,
        ctrl: bool,
        shift: bool,
        alt: bool,
    },
}

/// OS-specific floating overlay window abstraction (Seam 1).
pub trait PlatformOverlay: Send {
    fn capabilities(&self) -> &PlatformCapabilities;

    fn set_click_through(&mut self, locked: bool) -> Result<()>;

    fn set_input_focus(&mut self, mode: OverlayMode) -> Result<()>;

    fn set_dock_state(
        &mut self,
        state: DockState,
        edge: DockEdge,
        width_log: u32,
        height_log: u32,
    ) -> Result<()>;

    /// Returns LexiGame's own overlay physical screen bounds when available so
    /// monitor-level ScreenCast capture can mask out self-capture overlaps.
    fn self_screen_rect_px(&self) -> Option<ScreenRectPx>;

    /// Presents a software-rendered RGBA8/BGRA8 surface buffer of dimensions `width x height`.
    fn present_rgba(&mut self, width: u32, height: u32, rgba_bytes: &[u8]) -> Result<()>;

    /// Drains pending input, resize, DPI, and close events from the OS window loop.
    fn poll_events(&mut self) -> Result<Vec<OverlayInputEvent>> {
        Ok(Vec::new())
    }
}

/// OS-specific zero-hook screen/window capture abstraction (Seam 1).
#[async_trait]
pub trait CaptureBackend: Send + Sync {
    fn name(&self) -> &'static str;

    async fn start(
        &mut self,
        source_mode: SourceMode,
        roi_norm: Option<NormalizedRect>,
    ) -> Result<()>;

    async fn grab_frame(&mut self, roi_norm: Option<NormalizedRect>) -> Result<CaptureFrame>;

    async fn stop(&mut self) -> Result<()>;

    fn status(&self) -> CaptureStatus;

    fn restore_token(&self) -> Option<&str>;
}

/// OS-specific global shortcut and `lexigame-ctl` IPC router (Seam 1).
#[async_trait]
pub trait HotkeyRouter: Send + Sync {
    fn backend_name(&self) -> &'static str;

    async fn register_defaults(&mut self) -> Result<()>;

    async fn next_action(&mut self) -> Result<Option<HotkeyAction>>;

    fn is_uipi_blocked(&self) -> bool;
}

/// OS-specific non-intrusive audio playback sink (Seam 1).
#[async_trait]
pub trait AudioSink: Send + Sync {
    fn backend_name(&self) -> &'static str;

    async fn play_file(&self, path: &Path, volume: f32, rate: f32) -> Result<()>;

    async fn play_pcm_wav(&self, wav_bytes: &[u8], volume: f32) -> Result<()>;

    fn stop(&self) -> Result<()>;
}
