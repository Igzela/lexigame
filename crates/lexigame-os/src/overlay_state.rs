//! Headless/mockable overlay window state machine, fractional DPI rounding,
//! input-region click-through logic, and protocol command tracing.

use lexigame_types::{
    logical_extent_to_physical, logical_to_physical, DockEdge, DockState, OverlayConfig,
    OverlayMode, ScreenRectPx, SessionType, APP_ID,
};

use crate::capabilities::WIN10_WDA_EXCLUDEFROMCAPTURE_MIN_BUILD;

/// Fractional scale divisor used by Wayland `wp_fractional_scale_v1` (`scale / 120.0`).
pub const FRACTIONAL_SCALE_DENOM: f64 = 120.0;

/// Logical default dimensions for the compact `MiniHud` ticker (`ux-and-game-compat.md` §3.1).
pub const MINI_HUD_SIZE_LOG: (u32, u32) = (360, 96);

/// Logical default dimensions for the `CollapsedPill` edge tab (`ux-and-game-compat.md` §3.1).
pub const COLLAPSED_PILL_SIZE_LOG: (u32, u32) = (28, 96);

/// Keyboard focus policy applied to the overlay surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardFocusPolicy {
    /// Non-activating (`KeyboardInteractivity::None` / `WS_EX_NOACTIVATE` / `InputHint=false`).
    None,
    /// Interactive text entry (`KeyboardInteractivity::OnDemand` / foreground focus allowed).
    OnDemand,
}

/// Wayland layer shell edge anchor bitmask mirror for deterministic state verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerEdgeAnchor {
    TopRight,
    TopLeft,
}

/// Protocol-level commands emitted by [`OverlayWindowState`] transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayCommand {
    // Wayland wlr-layer-shell
    WaylandLayerSetLayerOverlay,
    WaylandLayerSetExclusiveZone(i32),
    WaylandLayerSetAnchor(LayerEdgeAnchor),
    WaylandLayerSetMargin {
        top: i32,
        right: i32,
        bottom: i32,
        left: i32,
    },
    WaylandLayerSetSize {
        width_log: u32,
        height_log: u32,
    },
    WaylandLayerSetKeyboardInteractivity(KeyboardFocusPolicy),
    // Wayland xdg_toplevel fallback
    WaylandXdgSetAppId(String),
    WaylandXdgSetTitle(String),
    WaylandXdgSetMinSize {
        width_log: u32,
        height_log: u32,
    },
    // Shared Wayland surface
    WaylandSetInputRegion(Option<ScreenRectPx>),
    WaylandViewportSetDestination {
        width_log: u32,
        height_log: u32,
    },
    // X11 x11rb
    X11SetNetWmStateAbove(bool),
    X11SetWmHintsInput(bool),
    X11SetInputShapeEmpty(bool),
    X11ConfigureBounds {
        x_px: i32,
        y_px: i32,
        width_px: u32,
        height_px: u32,
    },
    // Win32
    Win32SetTopmostNoActivateToolWindow(bool),
    Win32SetTransparentClickThrough(bool),
    Win32SetDisplayAffinityExcludeFromCapture(bool),
    Win32SetBoundsPx {
        x_px: i32,
        y_px: i32,
        width_px: u32,
        height_px: u32,
    },
}

/// Converts a Wayland `wp_fractional_scale_v1` numerator (`scale_120`, e.g. `180` for 1.5x)
/// into a floating-point scale factor clamped to at least `0.25`.
pub fn fractional_scale_to_factor(scale_120: u32) -> f64 {
    if scale_120 == 0 {
        return 1.0;
    }
    ((scale_120 as f64) / FRACTIONAL_SCALE_DENOM).max(0.25)
}

/// Converts logical surface dimensions `(width_log, height_log)` and DPI scale
/// into physical buffer dimensions `(width_px, height_px)`, never returning `0`.
pub fn round_physical_extent(width_log: u32, height_log: u32, dpi_scale: f64) -> (u32, u32) {
    let w = logical_extent_to_physical(width_log as f64, dpi_scale).max(1);
    let h = logical_extent_to_physical(height_log as f64, dpi_scale).max(1);
    (w, h)
}

