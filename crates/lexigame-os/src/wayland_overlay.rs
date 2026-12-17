//! Linux Wayland floating overlay (`smithay-client-toolkit 0.21`: `zwlr_layer_shell_v1`
//! on KDE KWin / wlroots, `xdg_toplevel` fallback on GNOME Mutter, `wp_fractional_scale_v1`,
//! `wp_viewporter`, `wl_surface.set_input_region` click-through + Alt modifier peek, and `wl_shm`).

use std::num::NonZeroU32;
use std::sync::Arc;

use lexigame_types::{
    DockEdge, DockState, LexiGameError, OverlayConfig, OverlayInputEvent, OverlayMode,
    PlatformCapabilities, PlatformOverlay, Result, ScreenRectPx, SessionType, APP_ID,
};
use parking_lot::Mutex;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::client::{
        globals::{registry_queue_init, GlobalList},
        protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
        Connection, Dispatch, EventQueue, QueueHandle,
    },
    reexports::protocols::wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::{self, WpFractionalScaleManagerV1},
            wp_fractional_scale_v1::{self, WpFractionalScaleV1},
        },
        viewporter::client::{
            wp_viewport::{self, WpViewport},
            wp_viewporter::{self, WpViewporter},
        },
    },
    reexports::protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1,
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgShell,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};

use crate::overlay_state::{
    filter_text_input, keysym_to_code_and_text, wayland_button_to_index, KeyboardFocusPolicy,
    OverlayWindowState,
};
use crate::pixel::{rgba8_to_premultiplied_argb8888, validate_rgba_or_bgra_len};

/// Probes the connected Wayland compositor's registry to determine whether
/// `zwlr_layer_shell_v1` (KDE KWin / wlroots) is advertised.
pub fn probe_wlr_layer_shell() -> bool {
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };
    let Ok((globals, _queue)) = registry_queue_init::<ProbeState>(&conn) else {
        return false;
    };
    globals
        .contents()
        .with_list(|list| list.iter().any(|g| g.interface == "zwlr_layer_shell_v1"))
}

struct ProbeState;

impl
    Dispatch<
        smithay_client_toolkit::reexports::client::protocol::wl_registry::WlRegistry,
        smithay_client_toolkit::reexports::client::globals::GlobalListContents,
    > for ProbeState
{
    fn event(
        _: &mut Self,
        _: &smithay_client_toolkit::reexports::client::protocol::wl_registry::WlRegistry,
        _: smithay_client_toolkit::reexports::client::protocol::wl_registry::Event,
        _: &smithay_client_toolkit::reexports::client::globals::GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Wayland events observed by the overlay surface for host UI dispatch.
#[derive(Debug, Clone)]
pub enum WaylandOverlayEvent {
    CloseRequested,
    Configured {
        width_log: u32,
        height_log: u32,
    },
    FractionalScaleChanged {
        scale_120: u32,
        dpi_scale: f64,
    },
    ModifierPeekChanged(bool),
    PointerMotion {
        x_log: f64,
        y_log: f64,
    },
    PointerButton {
        button: u32,
        pressed: bool,
        x_log: f64,
        y_log: f64,
    },
    PointerScroll {
        vertical: f64,
        horizontal: f64,
    },
}

impl From<WaylandOverlayEvent> for OverlayInputEvent {
    fn from(ev: WaylandOverlayEvent) -> Self {
        match ev {
            WaylandOverlayEvent::CloseRequested => Self::CloseRequested,
            WaylandOverlayEvent::Configured {
                width_log,
                height_log,
            } => Self::Configured {
                width_log,
                height_log,
            },
            WaylandOverlayEvent::FractionalScaleChanged { dpi_scale, .. } => {
                Self::DpiChanged { dpi_scale }
            }
            WaylandOverlayEvent::ModifierPeekChanged(v) => Self::ModifierPeekChanged(v),
            WaylandOverlayEvent::PointerMotion { x_log, y_log } => {
                Self::PointerMoved { x_log, y_log }
            }
            WaylandOverlayEvent::PointerButton {
                button,
                pressed,
                x_log,
                y_log,
            } => Self::PointerButton {
                button: wayland_button_to_index(button),
                pressed,
                x_log,
                y_log,
            },
            WaylandOverlayEvent::PointerScroll {
                vertical,
                horizontal,
            } => Self::PointerScroll {
                horizontal,
                vertical,
            },
        }
    }
}

enum ShellKind {
    Layer(LayerSurface),
    Xdg(Window),
}

impl ShellKind {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Self::Layer(l) => l.wl_surface(),
            Self::Xdg(w) => w.wl_surface(),
        }
    }

    fn commit(&self) {
        match self {
            Self::Layer(l) => l.commit(),
            Self::Xdg(w) => w.commit(),
        }
    }
}

