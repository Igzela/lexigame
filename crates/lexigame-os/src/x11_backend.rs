//! Linux X11 backend (`x11rb 0.14`):
//! - `X11Overlay`: `_NET_WM_STATE_ABOVE`, `_NET_WM_WINDOW_TYPE_UTILITY`,
//!   `WM_HINTS` (`InputHint = false`), `XFixesSetWindowShapeRegion` (`ShapeInput`),
//!   and `softbuffer` / `PutImage` presentation.
//! - `X11CaptureBackend`: MIT-SHM `XShmGetImage` (with `GetImage` fallback) + self-exclusion ROI masking.
//! - `X11HotkeyRouter`: `XInput2` `XI_RawKeyPress` + `XGrabKey` (`0`/`Lock`/`Mod2`/`Lock|Mod2`) + `UdsCtlServer`.

use std::ffi::c_void;
use std::num::NonZeroU32;
use std::os::fd::AsRawFd;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use lexigame_types::{
    CaptureBackend, CaptureFrame, CaptureStatus, CtlCommand, DockEdge, DockState, HotkeyAction,
    HotkeyRouter, LexiGameError, NormalizedRect, OverlayConfig, OverlayInputEvent, OverlayMode,
    PlatformCapabilities, PlatformOverlay, Result, ScreenRectPx, SessionType, SourceMode, APP_ID,
};
use parking_lot::Mutex;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, WindowHandle, XcbDisplayHandle, XcbWindowHandle,
};
use x11rb::connection::Connection;
use x11rb::properties::WmHints;
use x11rb::protocol::shm;
use x11rb::protocol::xfixes;
use x11rb::protocol::xinput;
use x11rb::protocol::xproto::{
    self, AtomEnum, ConnectionExt as _, EventMask, GrabMode, KeyButMask, ModMask,
};
use x11rb::protocol::{shape, Event};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::xcb_ffi::XCBConnection;

use crate::ipc::unix_uds::UdsCtlServer;
use crate::overlay_state::{
    filter_text_input, keysym_to_code_and_text, x11_button_to_index, OverlayWindowState,
};
use crate::pixel::{
    apply_self_exclusion_mask, crop_bgra8, strided_bgra_to_tight_bgra8, validate_rgba_or_bgra_len,
};
use crate::softbuffer_surface::SoftbufferSurface;

/// Returns the 4 NumLock (`Mod2`) and CapsLock (`Lock`) modifier mask permutations
/// required by `XGrabKey` (`os-compatibility.md` §3.2).
pub fn x11_lock_mask_permutations(base: ModMask) -> [ModMask; 4] {
    [
        base,
        base | ModMask::LOCK,
        base | ModMask::M2,
        base | ModMask::LOCK | ModMask::M2,
    ]
}

/// Strips `Lock` (`CapsLock`) and `Mod2` (`NumLock`) bits from an X11 modifier mask.
pub fn normalize_x11_mod_mask(raw_state: u16) -> u16 {
    raw_state & !(u16::from(ModMask::LOCK) | u16::from(ModMask::M2))
}

#[derive(Clone)]
struct XcbRawDisplay {
    ptr: NonNull<c_void>,
    screen: i32,
}

unsafe impl Send for XcbRawDisplay {}
unsafe impl Sync for XcbRawDisplay {}

impl HasDisplayHandle for XcbRawDisplay {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        let raw = XcbDisplayHandle::new(Some(self.ptr), self.screen);
        Ok(unsafe { DisplayHandle::borrow_raw(RawDisplayHandle::Xcb(raw)) })
    }
}

#[derive(Clone, Copy)]
struct XcbRawWindow {
    window: NonZeroU32,
    visual_id: Option<NonZeroU32>,
}

impl HasWindowHandle for XcbRawWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let mut raw = XcbWindowHandle::new(self.window);
        raw.visual_id = self.visual_id;
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Xcb(raw)) })
    }
}

enum X11Conn {
    Xcb(Arc<XCBConnection>),
    Rust(Arc<RustConnection>),
}

macro_rules! with_x11_conn {
    ($conn:expr, |$c:ident| $body:expr) => {
        match $conn {
            X11Conn::Xcb($c) => {
                let $c = $c.as_ref();
                $body
            }
            X11Conn::Rust($c) => {
                let $c = $c.as_ref();
                $body
            }
        }
    };
}

impl X11Conn {
    fn connect() -> Result<(Self, usize)> {
        if let Ok((conn, screen)) = XCBConnection::connect(None) {
            return Ok((Self::Xcb(Arc::new(conn)), screen));
        }
        let (conn, screen) = RustConnection::connect(None)
            .map_err(|e| LexiGameError::OsPlatform(format!("X11 connection failed: {e}")))?;
        Ok((Self::Rust(Arc::new(conn)), screen))
    }