/// Deterministic, headless-testable state machine managing overlay geometry,
/// fractional DPI scaling, click-through lock + `Alt` modifier peek, and
/// non-activating focus transitions across Wayland, X11, and Windows.
#[derive(Debug, Clone)]
pub struct OverlayWindowState {
    pub session_type: SessionType,
    pub config: OverlayConfig,
    pub input_mode: OverlayMode,
    pub modifier_peek_active: bool,
    pub fractional_scale_120: u32,
    pub monitor_origin_log: (i32, i32),
    pub monitor_size_log: (u32, u32),
    pub windows_build_number: Option<u32>,
    pub command_log: Vec<OverlayCommand>,
}

impl OverlayWindowState {
    /// Initializes state for the target `session_type` and records initial setup commands.
    pub fn new(session_type: SessionType, config: OverlayConfig) -> Self {
        let mut state = Self {
            session_type,
            config,
            input_mode: OverlayMode::NonActivating,
            modifier_peek_active: false,
            fractional_scale_120: 120,
            monitor_origin_log: (0, 0),
            monitor_size_log: (1920, 1080),
            windows_build_number: None,
            command_log: Vec::new(),
        };
        state.emit_initial_commands();
        state
    }

    /// Sets the Windows OS build number (used to gate `WDA_EXCLUDEFROMCAPTURE` at `>= 19041`).
    pub fn with_windows_build(mut self, build_number: u32) -> Self {
        self.windows_build_number = Some(build_number);
        if self.session_type == SessionType::Win32 {
            let allow = build_number >= WIN10_WDA_EXCLUDEFROMCAPTURE_MIN_BUILD;
            self.command_log
                .push(OverlayCommand::Win32SetDisplayAffinityExcludeFromCapture(
                    allow,
                ));
        }
        self
    }

    /// Updates the current monitor logical origin & dimensions.
    pub fn set_monitor_geometry_log(&mut self, origin_log: (i32, i32), size_log: (u32, u32)) {
        self.monitor_origin_log = origin_log;
        self.monitor_size_log = (size_log.0.max(1), size_log.1.max(1));
    }

    /// Returns the effective DPI scale factor (`physical_px / logical_px`).
    pub fn dpi_scale(&self) -> f64 {
        fractional_scale_to_factor(self.fractional_scale_120)
    }

    /// Updates Wayland fractional scale numerator (`120` = 1.0x, `180` = 1.5x) and emits viewport resize.
    pub fn set_fractional_scale_120(&mut self, scale_120: u32) {
        self.fractional_scale_120 = scale_120.max(30);
        if matches!(
            self.session_type,
            SessionType::WaylandLayerShell | SessionType::WaylandXdg
        ) {
            let (w_log, h_log) = self.effective_logical_size();
            self.command_log
                .push(OverlayCommand::WaylandViewportSetDestination {
                    width_log: w_log,
                    height_log: h_log,
                });
        }
    }

    /// Updates DPI directly from a floating scale factor (e.g., X11 RandR / Win32 `GetDpiForWindow / 96.0`).
    pub fn set_dpi_scale(&mut self, scale: f64) {
        let num = (scale * FRACTIONAL_SCALE_DENOM).round().max(30.0) as u32;
        self.set_fractional_scale_120(num);
    }

    /// Returns logical `(width, height)` for the active [`DockState`].
    pub fn effective_logical_size(&self) -> (u32, u32) {
        match self.config.dock_state {
            DockState::Expanded => (self.config.width_log.max(1), self.config.height_log.max(1)),
            DockState::MiniHud => MINI_HUD_SIZE_LOG,
            DockState::CollapsedPill => COLLAPSED_PILL_SIZE_LOG,
        }
    }

    /// Returns physical buffer `(width, height)` rounded against [`Self::dpi_scale`].
    pub fn effective_physical_size(&self) -> (u32, u32) {
        let (w_log, h_log) = self.effective_logical_size();
        round_physical_extent(w_log, h_log, self.dpi_scale())
    }

    /// Returns `true` when pointer clicks should currently pass through to the game.
    /// Holding the modifier peek key (`Alt`) temporarily disables pass-through without
    /// altering the persisted `config.click_through` toggle.
    pub fn effective_click_through(&self) -> bool {
        self.config.click_through && !self.modifier_peek_active
    }

    /// Returns the Wayland/X11 local input region (`None` means empty region = click-through).
    pub fn effective_input_region_log(&self) -> Option<ScreenRectPx> {
        if self.effective_click_through() {
            None
        } else {
            let (w_log, h_log) = self.effective_logical_size();
            Some(ScreenRectPx::new(0, 0, w_log, h_log))
        }
    }