struct WaylandAppState {
    registry_state: RegistryState,
    compositor: CompositorState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    shell: ShellKind,
    viewport: Option<WpViewport>,
    _fractional_scale: Option<WpFractionalScaleV1>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    first_configure: bool,
    closed: bool,
    configured_logical_size: (u32, u32),
    last_pointer_pos: (f64, f64),
    modifiers: Modifiers,
    overlay_state: OverlayWindowState,
    pending_events: Vec<WaylandOverlayEvent>,
    pending_input_events: Vec<OverlayInputEvent>,
    shared_self_rect: Arc<Mutex<Option<ScreenRectPx>>>,
}

impl WaylandAppState {
    fn push_overlay_event(&mut self, ev: WaylandOverlayEvent) {
        self.pending_input_events
            .push(OverlayInputEvent::from(ev.clone()));
        self.pending_events.push(ev);
    }

    fn apply_input_region(&self) {
        let surface = self.shell.wl_surface();
        match self.overlay_state.effective_input_region_log() {
            None => {
                if let Ok(empty_region) = Region::new(&self.compositor) {
                    surface.set_input_region(Some(empty_region.wl_region()));
                }
            }
            Some(_) => {
                // `None` resets the Wayland input region to accept pointer input across the full surface.
                surface.set_input_region(None);
            }
        }
    }

    fn apply_layer_geometry(&mut self) {
        let (eff_w, eff_h) = self.overlay_state.effective_logical_size();
        self.configured_logical_size = (eff_w, eff_h);
        if let Some(vp) = &self.viewport {
            vp.set_destination(eff_w as i32, eff_h as i32);
        }
        match &self.shell {
            ShellKind::Layer(layer) => {
                let anchor = match self.overlay_state.config.edge {
                    DockEdge::Left => Anchor::TOP | Anchor::LEFT,
                    DockEdge::Right => Anchor::TOP | Anchor::RIGHT,
                };
                let m = self.overlay_state.config.margin_px;
                layer.set_anchor(anchor);
                layer.set_margin(m, m, m, m);
                layer.set_size(eff_w, eff_h);
                let interactivity = match self.overlay_state.effective_keyboard_policy() {
                    KeyboardFocusPolicy::None => KeyboardInteractivity::None,
                    KeyboardFocusPolicy::OnDemand => KeyboardInteractivity::OnDemand,
                };
                layer.set_keyboard_interactivity(interactivity);
            }
            ShellKind::Xdg(window) => {
                window.set_min_size(Some((eff_w, eff_h)));
            }
        }
        self.apply_input_region();
        self.shell.commit();
        *self.shared_self_rect.lock() = self.overlay_state.self_screen_rect_px();
    }
}

/// Live Wayland floating overlay implementing [`PlatformOverlay`].
pub struct WaylandOverlay {
    caps: PlatformCapabilities,
    conn: Connection,
    event_queue: EventQueue<WaylandAppState>,
    state: WaylandAppState,
    pool: SlotPool,
    shared_self_rect: Arc<Mutex<Option<ScreenRectPx>>>,
}