    fn setup(&self) -> &xproto::Setup {
        with_x11_conn!(self, |c| c.setup())
    }

    fn wait_for_event(&self) -> std::result::Result<Event, x11rb::errors::ConnectionError> {
        with_x11_conn!(self, |c| c.wait_for_event())
    }
}

/// X11 floating companion overlay (`x11rb 0.14`).
pub struct X11Overlay {
    caps: PlatformCapabilities,
    conn: X11Conn,
    screen_num: usize,
    window: u32,
    depth: u8,
    gc: u32,
    xfixes_available: bool,
    softbuffer_surface: Option<SoftbufferSurface<XcbRawDisplay, XcbRawWindow>>,
    keymap: Option<(u8, u8, Vec<u32>)>,
    state: OverlayWindowState,
    shared_self_rect: Arc<Mutex<Option<ScreenRectPx>>>,
}

impl X11Overlay {
    pub fn connect(
        mut caps: PlatformCapabilities,
        config: OverlayConfig,
        shared_self_rect: Option<Arc<Mutex<Option<ScreenRectPx>>>>,
    ) -> Result<Self> {
        let (conn, screen_num) = X11Conn::connect()?;
        let (root, root_w, root_h, root_depth, root_visual, black_pixel, win, gc) =
            with_x11_conn!(&conn, |c| {
                let screen = &c.setup().roots[screen_num];
                let root = screen.root;
                let root_w = screen.width_in_pixels.max(1) as u32;
                let root_h = screen.height_in_pixels.max(1) as u32;
                let depth = screen.root_depth;
                let visual = screen.root_visual;
                let black_pixel = screen.black_pixel;
                let win = c
                    .generate_id()
                    .map_err(|e| LexiGameError::OsPlatform(format!("X11 generate_id: {e}")))?;
                let gc = c
                    .generate_id()
                    .map_err(|e| LexiGameError::OsPlatform(format!("X11 generate_id gc: {e}")))?;
                Ok::<_, LexiGameError>((root, root_w, root_h, depth, visual, black_pixel, win, gc))
            })?;

        let mut state = OverlayWindowState::new(SessionType::X11, config);
        state.set_monitor_geometry_log((0, 0), (root_w, root_h));
        let bounds = state
            .self_screen_rect_px()
            .unwrap_or_else(|| ScreenRectPx::new(16, 16, 400, 540));

        let depth = root_depth;
        let visual = root_visual;

        let xfixes_available = with_x11_conn!(&conn, |c| {
            c.create_window(
                depth,
                win,
                root,
                bounds.x as i16,
                bounds.y as i16,
                bounds.w.max(1) as u16,
                bounds.h.max(1) as u16,
                0,
                xproto::WindowClass::INPUT_OUTPUT,
                visual,
                &xproto::CreateWindowAux::new()
                    .background_pixel(black_pixel)
                    .border_pixel(black_pixel)
                    .event_mask(
                        EventMask::EXPOSURE
                            | EventMask::STRUCTURE_NOTIFY
                            | EventMask::POINTER_MOTION
                            | EventMask::BUTTON_PRESS
                            | EventMask::BUTTON_RELEASE
                            | EventMask::KEY_PRESS
                            | EventMask::KEY_RELEASE,
                    ),
            )
            .map_err(|e| LexiGameError::OsPlatform(format!("X11 create_window: {e}")))?;

            c.create_gc(gc, win, &xproto::CreateGCAux::new())
                .map_err(|e| LexiGameError::OsPlatform(format!("X11 create_gc: {e}")))?;

            let wm_class = format!("lexigame\0{APP_ID}\0");
            let _ = c.change_property8(
                xproto::PropMode::REPLACE,
                win,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                wm_class.as_bytes(),
            );

            let hints = WmHints {
                input: Some(false),
                ..WmHints::new()
            };
            let _ = hints.set(c, win);

            if let (Ok(net_wm_type), Ok(utility_type)) = (
                intern_atom(c, b"_NET_WM_WINDOW_TYPE"),
                intern_atom(c, b"_NET_WM_WINDOW_TYPE_UTILITY"),
            ) {
                let _ = c.change_property32(
                    xproto::PropMode::REPLACE,
                    win,
                    net_wm_type,
                    AtomEnum::ATOM,
                    &[utility_type],
                );
            }

            if let (Ok(net_wm_state), Ok(above), Ok(skip_tb), Ok(skip_pg)) = (
                intern_atom(c, b"_NET_WM_STATE"),
                intern_atom(c, b"_NET_WM_STATE_ABOVE"),
                intern_atom(c, b"_NET_WM_STATE_SKIP_TASKBAR"),
                intern_atom(c, b"_NET_WM_STATE_SKIP_PAGER"),
            ) {
                let _ = c.change_property32(
                    xproto::PropMode::REPLACE,
                    win,
                    net_wm_state,
                    AtomEnum::ATOM,
                    &[above, skip_tb, skip_pg],
                );
            }

            if let Ok(user_time) = intern_atom(c, b"_NET_WM_USER_TIME") {
                let _ = c.change_property32(
                    xproto::PropMode::REPLACE,
                    win,
                    user_time,
                    AtomEnum::CARDINAL,
                    &[0],
                );
            }

            let xfixes_ok = xfixes::query_version(c, 4, 0)
                .ok()
                .and_then(|ck| ck.reply().ok())
                .is_some();

            let _ = c.map_window(win);
            let _ = c.flush();
            Ok::<_, LexiGameError>(xfixes_ok)
        })?;

        let softbuffer_surface = match &conn {
            X11Conn::Xcb(xcb) => {
                let raw_ptr = xcb.get_raw_xcb_connection().cast::<c_void>();
                NonNull::new(raw_ptr).and_then(|ptr| {
                    let nz_win = NonZeroU32::new(win)?;
                    let disp = Arc::new(XcbRawDisplay {
                        ptr,
                        screen: screen_num as i32,
                    });
                    let wnd = XcbRawWindow {
                        window: nz_win,
                        visual_id: NonZeroU32::new(visual),
                    };
                    SoftbufferSurface::new(disp, wnd).ok()
                })
            }
            X11Conn::Rust(_) => None,
        };

        caps.session_type = SessionType::X11;
        caps.supports_noactivate = true;
        caps.supports_click_through = xfixes_available;
        caps.supports_self_exclusion = true;

        let shared_self_rect = shared_self_rect.unwrap_or_else(|| Arc::new(Mutex::new(None)));
        *shared_self_rect.lock() = state.self_screen_rect_px();

        let keymap = with_x11_conn!(&conn, |c| {
            let setup = c.setup();
            let min_kc = setup.min_keycode;
            let count = setup.max_keycode.saturating_sub(min_kc).saturating_add(1);
            c.get_keyboard_mapping(min_kc, count)
                .ok()
                .and_then(|ck| ck.reply().ok())
                .map(|m| (min_kc, m.keysyms_per_keycode, m.keysyms))
        });

        let overlay = Self {
            caps,
            conn,
            screen_num,
            window: win,
            depth,
            gc,
            xfixes_available,
            softbuffer_surface,
            keymap,
            state,
            shared_self_rect,
        };
        if overlay.state.config.click_through {
            let _ = overlay.apply_xfixes_click_through(true);
        }
        Ok(overlay)
    }