    /// Returns the effective keyboard focus policy for the current `OverlayMode`.
    pub fn effective_keyboard_policy(&self) -> KeyboardFocusPolicy {
        match self.input_mode {
            OverlayMode::NonActivating => KeyboardFocusPolicy::None,
            OverlayMode::TextInputActive => KeyboardFocusPolicy::OnDemand,
        }
    }

    /// Computes physical screen bounds relative to the active monitor origin for
    /// monitor-level self-exclusion ROI masking.
    ///
    /// On GNOME Mutter (`SessionType::WaylandXdg`), Wayland forbids global client
    /// positioning, so `None` is returned unless explicitly known.
    pub fn self_screen_rect_px(&self) -> Option<ScreenRectPx> {
        if matches!(
            self.session_type,
            SessionType::WaylandXdg | SessionType::Headless
        ) {
            return None;
        }
        let scale = self.dpi_scale();
        let (w_log, h_log) = self.effective_logical_size();
        let (mon_w_log, mon_h_log) = self.monitor_size_log;
        let margin = self.config.margin_px.max(0);

        let x_log = match self.config.edge {
            DockEdge::Left => self.monitor_origin_log.0 + margin,
            DockEdge::Right => {
                self.monitor_origin_log.0 + (mon_w_log as i32) - (w_log as i32) - margin
            }
        };
        let y_log =
            self.monitor_origin_log.1 + ((mon_h_log as i32 - h_log as i32).max(0) / 2).max(margin);

        let x_px = logical_to_physical(x_log as f64, self.monitor_origin_log.0 as f64, scale);
        let y_px = logical_to_physical(y_log as f64, self.monitor_origin_log.1 as f64, scale);
        let (w_px, h_px) = round_physical_extent(w_log, h_log, scale);
        Some(ScreenRectPx::new(x_px, y_px, w_px, h_px))
    }

    /// Toggles persistent click-through lock (`Ctrl+Shift+L`).
    pub fn set_click_through(&mut self, locked: bool) {
        self.config.click_through = locked;
        self.emit_click_through_commands();
    }

    /// Temporarily engages/releases Modifier Peek (`Alt`) while click-through is locked.
    pub fn set_modifier_peek(&mut self, active: bool) {
        if self.modifier_peek_active != active {
            self.modifier_peek_active = active;
            self.emit_click_through_commands();
        }
    }

    /// Transitions between `NonActivating` and `TextInputActive` focus states.
    pub fn set_input_focus(&mut self, mode: OverlayMode) {
        self.input_mode = mode;
        let policy = self.effective_keyboard_policy();
        match self.session_type {
            SessionType::WaylandLayerShell => {
                self.command_log
                    .push(OverlayCommand::WaylandLayerSetKeyboardInteractivity(policy));
            }
            SessionType::X11 => {
                self.command_log.push(OverlayCommand::X11SetWmHintsInput(
                    policy == KeyboardFocusPolicy::OnDemand,
                ));
            }
            SessionType::Win32 => {
                self.command_log
                    .push(OverlayCommand::Win32SetTopmostNoActivateToolWindow(
                        policy == KeyboardFocusPolicy::None,
                    ));
            }
            SessionType::WaylandXdg | SessionType::Headless => {}
        }
    }

