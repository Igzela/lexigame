//! Runtime platform capability detection and backend routing.

use std::env;
use std::path::Path;

use lexigame_types::{PlatformCapabilities, SessionType};

/// Minimum Windows 10 build number (2004 / 20H1) required for
/// `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`.
pub const WIN10_WDA_EXCLUDEFROMCAPTURE_MIN_BUILD: u32 = 19041;

/// Minimum GNOME Shell major version supporting `org.freedesktop.portal.GlobalShortcuts`.
pub const GNOME_GLOBAL_SHORTCUTS_MIN_MAJOR: u32 = 48;

/// Probe snapshot of the runtime environment used to derive `PlatformCapabilities`
/// and route capture/hotkey/audio backends deterministically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeEnvironmentProbe {
    pub os: String,
    pub wayland_display: Option<String>,
    pub x11_display: Option<String>,
    pub xdg_session_type: Option<String>,
    pub xdg_current_desktop: Option<String>,
    pub force_xwayland: bool,
    pub has_wlr_layer_shell: bool,
    pub gnome_shell_major_version: Option<u32>,
    pub has_screencast_portal: bool,
    pub has_global_shortcuts_portal: bool,
    pub has_pw_bridge: bool,
    pub windows_build_number: Option<u32>,
    pub uipi_elevated_warning: bool,
    pub has_native_audio: bool,
    pub available_audio_cli: Option<String>,
}

impl RuntimeEnvironmentProbe {
    /// Builds a probe describing a headless/non-display environment.
    pub fn headless(os: impl Into<String>) -> Self {
        Self {
            os: os.into(),
            wayland_display: None,
            x11_display: None,
            xdg_session_type: None,
            xdg_current_desktop: None,
            force_xwayland: false,
            has_wlr_layer_shell: false,
            gnome_shell_major_version: None,
            has_screencast_portal: false,
            has_global_shortcuts_portal: false,
            has_pw_bridge: false,
            windows_build_number: None,
            uipi_elevated_warning: false,
            has_native_audio: cfg!(any(target_os = "windows", feature = "native-audio")),
            available_audio_cli: None,
        }
    }

    /// Resolves `PlatformCapabilities` strictly from this probe snapshot.
    pub fn resolve_capabilities(&self) -> PlatformCapabilities {
        let audio_backend = if self.has_native_audio {
            if self.os == "windows" {
                "rodio_cpal_wasapi".to_string()
            } else {
                "rodio_cpal".to_string()
            }
        } else if let Some(cli) = &self.available_audio_cli {
            format!("linux_cli:{cli}")
        } else {
            "linux_cli_none".to_string()
        };

        if self.os == "windows" {
            let build = self.windows_build_number.unwrap_or(0);
            let supports_self_exclusion = build >= WIN10_WDA_EXCLUDEFROMCAPTURE_MIN_BUILD;
            return PlatformCapabilities {
                os: "windows".to_string(),
                session_type: SessionType::Win32,
                supports_noactivate: true,
                supports_click_through: true,
                supports_self_exclusion,
                supports_global_hotkeys: true,
                capture_backend: "dxgi_dda_wgc".to_string(),
                hotkey_backend: "win32_register_hotkey+named_pipe".to_string(),
                audio_backend,
                uipi_elevated_warning: self.uipi_elevated_warning,
            };
        }

        let has_wayland = self
            .wayland_display
            .as_deref()
            .is_some_and(|v| !v.is_empty())
            || self
                .xdg_session_type
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case("wayland"));
        let has_x11 = self.x11_display.as_deref().is_some_and(|v| !v.is_empty());

        if has_wayland && !(self.force_xwayland && has_x11) {
            let session_type = if self.has_wlr_layer_shell {
                SessionType::WaylandLayerShell
            } else {
                SessionType::WaylandXdg
            };
            let is_layer_shell = session_type == SessionType::WaylandLayerShell;

            let capture_backend = if self.has_screencast_portal && self.has_pw_bridge {
                "ashpd_screencast_pw_bridge".to_string()
            } else if self.has_screencast_portal {
                "ashpd_screenshot".to_string()
            } else {
                "linux_oneshot_snip".to_string()
            };

            let gnome_portal_ok = self
                .gnome_shell_major_version
                .is_none_or(|ver| ver >= GNOME_GLOBAL_SHORTCUTS_MIN_MAJOR);
            let hotkey_backend = if self.has_global_shortcuts_portal && gnome_portal_ok {
                "ashpd_global_shortcuts+uds".to_string()
            } else {
                "uds_ctl".to_string()
            };

            return PlatformCapabilities {
                os: self.os.clone(),
                session_type,
                supports_noactivate: is_layer_shell,
                supports_click_through: is_layer_shell,
                supports_self_exclusion: true,
                supports_global_hotkeys: true,
                capture_backend,
                hotkey_backend,
                audio_backend,
                uipi_elevated_warning: false,
            };
        }

        if has_x11 {
            return PlatformCapabilities {
                os: self.os.clone(),
                session_type: SessionType::X11,
                supports_noactivate: true,
                supports_click_through: true,
                supports_self_exclusion: true,
                supports_global_hotkeys: true,
                capture_backend: "x11rb_xshm".to_string(),
                hotkey_backend: "x11_xi2_xgrabkey+uds".to_string(),
                audio_backend,
                uipi_elevated_warning: false,
            };
        }

