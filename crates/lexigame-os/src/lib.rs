//! Cross-platform OS overlay, screen capture, global hotkeys, and audio backends.

pub mod audio;
pub mod capabilities;
pub mod headless;
pub mod ipc;
pub mod overlay_state;
pub mod pipewire_bridge;
pub mod pixel;
pub mod softbuffer_surface;

#[cfg(target_os = "linux")]
pub mod wayland_capture;
#[cfg(target_os = "linux")]
pub mod wayland_hotkeys;
#[cfg(target_os = "linux")]
pub mod wayland_overlay;
#[cfg(target_os = "linux")]
pub mod x11_backend;

#[cfg(target_os = "windows")]
pub mod windows_backend;

use std::sync::Arc;

use parking_lot::Mutex;

pub use lexigame_types::{
    AudioSink, CaptureBackend, CaptureFrame, CaptureStatus, CtlAck, CtlCommand, CtlWireMessage,
    DockEdge, DockState, HotkeyAction, HotkeyRouter, LexiGameError, NormalizedRect, OverlayConfig,
    OverlayInputEvent, OverlayMode, PlatformCapabilities, PlatformOverlay, Result, ScreenRectPx,
    SessionType, SourceMode, APP_ID,
};

#[cfg(feature = "native-audio")]
pub use audio::NativeRodioAudioSink;
pub use audio::{create_audio_sink, LinuxCliAudioSink};
pub use capabilities::{
    detect_capabilities, probe_live_environment, select_capture_route, select_hotkey_route,
    CaptureRoute, HotkeyRoute, RuntimeEnvironmentProbe, GNOME_GLOBAL_SHORTCUTS_MIN_MAJOR,
    WIN10_WDA_EXCLUDEFROMCAPTURE_MIN_BUILD,
};
pub use headless::{HeadlessCaptureBackend, HeadlessOverlay, IpcOnlyHotkeyRouter};
pub use overlay_state::{
    fractional_scale_to_factor, round_physical_extent, KeyboardFocusPolicy, LayerEdgeAnchor,
    OverlayCommand, OverlayWindowState,
};
pub use pixel::{apply_self_exclusion_mask, crop_bgra8, rect_intersection};

/// Returns compile-time capability metadata placeholder before concrete OS backends initialize.
pub fn stub_capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        os: std::env::consts::OS.to_string(),
        session_type: SessionType::Headless,
        supports_noactivate: false,
        supports_click_through: false,
        supports_self_exclusion: false,
        supports_global_hotkeys: false,
        capture_backend: "stub".to_string(),
        hotkey_backend: "stub".to_string(),
        audio_backend: if cfg!(any(target_os = "windows", feature = "native-audio")) {
            "native_audio_stub".to_string()
        } else {
            "linux_cli_stub".to_string()
        },
        uipi_elevated_warning: false,
    }
}

/// Shared overlay screen rectangle handle passed from [`PlatformOverlay`] to [`CaptureBackend`]
/// for monitor-level self-exclusion ROI masking.
pub type SharedSelfRect = Arc<Mutex<Option<ScreenRectPx>>>;

/// Constructs the runtime [`PlatformOverlay`] implementation for `caps`.
pub fn create_overlay(
    caps: PlatformCapabilities,
    config: OverlayConfig,
    shared_self_rect: Option<SharedSelfRect>,
) -> Result<Box<dyn PlatformOverlay>> {
    match caps.session_type {
        #[cfg(target_os = "linux")]
        SessionType::WaylandLayerShell | SessionType::WaylandXdg => Ok(Box::new(
            wayland_overlay::WaylandOverlay::connect(caps, config, shared_self_rect)?,
        )),
        #[cfg(target_os = "linux")]
        SessionType::X11 => Ok(Box::new(x11_backend::X11Overlay::connect(
            caps,
            config,
            shared_self_rect,
        )?)),
        #[cfg(target_os = "windows")]
        SessionType::Win32 => Ok(Box::new(windows_backend::Win32Overlay::create(
            caps,
            config,
            shared_self_rect,
        )?)),
        _ => {
            let overlay = HeadlessOverlay::new(caps, config);
            if let Some(shared) = shared_self_rect {
                *shared.lock() = overlay.self_screen_rect_px();
            }
            Ok(Box::new(overlay))
        }
    }
}

/// Constructs the runtime [`CaptureBackend`] for `caps`.
pub fn create_capture_backend(
    caps: &PlatformCapabilities,
    restore_token: Option<String>,
    dpi_scale: f64,
    shared_self_rect: SharedSelfRect,
) -> Box<dyn CaptureBackend> {
    match select_capture_route(caps) {
        #[cfg(target_os = "linux")]
        CaptureRoute::WaylandPortalPipeWire => Box::new(
            wayland_capture::WaylandCaptureBackend::new(restore_token, dpi_scale, shared_self_rect),
        ),
        #[cfg(target_os = "linux")]
        CaptureRoute::X11Shm => {
            let _ = restore_token;
            Box::new(x11_backend::X11CaptureBackend::new(
                dpi_scale,
                shared_self_rect,
            ))
        }
        #[cfg(target_os = "windows")]
        CaptureRoute::WindowsDxgiWgc => {
            let _ = (restore_token, dpi_scale);
            Box::new(windows_backend::WinCaptureBackend::new(
                None,
                shared_self_rect,
                caps.supports_self_exclusion,
            ))
        }
        _ => {
            let _ = (restore_token, dpi_scale, shared_self_rect);
            Box::new(HeadlessCaptureBackend::new())
        }
    }
}

/// Constructs the runtime [`HotkeyRouter`] for `caps`.
pub fn create_hotkey_router(caps: &PlatformCapabilities) -> Box<dyn HotkeyRouter> {
    match select_hotkey_route(caps) {
        #[cfg(target_os = "linux")]
        HotkeyRoute::WaylandPortalAndUds => Box::new(wayland_hotkeys::WaylandHotkeyRouter::new()),
        #[cfg(target_os = "linux")]
        HotkeyRoute::X11AndUds => Box::new(x11_backend::X11HotkeyRouter::new()),
        #[cfg(target_os = "windows")]
        HotkeyRoute::WindowsHotKeyAndPipe => Box::new(windows_backend::WinHotkeyRouter::new()),
        _ => Box::new(IpcOnlyHotkeyRouter::new()),
    }
}