impl WaylandOverlay {
    /// Connects to the Wayland compositor, binds `zwlr_layer_shell_v1` (or falls back
    /// to `xdg_toplevel` on GNOME Mutter), configures `wp_fractional_scale_manager_v1`
    /// and `wp_viewporter`, and performs the initial surface commit.
    pub fn connect(
        mut caps: PlatformCapabilities,
        config: OverlayConfig,
        shared_self_rect: Option<Arc<Mutex<Option<ScreenRectPx>>>>,
    ) -> Result<Self> {
        let conn = Connection::connect_to_env().map_err(|e| {
            LexiGameError::OsPlatform(format!("Wayland Connection::connect_to_env failed: {e}"))
        })?;
        let (globals, mut event_queue): (GlobalList, EventQueue<WaylandAppState>) =
            registry_queue_init(&conn).map_err(|e| {
                LexiGameError::OsPlatform(format!("Wayland registry_queue_init failed: {e}"))
            })?;
        let qh = event_queue.handle();

        let compositor = CompositorState::bind(&globals, &qh)
            .map_err(|e| LexiGameError::OsPlatform(format!("wl_compositor unavailable: {e}")))?;
        let shm = Shm::bind(&globals, &qh)
            .map_err(|e| LexiGameError::OsPlatform(format!("wl_shm unavailable: {e}")))?;

        let surface = compositor.create_surface(&qh);
        let shared_self_rect = shared_self_rect.unwrap_or_else(|| Arc::new(Mutex::new(None)));

        let (shell, session_type) = match LayerShell::bind(&globals, &qh) {
            Ok(layer_shell) => {
                let layer = layer_shell.create_layer_surface(
                    &qh,
                    surface,
                    Layer::Overlay,
                    Some("lexigame"),
                    None,
                );
                layer.set_exclusive_zone(-1);
                (ShellKind::Layer(layer), SessionType::WaylandLayerShell)
            }
            Err(_) => {
                let xdg_shell = XdgShell::bind(&globals, &qh).map_err(|e| {
                    LexiGameError::OsPlatform(format!(
                        "neither zwlr_layer_shell_v1 nor xdg_wm_base available: {e}"
                    ))
                })?;
                let window = xdg_shell.create_window(surface, WindowDecorations::None, &qh);
                window.set_app_id(APP_ID);
                window.set_title("LexiGame");
                (ShellKind::Xdg(window), SessionType::WaylandXdg)
            }
        };

        caps.session_type = session_type;
        let is_layer = session_type == SessionType::WaylandLayerShell;
        caps.supports_noactivate = is_layer;
        caps.supports_click_through = is_layer;

        let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
        let viewport = viewporter
            .as_ref()
            .map(|vp| vp.get_viewport(shell.wl_surface(), &qh, ()));

        let frac_mgr: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
        let fractional_scale = frac_mgr
            .as_ref()
            .map(|mgr| mgr.get_fractional_scale(shell.wl_surface(), &qh, ()));

        let overlay_state = OverlayWindowState::new(session_type, config);
        let (eff_w, eff_h) = overlay_state.effective_logical_size();
        let initial_pool_bytes = (eff_w as usize * 2).max(64) * (eff_h as usize * 2).max(64) * 4;
        let pool = SlotPool::new(initial_pool_bytes, &shm)
            .map_err(|e| LexiGameError::OsPlatform(format!("Wayland SlotPool init failed: {e}")))?;

        let mut app_state = WaylandAppState {
            registry_state: RegistryState::new(&globals),
            compositor,
            seat_state: SeatState::new(&globals, &qh),
            output_state: OutputState::new(&globals, &qh),
            shm,
            shell,
            viewport,
            _fractional_scale: fractional_scale,
            keyboard: None,
            pointer: None,
            first_configure: true,
            closed: false,
            configured_logical_size: (eff_w, eff_h),
            last_pointer_pos: (0.0, 0.0),
            modifiers: Modifiers::default(),
            overlay_state,
            pending_events: Vec::new(),
            pending_input_events: Vec::new(),
            shared_self_rect: Arc::clone(&shared_self_rect),
        };

        app_state.apply_layer_geometry();
        let _ = event_queue.roundtrip(&mut app_state);

        Ok(Self {
            caps,
            conn,
            event_queue,
            state: app_state,
            pool,
            shared_self_rect,
        })
    }