        PlatformCapabilities {
            os: self.os.clone(),
            session_type: SessionType::Headless,
            supports_noactivate: false,
            supports_click_through: false,
            supports_self_exclusion: false,
            supports_global_hotkeys: true,
            capture_backend: "headless".to_string(),
            hotkey_backend: if self.os == "windows" {
                "named_pipe".to_string()
            } else {
                "uds_ctl".to_string()
            },
            audio_backend,
            uipi_elevated_warning: false,
        }
    }
}

/// Logical routing decision derived from `PlatformCapabilities`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureRoute {
    WaylandPortalPipeWire,
    X11Shm,
    WindowsDxgiWgc,
    Headless,
}

/// Logical hotkey routing decision derived from `PlatformCapabilities`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyRoute {
    WaylandPortalAndUds,
    X11AndUds,
    WindowsHotKeyAndPipe,
    IpcOnly,
}

/// Selects the capture backend route for the given capabilities.
pub fn select_capture_route(caps: &PlatformCapabilities) -> CaptureRoute {
    match caps.session_type {
        SessionType::WaylandLayerShell | SessionType::WaylandXdg => {
            CaptureRoute::WaylandPortalPipeWire
        }
        SessionType::X11 => CaptureRoute::X11Shm,
        SessionType::Win32 => CaptureRoute::WindowsDxgiWgc,
        SessionType::Headless => CaptureRoute::Headless,
    }
}

/// Selects the hotkey router for the given capabilities.
pub fn select_hotkey_route(caps: &PlatformCapabilities) -> HotkeyRoute {
    match caps.session_type {
        SessionType::WaylandLayerShell | SessionType::WaylandXdg => {
            if caps.hotkey_backend.contains("ashpd_global_shortcuts") {
                HotkeyRoute::WaylandPortalAndUds
            } else {
                HotkeyRoute::IpcOnly
            }
        }
        SessionType::X11 => HotkeyRoute::X11AndUds,
        SessionType::Win32 => HotkeyRoute::WindowsHotKeyAndPipe,
        SessionType::Headless => HotkeyRoute::IpcOnly,
    }
}

/// Probes the live host environment and returns `PlatformCapabilities`.
pub fn detect_capabilities(force_xwayland: bool) -> PlatformCapabilities {
    probe_live_environment(force_xwayland).resolve_capabilities()
}

/// Probes the live host OS environment without mutating system state.
pub fn probe_live_environment(force_xwayland: bool) -> RuntimeEnvironmentProbe {
    let wayland_display = env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.is_empty());
    let x11_display = env::var("DISPLAY").ok().filter(|s| !s.is_empty());
    let xdg_session_type = env::var("XDG_SESSION_TYPE").ok().filter(|s| !s.is_empty());
    let xdg_current_desktop = env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .filter(|s| !s.is_empty());

    let mut probe = RuntimeEnvironmentProbe {
        os: env::consts::OS.to_string(),
        wayland_display,
        x11_display,
        xdg_session_type,
        xdg_current_desktop,
        force_xwayland,
        has_wlr_layer_shell: false,
        gnome_shell_major_version: None,
        has_screencast_portal: false,
        has_global_shortcuts_portal: false,
        has_pw_bridge: false,
        windows_build_number: None,
        uipi_elevated_warning: false,
        has_native_audio: cfg!(any(target_os = "windows", feature = "native-audio")),
        available_audio_cli: crate::audio::probe_first_cli_player(),
    };

    #[cfg(target_os = "linux")]
    {
        if probe.wayland_display.is_some() && !(force_xwayland && probe.x11_display.is_some()) {
            probe.has_wlr_layer_shell = crate::wayland_overlay::probe_wlr_layer_shell();
            probe.gnome_shell_major_version =
                detect_gnome_major_version(probe.xdg_current_desktop.as_deref());
            probe.has_screencast_portal = command_exists("xdg-desktop-portal")
                || Path::new("/usr/libexec/xdg-desktop-portal").exists()
                || probe.wayland_display.is_some();
            probe.has_global_shortcuts_portal = probe.has_screencast_portal;
            probe.has_pw_bridge = crate::pipewire_bridge::resolve_bridge_script_path().is_ok();
        }
    }

    #[cfg(target_os = "windows")]
    {
        let _ = Path::new("");
        probe.windows_build_number = Some(crate::windows_backend::query_windows_build_number());
        probe.uipi_elevated_warning = crate::windows_backend::detect_uipi_elevation_warning();
    }

    probe
}

#[cfg(target_os = "linux")]
fn command_exists(bin: &str) -> bool {
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                return true;
            }
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn detect_gnome_major_version(xdg_current_desktop: Option<&str>) -> Option<u32> {
    let is_gnome = xdg_current_desktop.is_some_and(|d| d.to_ascii_lowercase().contains("gnome"));
    if !is_gnome {
        return None;
    }
    let out = std::process::Command::new("gnome-shell")
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_gnome_shell_major(&stdout)
}

/// Parses `"GNOME Shell 48.1"` -> `Some(48)`.
pub fn parse_gnome_shell_major(version_output: &str) -> Option<u32> {
    version_output
        .split_whitespace()
        .find_map(|tok| tok.split('.').next()?.parse::<u32>().ok())
}