    pub fn shared_self_rect(&self) -> Arc<Mutex<Option<ScreenRectPx>>> {
        Arc::clone(&self.shared_self_rect)
    }

    fn lookup_keysym(&self, keycode: u8, state: KeyButMask) -> Option<u32> {
        let (min_kc, per_kc, syms) = self.keymap.as_ref()?;
        let per_kc = *per_kc as usize;
        if per_kc == 0 || keycode < *min_kc {
            return None;
        }
        let row = (keycode - *min_kc) as usize;
        let base = row.checked_mul(per_kc)?;
        let shift = (u16::from(state) & u16::from(KeyButMask::SHIFT)) != 0;
        let col = if shift && per_kc > 1 { 1 } else { 0 };
        let sym = syms.get(base + col).copied().unwrap_or(0);
        if sym != 0 {
            Some(sym)
        } else {
            syms.get(base).copied().filter(|&s| s != 0)
        }
    }

    fn push_x11_key_event(
        &self,
        ev: xproto::KeyPressEvent,
        pressed: bool,
        out: &mut Vec<OverlayInputEvent>,
    ) {
        let state_bits = u16::from(ev.state);
        let ctrl = (state_bits & u16::from(KeyButMask::CONTROL)) != 0;
        let shift = (state_bits & u16::from(KeyButMask::SHIFT)) != 0;
        let alt = (state_bits & u16::from(KeyButMask::MOD1)) != 0;
        if let Some(ks) = self.lookup_keysym(ev.detail, ev.state) {
            let (code, text) = keysym_to_code_and_text(ks, ctrl, alt);
            if let Some(code) = code {
                out.push(OverlayInputEvent::Key {
                    code,
                    pressed,
                    repeat: false,
                    ctrl,
                    shift,
                    alt,
                });
            }
            if pressed && !ctrl && !alt && self.state.input_mode == OverlayMode::TextInputActive {
                if let Some(cleaned) = text.as_deref().and_then(filter_text_input) {
                    out.push(OverlayInputEvent::TextInput(cleaned));
                }
            }
        }
    }