    fn dispatch_nonblocking(&mut self) -> Result<()> {
        self.conn
            .flush()
            .map_err(|e| LexiGameError::OsPlatform(format!("Wayland flush failed: {e}")))?;
        self.event_queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| LexiGameError::OsPlatform(format!("Wayland dispatch failed: {e}")))?;
        if let Some(guard) = self.conn.prepare_read() {
            let _ = guard.read();
            self.event_queue
                .dispatch_pending(&mut self.state)
                .map_err(|e| LexiGameError::OsPlatform(format!("Wayland dispatch failed: {e}")))?;
        }
        Ok(())
    }

    /// Dispatches pending Wayland events non-blockingly and drains queued [`WaylandOverlayEvent`]s.
    pub fn poll_events(&mut self) -> Result<Vec<WaylandOverlayEvent>> {
        self.dispatch_nonblocking()?;
        self.state.pending_input_events.clear();
        Ok(std::mem::take(&mut self.state.pending_events))
    }

    /// Drains pending events converted directly to platform-neutral [`OverlayInputEvent`]s,
    /// including keyboard/text events when `TextInputActive` focus is active.
    pub fn poll_input_events(&mut self) -> Result<Vec<OverlayInputEvent>> {
        self.dispatch_nonblocking()?;
        self.state.pending_events.clear();
        Ok(std::mem::take(&mut self.state.pending_input_events))
    }

    /// Returns the shared physical overlay rect handle for monitor-level capture masking.
    pub fn shared_self_rect(&self) -> Arc<Mutex<Option<ScreenRectPx>>> {
        Arc::clone(&self.shared_self_rect)
    }

    /// Current fractional DPI scale factor (`physical_px / logical_px`).
    pub fn dpi_scale(&self) -> f64 {
        self.state.overlay_state.dpi_scale()
    }

    /// Current target physical buffer dimensions `(width_px, height_px)`.
    pub fn target_physical_size(&self) -> (u32, u32) {
        self.state.overlay_state.effective_physical_size()
    }

    /// Exposes the underlying state machine for inspection.
    pub fn overlay_state(&self) -> &OverlayWindowState {
        &self.state.overlay_state
    }

    pub fn is_closed(&self) -> bool {
        self.state.closed
    }
}

impl PlatformOverlay for WaylandOverlay {
    fn capabilities(&self) -> &PlatformCapabilities {
        &self.caps
    }

    fn set_click_through(&mut self, locked: bool) -> Result<()> {
        self.state.overlay_state.set_click_through(locked);
        self.state.apply_input_region();
        self.state.shell.commit();
        let _ = self.conn.flush();
        Ok(())
    }

    fn set_input_focus(&mut self, mode: OverlayMode) -> Result<()> {
        self.state.overlay_state.set_input_focus(mode);
        if let ShellKind::Layer(layer) = &self.state.shell {
            let interactivity = match self.state.overlay_state.effective_keyboard_policy() {
                KeyboardFocusPolicy::None => KeyboardInteractivity::None,
                KeyboardFocusPolicy::OnDemand => KeyboardInteractivity::OnDemand,
            };
            layer.set_keyboard_interactivity(interactivity);
            layer.commit();
            let _ = self.conn.flush();
        }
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
            .overlay_state
            .set_dock_state(state, edge, width_log, height_log);
        self.state.apply_layer_geometry();
        let _ = self.conn.flush();
        Ok(())
    }

    fn self_screen_rect_px(&self) -> Option<ScreenRectPx> {
        self.state.overlay_state.self_screen_rect_px()
    }

    fn present_rgba(&mut self, width: u32, height: u32, rgba_bytes: &[u8]) -> Result<()> {
        validate_rgba_or_bgra_len(width, height, rgba_bytes)?;
        if width == 0 || height == 0 {
            return Ok(());
        }

        let stride = (width as i32) * 4;
        let (buffer, canvas) = self
            .pool
            .create_buffer(
                width as i32,
                height as i32,
                stride,
                wl_shm::Format::Argb8888,
            )
            .map_err(|e| {
                LexiGameError::OsPlatform(format!("Wayland SlotPool create_buffer failed: {e}"))
            })?;
        rgba8_to_premultiplied_argb8888(rgba_bytes, canvas);

        let (log_w, log_h) = self.state.overlay_state.effective_logical_size();
        let surface = self.state.shell.wl_surface();
        if let Some(vp) = &self.state.viewport {
            vp.set_source(0.0, 0.0, width as f64, height as f64);
            vp.set_destination(log_w as i32, log_h as i32);
        }
        surface.damage_buffer(0, 0, width as i32, height as i32);
        buffer
            .attach_to(surface)
            .map_err(|e| LexiGameError::OsPlatform(format!("Wayland buffer attach failed: {e}")))?;
        surface.commit();
        let _ = self.conn.flush();
        Ok(())
    }