    /// Updates dock state, edge anchor, and expanded dimensions.
    pub fn set_dock_state(
        &mut self,
        dock_state: DockState,
        edge: DockEdge,
        width_log: u32,
        height_log: u32,
    ) {
        self.config.dock_state = dock_state;
        self.config.edge = edge;
        self.config.width_log = width_log.max(1);
        self.config.height_log = height_log.max(1);

        let (eff_w, eff_h) = self.effective_logical_size();
        match self.session_type {
            SessionType::WaylandLayerShell => {
                let anchor = match edge {
                    DockEdge::Left => LayerEdgeAnchor::TopLeft,
                    DockEdge::Right => LayerEdgeAnchor::TopRight,
                };
                self.command_log
                    .push(OverlayCommand::WaylandLayerSetAnchor(anchor));
                let m = self.config.margin_px;
                self.command_log
                    .push(OverlayCommand::WaylandLayerSetMargin {
                        top: m,
                        right: m,
                        bottom: m,
                        left: m,
                    });
                self.command_log.push(OverlayCommand::WaylandLayerSetSize {
                    width_log: eff_w,
                    height_log: eff_h,
                });
                self.command_log
                    .push(OverlayCommand::WaylandViewportSetDestination {
                        width_log: eff_w,
                        height_log: eff_h,
                    });
            }
            SessionType::WaylandXdg => {
                self.command_log
                    .push(OverlayCommand::WaylandViewportSetDestination {
                        width_log: eff_w,
                        height_log: eff_h,
                    });
            }
            SessionType::X11 => {
                if let Some(rect) = self.self_screen_rect_px() {
                    self.command_log.push(OverlayCommand::X11ConfigureBounds {
                        x_px: rect.x,
                        y_px: rect.y,
                        width_px: rect.w,
                        height_px: rect.h,
                    });
                }
            }
            SessionType::Win32 => {
                if let Some(rect) = self.self_screen_rect_px() {
                    self.command_log.push(OverlayCommand::Win32SetBoundsPx {
                        x_px: rect.x,
                        y_px: rect.y,
                        width_px: rect.w,
                        height_px: rect.h,
                    });
                }
            }
            SessionType::Headless => {}
        }
        self.emit_click_through_commands();
    }

    /// Drains recorded protocol commands for inspection in unit tests.
    pub fn take_commands(&mut self) -> Vec<OverlayCommand> {
        std::mem::take(&mut self.command_log)
    }

    fn emit_initial_commands(&mut self) {
        let (eff_w, eff_h) = self.effective_logical_size();
        match self.session_type {
            SessionType::WaylandLayerShell => {
                let anchor = match self.config.edge {
                    DockEdge::Left => LayerEdgeAnchor::TopLeft,
                    DockEdge::Right => LayerEdgeAnchor::TopRight,
                };
                let m = self.config.margin_px;
                self.command_log
                    .push(OverlayCommand::WaylandLayerSetLayerOverlay);
                self.command_log
                    .push(OverlayCommand::WaylandLayerSetExclusiveZone(-1));
                self.command_log
                    .push(OverlayCommand::WaylandLayerSetAnchor(anchor));
                self.command_log
                    .push(OverlayCommand::WaylandLayerSetMargin {
                        top: m,
                        right: m,
                        bottom: m,
                        left: m,
                    });
                self.command_log.push(OverlayCommand::WaylandLayerSetSize {
                    width_log: eff_w,
                    height_log: eff_h,
                });
                self.command_log
                    .push(OverlayCommand::WaylandLayerSetKeyboardInteractivity(
                        self.effective_keyboard_policy(),
                    ));
            }
            SessionType::WaylandXdg => {
                self.command_log
                    .push(OverlayCommand::WaylandXdgSetAppId(APP_ID.to_string()));
                self.command_log
                    .push(OverlayCommand::WaylandXdgSetTitle("LexiGame".to_string()));
                self.command_log.push(OverlayCommand::WaylandXdgSetMinSize {
                    width_log: eff_w,
                    height_log: eff_h,
                });
            }
            SessionType::X11 => {
                self.command_log
                    .push(OverlayCommand::X11SetNetWmStateAbove(true));
                self.command_log.push(OverlayCommand::X11SetWmHintsInput(
                    self.effective_keyboard_policy() == KeyboardFocusPolicy::OnDemand,
                ));
            }
            SessionType::Win32 => {
                self.command_log
                    .push(OverlayCommand::Win32SetTopmostNoActivateToolWindow(true));
                if let Some(build) = self.windows_build_number {
                    self.command_log.push(
                        OverlayCommand::Win32SetDisplayAffinityExcludeFromCapture(
                            build >= WIN10_WDA_EXCLUDEFROMCAPTURE_MIN_BUILD,
                        ),
                    );
                }
            }
            SessionType::Headless => {}
        }
        self.emit_click_through_commands();
    }

    fn emit_click_through_commands(&mut self) {
        let pass_through = self.effective_click_through();
        match self.session_type {
            SessionType::WaylandLayerShell | SessionType::WaylandXdg => {
                self.command_log.push(OverlayCommand::WaylandSetInputRegion(
                    self.effective_input_region_log(),
                ));
            }
            SessionType::X11 => {
                self.command_log
                    .push(OverlayCommand::X11SetInputShapeEmpty(pass_through));
            }
            SessionType::Win32 => {
                self.command_log
                    .push(OverlayCommand::Win32SetTransparentClickThrough(
                        pass_through,
                    ));
            }
            SessionType::Headless => {}
        }
    }
}