    fn apply_xfixes_click_through(&self, locked: bool) -> Result<()> {
        if !self.xfixes_available {
            return Ok(());
        }
        with_x11_conn!(&self.conn, |c| {
            if locked {
                let region = c
                    .generate_id()
                    .map_err(|e| LexiGameError::OsPlatform(format!("XFixes generate_id: {e}")))?;
                xfixes::create_region(c, region, &[])
                    .map_err(|e| LexiGameError::OsPlatform(format!("XFixes create_region: {e}")))?;
                xfixes::set_window_shape_region(c, self.window, shape::SK::INPUT, 0, 0, region)
                    .map_err(|e| {
                        LexiGameError::OsPlatform(format!("XFixes set_window_shape_region: {e}"))
                    })?;
                let _ = xfixes::destroy_region(c, region);
            } else {
                // Region 0 (None) resets input region back to full window bounding rectangle.
                xfixes::set_window_shape_region(c, self.window, shape::SK::INPUT, 0, 0, 0u32)
                    .map_err(|e| {
                        LexiGameError::OsPlatform(format!("XFixes reset shape region: {e}"))
                    })?;
            }
            let _ = c.flush();
            Ok(())
        })
    }
}

impl Drop for X11Overlay {
    fn drop(&mut self) {
        with_x11_conn!(&self.conn, |c| {
            let _ = c.free_gc(self.gc);
            let _ = c.destroy_window(self.window);
            let _ = c.flush();
        });
    }
}

impl PlatformOverlay for X11Overlay {
    fn capabilities(&self) -> &PlatformCapabilities {
        &self.caps
    }

    fn set_click_through(&mut self, locked: bool) -> Result<()> {
        self.state.set_click_through(locked);
        self.apply_xfixes_click_through(self.state.effective_click_through())
    }

    fn set_input_focus(&mut self, mode: OverlayMode) -> Result<()> {
        self.state.set_input_focus(mode);
        let hints = WmHints {
            input: Some(mode == OverlayMode::TextInputActive),
            ..WmHints::new()
        };
        with_x11_conn!(&self.conn, |c| {
            hints
                .set(c, self.window)
                .map_err(|e| LexiGameError::OsPlatform(format!("X11 set WM_HINTS: {e}")))?;
            let _ = c.flush();
            Ok(())
        })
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
        if let Some(rect) = self.state.self_screen_rect_px() {
            with_x11_conn!(&self.conn, |c| {
                let _ = c.configure_window(
                    self.window,
                    &xproto::ConfigureWindowAux::new()
                        .x(rect.x)
                        .y(rect.y)
                        .width(rect.w.max(1))
                        .height(rect.h.max(1)),
                );
                let _ = c.flush();
            });
            *self.shared_self_rect.lock() = Some(rect);
        }
        Ok(())
    }

    fn self_screen_rect_px(&self) -> Option<ScreenRectPx> {
        self.state.self_screen_rect_px()
    }