    fn poll_events(&mut self) -> Result<Vec<OverlayInputEvent>> {
        self.poll_input_events()
    }
}

impl CompositorHandler for WaylandAppState {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if self._fractional_scale.is_none() && new_factor > 0 {
            let scale_120 = (new_factor as u32) * 120;
            self.overlay_state.set_fractional_scale_120(scale_120);
            *self.shared_self_rect.lock() = self.overlay_state.self_screen_rect_px();
            self.push_overlay_event(WaylandOverlayEvent::FractionalScaleChanged {
                scale_120,
                dpi_scale: self.overlay_state.dpi_scale(),
            });
        }
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for WaylandAppState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(info) = self.output_state.info(&output) {
            if let Some((w, h)) = info.logical_size {
                let origin = info.logical_position.unwrap_or((0, 0));
                self.overlay_state
                    .set_monitor_geometry_log(origin, (w.max(1) as u32, h.max(1) as u32));
                *self.shared_self_rect.lock() = self.overlay_state.self_screen_rect_px();
            }
        }
    }

    fn update_output(
        &mut self,
        conn: &Connection,
        qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.new_output(conn, qh, output);
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for WaylandAppState {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _layer: &LayerSurface) {
        self.closed = true;
        self.push_overlay_event(WaylandOverlayEvent::CloseRequested);
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let (def_w, def_h) = self.overlay_state.effective_logical_size();
        let w = NonZeroU32::new(configure.new_size.0).map_or(def_w, NonZeroU32::get);
        let h = NonZeroU32::new(configure.new_size.1).map_or(def_h, NonZeroU32::get);
        self.configured_logical_size = (w, h);
        self.first_configure = false;
        if let Some(vp) = &self.viewport {
            vp.set_destination(w as i32, h as i32);
        }
        *self.shared_self_rect.lock() = self.overlay_state.self_screen_rect_px();
        self.push_overlay_event(WaylandOverlayEvent::Configured {
            width_log: w,
            height_log: h,
        });
    }
}

impl WindowHandler for WaylandAppState {
    fn request_close(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _window: &Window) {
        self.closed = true;
        self.push_overlay_event(WaylandOverlayEvent::CloseRequested);
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _window: &Window,
        configure: WindowConfigure,
        _serial: u32,
    ) {
        let (def_w, def_h) = self.overlay_state.effective_logical_size();
        let w = configure.new_size.0.map_or(def_w, NonZeroU32::get);
        let h = configure.new_size.1.map_or(def_h, NonZeroU32::get);
        self.configured_logical_size = (w, h);
        self.first_configure = false;
        if let Some(vp) = &self.viewport {
            vp.set_destination(w as i32, h as i32);
        }
        self.push_overlay_event(WaylandOverlayEvent::Configured {
            width_log: w,
            height_log: h,
        });
    }
}

impl SeatHandler for WaylandAppState {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            if let Ok(kbd) = self.seat_state.get_keyboard(qh, &seat, None) {
                self.keyboard = Some(kbd);
            }
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            if let Ok(ptr) = self.seat_state.get_pointer(qh, &seat) {
                self.pointer = Some(ptr);
            }
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard {
            if let Some(kbd) = self.keyboard.take() {
                kbd.release();
            }
        }
        if capability == Capability::Pointer {
            if let Some(ptr) = self.pointer.take() {
                ptr.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for WaylandAppState {
    fn enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
        _raw: &[u32],
        _keysyms: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        self.push_key_event(event, true, false);
    }

    fn repeat_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        self.push_key_event(event, true, true);
    }

    fn release_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        self.push_key_event(event, false, false);
    }