/// Maps a Linux evdev / Wayland pointer button code (`BTN_LEFT = 272`, `BTN_RIGHT = 273`,
/// `BTN_MIDDLE = 274`) into a canonical `OverlayInputEvent::PointerButton::button` index (`0/1/2`).
pub fn wayland_button_to_index(linux_btn: u32) -> u8 {
    match linux_btn {
        273 => 1,
        274 => 2,
        _ => 0,
    }
}

/// Maps an X11 core pointer button detail (`1 = Left`, `2 = Middle`, `3 = Right`)
/// into a canonical `OverlayInputEvent::PointerButton::button` index (`0/1/2`).
pub fn x11_button_to_index(x11_btn: u8) -> u8 {
    match x11_btn {
        3 => 1,
        2 => 2,
        _ => 0,
    }
}

/// Filters out ASCII/Unicode control characters from raw UTF-8 text input before emitting `TextInput`.
pub fn filter_text_input(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Maps an X11 / XKB keysym (`u32`) into a canonical key `code` string and optional printable
/// `TextInput` string (suppressed when `ctrl` or `alt` is held).
pub fn keysym_to_code_and_text(
    keysym: u32,
    ctrl: bool,
    alt: bool,
) -> (Option<String>, Option<String>) {
    let code = match keysym {
        0xff0d | 0xff8d => Some("Enter".to_string()),
        0xff08 => Some("Backspace".to_string()),
        0xff09 | 0xfe20 => Some("Tab".to_string()),
        0xff1b => Some("Escape".to_string()),
        0xffff => Some("Delete".to_string()),
        0xff63 => Some("Insert".to_string()),
        0xff50 => Some("Home".to_string()),
        0xff57 => Some("End".to_string()),
        0xff55 => Some("PageUp".to_string()),
        0xff56 => Some("PageDown".to_string()),
        0xff51 => Some("ArrowLeft".to_string()),
        0xff52 => Some("ArrowUp".to_string()),
        0xff53 => Some("ArrowRight".to_string()),
        0xff54 => Some("ArrowDown".to_string()),
        0x0020 => Some("Space".to_string()),
        0xffbe..=0xffc9 => Some(format!("F{}", (keysym - 0xffbe) + 1)),
        0x0021..=0x007e => {
            let ch = char::from_u32(keysym).unwrap_or('?');
            Some(ch.to_ascii_uppercase().to_string())
        }
        _ => None,
    };

    let text = if ctrl || alt {
        None
    } else if (0x0020..=0x007e).contains(&keysym) {
        char::from_u32(keysym).map(|c| c.to_string())
    } else if (0x00a0..=0x00ff).contains(&keysym) {
        char::from_u32(keysym).map(|c| c.to_string())
    } else if (0x0100_0000..=0x0110_ffff).contains(&keysym) {
        char::from_u32(keysym - 0x0100_0000).and_then(|c| (!c.is_control()).then(|| c.to_string()))
    } else {
        None
    };

    (code, text)
}

/// Maps a Windows `VIRTUAL_KEY` code (`u32`) into a canonical `OverlayInputEvent::Key::code` string.
pub fn win32_vk_to_code(vk: u32) -> Option<String> {
    match vk {
        0x0D => Some("Enter".to_string()),
        0x08 => Some("Backspace".to_string()),
        0x09 => Some("Tab".to_string()),
        0x1B => Some("Escape".to_string()),
        0x2E => Some("Delete".to_string()),
        0x2D => Some("Insert".to_string()),
        0x24 => Some("Home".to_string()),
        0x23 => Some("End".to_string()),
        0x21 => Some("PageUp".to_string()),
        0x22 => Some("PageDown".to_string()),
        0x25 => Some("ArrowLeft".to_string()),
        0x26 => Some("ArrowUp".to_string()),
        0x27 => Some("ArrowRight".to_string()),
        0x28 => Some("ArrowDown".to_string()),
        0x20 => Some("Space".to_string()),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(|c| c.to_ascii_uppercase().to_string()),
        0x70..=0x7B => Some(format!("F{}", (vk - 0x70) + 1)),
        _ => None,
    }
}