    fn present_rgba(&mut self, width: u32, height: u32, rgba_bytes: &[u8]) -> Result<()> {
        validate_rgba_or_bgra_len(width, height, rgba_bytes)?;
        if width == 0 || height == 0 {
            return Ok(());
        }
        if let Some(sb) = &mut self.softbuffer_surface {
            return sb.present_rgba(width, height, rgba_bytes);
        }

        // Pure-Rust fallback when `libxcb` isn't available for softbuffer: `PutImage` ZPixmap BGRX.
        let mut bgrx = vec![255u8; rgba_bytes.len()];
        for (src, dst) in rgba_bytes.chunks_exact(4).zip(bgrx.chunks_exact_mut(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        let _ = self.screen_num;
        with_x11_conn!(&self.conn, |c| {
            c.put_image(
                xproto::ImageFormat::Z_PIXMAP,
                self.window,
                self.gc,
                width as u16,
                height as u16,
                0,
                0,
                0,
                self.depth,
                &bgrx,
            )
            .map_err(|e| LexiGameError::OsPlatform(format!("X11 put_image: {e}")))?;
            let _ = c.flush();
            Ok(())
        })
    }

    fn poll_events(&mut self) -> Result<Vec<OverlayInputEvent>> {
        let mut out = Vec::new();
        let dpi = self.state.dpi_scale().max(0.25);

        loop {
            let next = with_x11_conn!(&self.conn, |c| c.poll_for_event())
                .map_err(|e| LexiGameError::OsPlatform(format!("X11 poll_for_event: {e}")))?;
            let Some(event) = next else {
                break;
            };
            match event {
                Event::DestroyNotify(ev) if ev.window == self.window => {
                    out.push(OverlayInputEvent::CloseRequested);
                }
                Event::ConfigureNotify(ev) if ev.window == self.window => {
                    let width_log = ((ev.width as f64) / dpi).round().max(1.0) as u32;
                    let height_log = ((ev.height as f64) / dpi).round().max(1.0) as u32;
                    out.push(OverlayInputEvent::Configured {
                        width_log,
                        height_log,
                    });
                }
                Event::MotionNotify(ev) => {
                    out.push(OverlayInputEvent::PointerMoved {
                        x_log: (ev.event_x as f64) / dpi,
                        y_log: (ev.event_y as f64) / dpi,
                    });
                }
                Event::ButtonPress(ev) => match ev.detail {
                    4 => out.push(OverlayInputEvent::PointerScroll {
                        horizontal: 0.0,
                        vertical: 15.0,
                    }),
                    5 => out.push(OverlayInputEvent::PointerScroll {
                        horizontal: 0.0,
                        vertical: -15.0,
                    }),
                    6 => out.push(OverlayInputEvent::PointerScroll {
                        horizontal: 15.0,
                        vertical: 0.0,
                    }),
                    7 => out.push(OverlayInputEvent::PointerScroll {
                        horizontal: -15.0,
                        vertical: 0.0,
                    }),
                    btn => out.push(OverlayInputEvent::PointerButton {
                        button: x11_button_to_index(btn),
                        pressed: true,
                        x_log: (ev.event_x as f64) / dpi,
                        y_log: (ev.event_y as f64) / dpi,
                    }),
                },
                Event::ButtonRelease(ev) if !matches!(ev.detail, 4..=7) => {
                    out.push(OverlayInputEvent::PointerButton {
                        button: x11_button_to_index(ev.detail),
                        pressed: false,
                        x_log: (ev.event_x as f64) / dpi,
                        y_log: (ev.event_y as f64) / dpi,
                    });
                }
                Event::KeyPress(ev) => self.push_x11_key_event(ev, true, &mut out),
                Event::KeyRelease(ev) => self.push_x11_key_event(ev, false, &mut out),
                _ => {}
            }
        }
        Ok(out)
    }
}

fn intern_atom<C: Connection>(conn: &C, name: &[u8]) -> Result<u32> {
    let cookie = conn
        .intern_atom(false, name)
        .map_err(|e| LexiGameError::OsPlatform(format!("intern_atom request: {e}")))?;
    let reply = cookie
        .reply()
        .map_err(|e| LexiGameError::OsPlatform(format!("intern_atom reply: {e}")))?;
    Ok(reply.atom)
}

/// X11 MIT-SHM (`XShmGetImage`) capture backend with `xproto::get_image` fallback.
pub struct X11CaptureBackend {
    conn: Option<X11Conn>,
    screen_num: usize,
    shm_available: bool,
    status: CaptureStatus,
    source_mode: SourceMode,
    frame_counter: u64,
    dpi_scale: f64,
    self_overlay_rect: Arc<Mutex<Option<ScreenRectPx>>>,
}

impl X11CaptureBackend {
    pub fn new(dpi_scale: f64, self_overlay_rect: Arc<Mutex<Option<ScreenRectPx>>>) -> Self {
        Self {
            conn: None,
            screen_num: 0,
            shm_available: false,
            status: CaptureStatus::Idle,
            source_mode: SourceMode::SubtitleWatch,
            frame_counter: 0,
            dpi_scale: dpi_scale.max(0.25),
            self_overlay_rect,
        }
    }

    fn ensure_connected(&mut self) -> Result<()> {
        if self.conn.is_some() {
            return Ok(());
        }
        let (conn, screen_num) = X11Conn::connect()?;
        let shm_available = with_x11_conn!(&conn, |c| shm::query_version(c)
            .ok()
            .and_then(|ck| ck.reply().ok())
            .map(|r| r.shared_pixmaps || r.major_version >= 1)
            .unwrap_or(false));
        self.conn = Some(conn);
        self.screen_num = screen_num;
        self.shm_available = shm_available;
        Ok(())
    }

    fn grab_via_shm<C: Connection>(
        c: &C,
        root: u32,
        x: i16,
        y: i16,
        w: u16,
        h: u16,
    ) -> Result<Vec<u8>> {
        let byte_len = (w as usize) * (h as usize) * 4;
        let seg = c
            .generate_id()
            .map_err(|e| LexiGameError::Capture(format!("XShm generate_id: {e}")))?;
        let reply = shm::create_segment(c, seg, byte_len as u32, false)
            .map_err(|e| LexiGameError::Capture(format!("XShm create_segment: {e}")))?
            .reply()
            .map_err(|e| LexiGameError::Capture(format!("XShm create_segment reply: {e}")))?;

        let fd = reply.shm_fd;
        let res = (|| {
            let mmap_ptr = unsafe {
                libc_mmap(
                    std::ptr::null_mut(),
                    byte_len,
                    PROT_READ,
                    MAP_SHARED,
                    fd.as_raw_fd(),
                    0,
                )
            };
            if mmap_ptr == MAP_FAILED {
                return Err(LexiGameError::Capture(format!(
                    "XShm mmap failed: {}",
                    std::io::Error::last_os_error()
                )));
            }

            let get_res = shm::get_image(
                c,
                root,
                x,
                y,
                w,
                h,
                u32::MAX,
                u8::from(xproto::ImageFormat::Z_PIXMAP),
                seg,
                0,
            )
            .map_err(|e| LexiGameError::Capture(format!("XShm get_image: {e}")))
            .and_then(|ck| {
                ck.reply()
                    .map_err(|e| LexiGameError::Capture(format!("XShm get_image reply: {e}")))
            });

            let bytes = match get_res {
                Ok(_) => {
                    let slice =
                        unsafe { std::slice::from_raw_parts(mmap_ptr as *const u8, byte_len) };
                    strided_bgra_to_tight_bgra8(w as u32, h as u32, (w as usize) * 4, slice, true)
                }
                Err(err) => Err(err),
            };

            unsafe {
                let _ = libc_munmap(mmap_ptr, byte_len);
            }
            bytes
        })();

        let _ = shm::detach(c, seg);
        let _ = c.flush();
        res
    }
}

const PROT_READ: i32 = 1;
const MAP_SHARED: i32 = 1;
const MAP_FAILED: *mut c_void = !0usize as *mut c_void;

unsafe extern "C" {
    #[link_name = "mmap"]
    fn libc_mmap(
        addr: *mut c_void,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: i64,
    ) -> *mut c_void;
    #[link_name = "munmap"]
    fn libc_munmap(addr: *mut c_void, len: usize) -> i32;
}

#[async_trait]
impl CaptureBackend for X11CaptureBackend {
    fn name(&self) -> &'static str {
        if self.shm_available {
            "x11rb_xshm"
        } else {
            "x11rb_get_image"
        }
    }

    async fn start(
        &mut self,
        source_mode: SourceMode,
        _roi_norm: Option<NormalizedRect>,
    ) -> Result<()> {
        self.source_mode = source_mode;
        self.ensure_connected()?;
        self.status = CaptureStatus::Active;
        Ok(())
    }

    async fn grab_frame(&mut self, roi_norm: Option<NormalizedRect>) -> Result<CaptureFrame> {
        self.ensure_connected()?;
        let conn = self.conn.as_ref().expect("connected");
        let screen = &conn.setup().roots[self.screen_num];
        let root = screen.root;
        let root_w = screen.width_in_pixels.max(1) as u32;
        let root_h = screen.height_in_pixels.max(1) as u32;

        let crop_rect = match roi_norm {
            Some(r) => r.to_physical(root_w, root_h),
            None => ScreenRectPx::new(0, 0, root_w, root_h),
        };
        let x = crop_rect.x.clamp(0, root_w as i32) as i16;
        let y = crop_rect.y.clamp(0, root_h as i32) as i16;
        let w = crop_rect.w.min(root_w.saturating_sub(x as u32)).max(1) as u16;
        let h = crop_rect.h.min(root_h.saturating_sub(y as u32)).max(1) as u16;

        let bgra_bytes = with_x11_conn!(conn, |c| {
            if self.shm_available {
                match Self::grab_via_shm(c, root, x, y, w, h) {
                    Ok(bytes) => Ok(bytes),
                    Err(_) => {
                        let reply = c
                            .get_image(xproto::ImageFormat::Z_PIXMAP, root, x, y, w, h, u32::MAX)
                            .map_err(|e| LexiGameError::Capture(format!("X11 GetImage: {e}")))?
                            .reply()
                            .map_err(|e| {
                                LexiGameError::Capture(format!("X11 GetImage reply: {e}"))
                            })?;
                        let (_, cropped) = crop_bgra8(w as u32, h as u32, &reply.data, None)?;
                        Ok(cropped)
                    }
                }
            } else {
                let reply = c
                    .get_image(xproto::ImageFormat::Z_PIXMAP, root, x, y, w, h, u32::MAX)
                    .map_err(|e| LexiGameError::Capture(format!("X11 GetImage: {e}")))?
                    .reply()
                    .map_err(|e| LexiGameError::Capture(format!("X11 GetImage reply: {e}")))?;
                strided_bgra_to_tight_bgra8(w as u32, h as u32, (w as usize) * 4, &reply.data, true)
            }
        })?;

        self.frame_counter += 1;
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let mut frame = CaptureFrame {
            frame_id: self.frame_counter,
            timestamp_ms: ts_ms,
            source_mode: self.source_mode,
            monitor_id: format!("x11:screen:{}", self.screen_num),
            dpi_scale: self.dpi_scale,
            screen_rect_px: ScreenRectPx::new(x as i32, y as i32, w as u32, h as u32),
            width: w as u32,
            height: h as u32,
            bgra_bytes,
        };

        let self_rect = *self.self_overlay_rect.lock();
        apply_self_exclusion_mask(&mut frame, self_rect);

        self.status = if frame.is_near_black() {
            CaptureStatus::DrmBlackFrame
        } else {
            CaptureStatus::Active
        };
        Ok(frame)
    }

    async fn stop(&mut self) -> Result<()> {
        self.status = CaptureStatus::Idle;
        Ok(())
    }

    fn status(&self) -> CaptureStatus {
        self.status
    }

    fn restore_token(&self) -> Option<&str> {
        None
    }
}

/// X11 global hotkey router (`XInput2` `XI_RawKeyPress` + `XGrabKey` with `Mod2`/`Lock` masked + `UdsCtlServer`).
pub struct X11HotkeyRouter {
    uds: Option<UdsCtlServer>,
    x11_rx: Option<tokio::sync::mpsc::UnboundedReceiver<HotkeyAction>>,
    x11_thread: Option<std::thread::JoinHandle<()>>,
    xi2_active: bool,
    bind_uds: bool,
}

impl X11HotkeyRouter {
    pub fn new() -> Self {
        Self {
            uds: None,
            x11_rx: None,
            x11_thread: None,
            xi2_active: false,
            bind_uds: true,
        }
    }