    fn update_modifiers(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        modifiers: Modifiers,
        _raw_modifiers: RawModifiers,
        _layout: u32,
    ) {
        self.modifiers = modifiers;
        let peek = modifiers.alt;
        if self.overlay_state.modifier_peek_active != peek {
            self.overlay_state.set_modifier_peek(peek);
            self.apply_input_region();
            self.shell.commit();
            self.push_overlay_event(WaylandOverlayEvent::ModifierPeekChanged(peek));
        }
    }
}

impl WaylandAppState {
    fn push_key_event(&mut self, event: KeyEvent, pressed: bool, repeat: bool) {
        let ctrl = self.modifiers.ctrl;
        let shift = self.modifiers.shift;
        let alt = self.modifiers.alt;
        let (code, fallback_text) = keysym_to_code_and_text(event.keysym.raw(), ctrl, alt);
        if let Some(code) = code {
            self.pending_input_events.push(OverlayInputEvent::Key {
                code,
                pressed,
                repeat,
                ctrl,
                shift,
                alt,
            });
        }
        if pressed && !ctrl && !alt && self.overlay_state.input_mode == OverlayMode::TextInputActive
        {
            let text = event
                .utf8
                .as_deref()
                .and_then(filter_text_input)
                .or_else(|| fallback_text.as_deref().and_then(filter_text_input));
            if let Some(text) = text {
                self.pending_input_events
                    .push(OverlayInputEvent::TextInput(text));
            }
        }
    }
}

impl PointerHandler for WaylandAppState {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for ev in events {
            if &ev.surface != self.shell.wl_surface() {
                continue;
            }
            self.last_pointer_pos = ev.position;
            match ev.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    self.push_overlay_event(WaylandOverlayEvent::PointerMotion {
                        x_log: ev.position.0,
                        y_log: ev.position.1,
                    });
                }
                PointerEventKind::Press { button, .. } => {
                    self.push_overlay_event(WaylandOverlayEvent::PointerButton {
                        button,
                        pressed: true,
                        x_log: ev.position.0,
                        y_log: ev.position.1,
                    });
                }
                PointerEventKind::Release { button, .. } => {
                    self.push_overlay_event(WaylandOverlayEvent::PointerButton {
                        button,
                        pressed: false,
                        x_log: ev.position.0,
                        y_log: ev.position.1,
                    });
                }
                PointerEventKind::Axis {
                    horizontal,
                    vertical,
                    ..
                } => {
                    self.push_overlay_event(WaylandOverlayEvent::PointerScroll {
                        vertical: vertical.absolute,
                        horizontal: horizontal.absolute,
                    });
                }
                PointerEventKind::Leave { .. } => {}
            }
        }
    }
}

impl ShmHandler for WaylandAppState {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl Dispatch<WpViewporter, ()> for WaylandAppState {
    fn event(
        _: &mut Self,
        _: &WpViewporter,
        _: wp_viewporter::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpViewport, ()> for WaylandAppState {
    fn event(
        _: &mut Self,
        _: &WpViewport,
        _: wp_viewport::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpFractionalScaleManagerV1, ()> for WaylandAppState {
    fn event(
        _: &mut Self,
        _: &WpFractionalScaleManagerV1,
        _: wp_fractional_scale_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for WaylandAppState {
    fn event(
        state: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.overlay_state.set_fractional_scale_120(scale);
            *state.shared_self_rect.lock() = state.overlay_state.self_screen_rect_px();
            state.push_overlay_event(WaylandOverlayEvent::FractionalScaleChanged {
                scale_120: scale,
                dpi_scale: state.overlay_state.dpi_scale(),
            });
        }
    }
}

delegate_registry!(WaylandAppState);

impl ProvidesRegistryState for WaylandAppState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(WaylandAppState);

// Keep `zwlr_layer_shell_v1` referenced cleanly for protocol version checks.
const _: u32 = zwlr_layer_shell_v1::REQ_GET_LAYER_SURFACE_SINCE;