    pub fn with_uds_listener(mut self, enabled: bool) -> Self {
        self.bind_uds = enabled;
        self
    }

    /// Receives the next [`CtlCommand`] from either `lexigame-ctl` UDS or X11 hotkeys.
    pub async fn next_command(&mut self) -> Result<Option<CtlCommand>> {
        match (&mut self.uds, &mut self.x11_rx) {
            (Some(uds), Some(x11)) => {
                tokio::select! {
                    cmd = uds.recv_command() => Ok(cmd),
                    act = x11.recv() => Ok(act.map(CtlCommand::from)),
                }
            }
            (Some(uds), None) => Ok(uds.recv_command().await),
            (None, Some(x11)) => Ok(x11.recv().await.map(CtlCommand::from)),
            (None, None) => Ok(None),
        }
    }
}

impl Default for X11HotkeyRouter {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
struct X11Binding {
    action: HotkeyAction,
    keysym: u32,
    mods: ModMask,
}

const DEFAULT_X11_BINDINGS: [X11Binding; 8] = [
    X11Binding {
        action: HotkeyAction::Snip,
        keysym: 0x0073,
        mods: ModMask::CONTROL,
    }, // Ctrl+Shift+S handled below
    X11Binding {
        action: HotkeyAction::CursorLookup,
        keysym: 0x0078,
        mods: ModMask::CONTROL,
    },
    X11Binding {
        action: HotkeyAction::ToggleWatch,
        keysym: 0x0077,
        mods: ModMask::CONTROL,
    },
    X11Binding {
        action: HotkeyAction::ToggleClickThrough,
        keysym: 0x006c,
        mods: ModMask::CONTROL,
    },
    X11Binding {
        action: HotkeyAction::ToggleDock,
        keysym: 0x0068,
        mods: ModMask::CONTROL,
    },
    X11Binding {
        action: HotkeyAction::AnalyzeSentence,
        keysym: 0x0061,
        mods: ModMask::CONTROL,
    },
    X11Binding {
        action: HotkeyAction::SaveCard,
        keysym: 0x0064,
        mods: ModMask::CONTROL,
    },
    X11Binding {
        action: HotkeyAction::RevealHint,
        keysym: 0x0020,
        mods: ModMask::CONTROL,
    },
];

#[async_trait]
impl HotkeyRouter for X11HotkeyRouter {
    fn backend_name(&self) -> &'static str {
        if self.xi2_active {
            "x11_xi2_xgrabkey+uds"
        } else {
            "x11_xgrabkey+uds"
        }
    }

    async fn register_defaults(&mut self) -> Result<()> {
        if self.bind_uds && self.uds.is_none() {
            self.uds = Some(UdsCtlServer::bind_default()?);
        }
        if self.x11_rx.is_some() {
            return Ok(());
        }

        let (conn, screen_num) = match X11Conn::connect() {
            Ok(pair) => pair,
            Err(err) => {
                tracing::warn!(error = %err, "X11 hotkey connection failed; falling back to UDS IPC");
                return Ok(());
            }
        };

        let setup = conn.setup();
        let root = setup.roots[screen_num].root;
        let min_kc = setup.min_keycode;
        let max_kc = setup.max_keycode;
        let count = max_kc.saturating_sub(min_kc).saturating_add(1);

        let (resolved_codes, xi2_ok) = with_x11_conn!(&conn, |c| {
            let mapping = c
                .get_keyboard_mapping(min_kc, count)
                .ok()
                .and_then(|ck| ck.reply().ok());

            let mut resolved_codes: Vec<(u8, u16, HotkeyAction)> = Vec::new();
            if let Some(map) = mapping {
                let per_kc = map.keysyms_per_keycode as usize;
                if per_kc > 0 {
                    for binding in DEFAULT_X11_BINDINGS {
                        let mods = binding.mods | ModMask::SHIFT;
                        for (offset, syms) in map.keysyms.chunks_exact(per_kc).enumerate() {
                            if syms.contains(&binding.keysym) {
                                let kc = min_kc + (offset as u8);
                                resolved_codes.push((kc, u16::from(mods), binding.action));
                                for perm in x11_lock_mask_permutations(mods) {
                                    let _ = c.grab_key(
                                        true,
                                        root,
                                        perm,
                                        kc,
                                        GrabMode::ASYNC,
                                        GrabMode::ASYNC,
                                    );
                                }
                                break;
                            }
                        }
                    }
                }
            }

            let xi2_ok = xinput::xi_query_version(c, 2, 0)
                .ok()
                .and_then(|ck| ck.reply().ok())
                .is_some_and(|r| r.major_version >= 2);

            if xi2_ok {
                let mask = xinput::EventMask {
                    deviceid: xinput::Device::ALL_MASTER.into(),
                    mask: vec![xinput::XIEventMask::RAW_KEY_PRESS],
                };
                let _ = xinput::xi_select_events(c, root, &[mask]);
            }
            let _ = c.flush();
            (resolved_codes, xi2_ok)
        });
        self.xi2_active = xi2_ok;

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.x11_rx = Some(rx);
        self.x11_thread = Some(
            std::thread::Builder::new()
                .name("lexigame-x11-hotkeys".into())
                .spawn(move || {
                    let mut ctrl_down = false;
                    let mut shift_down = false;
                    while let Ok(event) = conn.wait_for_event() {
                        match event {
                            Event::KeyPress(kp) => {
                                let norm_state = normalize_x11_mod_mask(u16::from(kp.state));
                                if let Some((_, _, action)) = resolved_codes
                                    .iter()
                                    .find(|(kc, mods, _)| *kc == kp.detail && *mods == norm_state)
                                {
                                    let _ = tx.send(*action);
                                }
                            }
                            Event::XinputRawKeyPress(raw) => {
                                let detail = raw.detail as u8;
                                // Best-effort modifier tracking for XI_RawKeyPress observation
                                if matches!(detail, 37 | 105) {
                                    ctrl_down = true;
                                } else if matches!(detail, 50 | 62) {
                                    shift_down = true;
                                } else if ctrl_down && shift_down {
                                    if let Some((_, _, action)) =
                                        resolved_codes.iter().find(|(kc, _, _)| *kc == detail)
                                    {
                                        let _ = tx.send(*action);
                                    }
                                }
                            }
                            Event::XinputRawKeyRelease(raw) => {
                                let detail = raw.detail as u8;
                                if matches!(detail, 37 | 105) {
                                    ctrl_down = false;
                                } else if matches!(detail, 50 | 62) {
                                    shift_down = false;
                                }
                            }
                            _ => {}
                        }
                    }
                })
                .map_err(|e| LexiGameError::Hotkey(format!("spawn X11 hotkey thread: {e}")))?,
        );

        Ok(())
    }

    async fn next_action(&mut self) -> Result<Option<HotkeyAction>> {
        match (&mut self.uds, &mut self.x11_rx) {
            (Some(uds), Some(x11)) => {
                tokio::select! {
                    act = uds.recv() => Ok(act),
                    act = x11.recv() => Ok(act),
                }
            }
            (Some(uds), None) => Ok(uds.recv().await),
            (None, Some(x11)) => Ok(x11.recv().await),
            (None, None) => Ok(None),
        }
    }

    fn is_uipi_blocked(&self) -> bool {
        false
    }
}
