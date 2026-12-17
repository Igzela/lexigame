//! Windows 10/11 native OS backend (`windows 0.101.0`):
//! - `Win32Overlay`: `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED`,
//!   `WM_MOUSEACTIVATE -> MA_NOACTIVATE` + child HWND subclassing (`EnumChildWindows`),
//!   `WS_EX_TRANSPARENT` click-through toggle, `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`
//!   gated on Windows 10 build >= 19041, `PerMonitorV2` DPI + `WM_DPICHANGED`, and `softbuffer`.
//! - `WinCaptureBackend`: `IDXGIOutputDuplication` (matching owning `IDXGIAdapter1` for Optimus
//!   + HDR FP16/10-bit tone-mapping to `BGRA8`) + `Windows.Graphics.Capture` fallback.
//! - `WinHotkeyRouter`: `RegisterHotKey` (`WM_HOTKEY` + `MOD_NOREPEAT` + UIPI check)
//!   + `NamedPipeCtlServer` (`\\.\pipe\lexigame-ctl`).

use std::collections::HashMap;
use std::num::NonZeroIsize;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use lexigame_types::{
    CaptureBackend, CaptureFrame, CaptureStatus, CtlCommand, DockEdge, DockState, HotkeyAction,
    HotkeyRouter, LexiGameError, NormalizedRect, OverlayConfig, OverlayInputEvent, OverlayMode,
    PlatformCapabilities, PlatformOverlay, Result, ScreenRectPx, SessionType, SourceMode,
};
use parking_lot::Mutex;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, Win32WindowHandle, WindowHandle, WindowsDisplayHandle,
};
use windows::core::{h, s, w, Interface, BOOL};
use windows::Foundation::Metadata::ApiInformation;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D,
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput1,
    IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_UNSUPPORTED,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITORINFOEXW,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::SystemInformation::{GetVersionExW, OSVERSIONINFOW};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, VK_CONTROL, VK_MENU, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EnumChildWindows, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, PeekMessageW,
    PostThreadMessageW, RegisterClassExW, SendMessageTimeoutW, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    GWLP_USERDATA, GWLP_WNDPROC, GWL_EXSTYLE, HWND_TOPMOST, MA_NOACTIVATE, MSG, PM_REMOVE,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_SHOWNA, WDA_EXCLUDEFROMCAPTURE, WM_CHAR, WM_CLOSE, WM_DPICHANGED, WM_HOTKEY,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_QUIT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW, WNDPROC,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::capabilities::WIN10_WDA_EXCLUDEFROMCAPTURE_MIN_BUILD;
use crate::ipc::windows_pipe::NamedPipeCtlServer;
use crate::overlay_state::{
    filter_text_input, fractional_scale_to_factor, win32_vk_to_code, OverlayWindowState,
};
use crate::pixel::{
    apply_self_exclusion_mask, crop_bgra8, hdr_fp16_scrgb_to_bgra8, r10g10b10a2_to_bgra8,
    strided_bgra_to_tight_bgra8, validate_rgba_or_bgra_len,
};
use crate::softbuffer_surface::SoftbufferSurface;

/// Queries the true Windows build number via `ntdll!RtlGetVersion` (never shimmed by
/// compatibility manifests), falling back to `GetVersionExW`.
pub fn query_windows_build_number() -> u32 {
    unsafe {
        if let Ok(ntdll) = GetModuleHandleW(w!("ntdll.dll")) {
            if let Some(proc) = GetProcAddress(ntdll, s!("RtlGetVersion")) {
                type RtlGetVersionFn = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
                let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc);
                let mut info = OSVERSIONINFOW {
                    dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
                    ..Default::default()
                };
                if rtl_get_version(&mut info) == 0 && info.dwBuildNumber > 0 {
                    return info.dwBuildNumber;
                }
            }
        }
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        if GetVersionExW(&mut info).is_ok() {
            info.dwBuildNumber
        } else {
            0
        }
    }
}

/// Checks whether the current foreground window appears to be running at a higher
/// UIPI integrity level without opening any process handle on the game (`Zero-Touch` safe).
pub fn detect_uipi_elevation_warning() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let res = SendMessageTimeoutW(
            fg,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            5,
            None,
        );
        res.0 == 0 && windows::Win32::Foundation::GetLastError() == ERROR_ACCESS_DENIED
    }
}

#[derive(Clone, Copy)]
struct Win32RawDisplay;

impl HasDisplayHandle for Win32RawDisplay {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        Ok(unsafe {
            DisplayHandle::borrow_raw(RawDisplayHandle::Windows(WindowsDisplayHandle::new()))
        })
    }
}

#[derive(Clone, Copy)]
struct Win32RawWindow {
    hwnd: NonZeroIsize,
    hinstance: Option<NonZeroIsize>,
}

impl HasWindowHandle for Win32RawWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let mut raw = Win32WindowHandle::new(self.hwnd);
        raw.hinstance = self.hinstance;
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(raw)) })
    }
}

struct WindowSharedData {
    non_activating: AtomicBool,
    text_input_active: AtomicBool,
    dpi_scale_120: AtomicU32,
    pending_surrogate: AtomicU16,
    events: Mutex<Vec<OverlayInputEvent>>,
}

static CHILD_ORIG_PROCS: Mutex<Option<HashMap<isize, isize>>> = Mutex::new(None);
static CHILD_NON_ACTIVATING: AtomicBool = AtomicBool::new(true);

fn win32_modifiers_down() -> (bool, bool, bool) {
    unsafe {
        (
            GetKeyState(i32::from(VK_CONTROL.0)) < 0,
            GetKeyState(i32::from(VK_SHIFT.0)) < 0,
            GetKeyState(i32::from(VK_MENU.0)) < 0,
        )
    }
}

fn win32_lparam_coords(lparam: LPARAM) -> (f64, f64) {
    let raw = lparam.0 as u32;
    let x = (raw & 0xffff) as u16 as i16 as f64;
    let y = ((raw >> 16) & 0xffff) as u16 as i16 as f64;
    (x, y)
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowSharedData;
    if msg == WM_MOUSEACTIVATE {
        let non_act = if !ptr.is_null() {
            unsafe { (*ptr).non_activating.load(Ordering::Acquire) }
        } else {
            true
        };
        if non_act {
            return LRESULT(MA_NOACTIVATE as isize);
        }
    }
    if !ptr.is_null() {
        let shared = unsafe { &*ptr };
        let scale =
            || fractional_scale_to_factor(shared.dpi_scale_120.load(Ordering::Acquire)).max(0.25);
        match msg {
            WM_DPICHANGED => {
                let dpi_x = (wparam.0 & 0xffff) as u32;
                if dpi_x > 0 {
                    let scale_120 = ((dpi_x as f64 / 96.0) * 120.0).round().max(30.0) as u32;
                    shared.dpi_scale_120.store(scale_120, Ordering::Release);
                    shared.events.lock().push(OverlayInputEvent::DpiChanged {
                        dpi_scale: fractional_scale_to_factor(scale_120),
                    });
                }
                let suggested = unsafe { &*(lparam.0 as *const RECT) };
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOACTIVATE,
                    )
                };
                return LRESULT(0);
            }
            WM_CLOSE => {
                shared.events.lock().push(OverlayInputEvent::CloseRequested);
                return LRESULT(0);
            }
            WM_SIZE => {
                let w_px = (lparam.0 & 0xffff) as u32;
                let h_px = ((lparam.0 >> 16) & 0xffff) as u32;
                if w_px > 0 && h_px > 0 {
                    let dpi = scale();
                    shared.events.lock().push(OverlayInputEvent::Configured {
                        width_log: ((w_px as f64) / dpi).round().max(1.0) as u32,
                        height_log: ((h_px as f64) / dpi).round().max(1.0) as u32,
                    });
                }
            }
            WM_MOUSEMOVE => {
                let dpi = scale();
                let (x_px, y_px) = win32_lparam_coords(lparam);
                shared.events.lock().push(OverlayInputEvent::PointerMoved {
                    x_log: x_px / dpi,
                    y_log: y_px / dpi,
                });
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN
            | WM_MBUTTONUP => {
                let dpi = scale();
                let (x_px, y_px) = win32_lparam_coords(lparam);
                let (button, pressed) = match msg {
                    WM_LBUTTONDOWN => (0, true),
                    WM_LBUTTONUP => (0, false),
                    WM_RBUTTONDOWN => (1, true),
                    WM_RBUTTONUP => (1, false),
                    WM_MBUTTONDOWN => (2, true),
                    _ => (2, false),
                };
                shared.events.lock().push(OverlayInputEvent::PointerButton {
                    button,
                    pressed,
                    x_log: x_px / dpi,
                    y_log: y_px / dpi,
                });
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xffff) as u16 as i16 as f64;
                shared.events.lock().push(OverlayInputEvent::PointerScroll {
                    horizontal: 0.0,
                    vertical: (delta / 120.0) * 15.0,
                });
            }
            WM_MOUSEHWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xffff) as u16 as i16 as f64;
                shared.events.lock().push(OverlayInputEvent::PointerScroll {
                    horizontal: (delta / 120.0) * 15.0,
                    vertical: 0.0,
                });
            }
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                let vk = (wparam.0 & 0xffff) as u32;
                let pressed = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
                let repeat = pressed && ((lparam.0 as usize) & (1usize << 30)) != 0;
                let (ctrl, shift, alt) = win32_modifiers_down();
                if let Some(code) = win32_vk_to_code(vk) {
                    shared.events.lock().push(OverlayInputEvent::Key {
                        code,
                        pressed,
                        repeat,
                        ctrl,
                        shift,
                        alt,
                    });
                }
            }
            WM_CHAR => {
                if shared.text_input_active.load(Ordering::Acquire) {
                    let unit = (wparam.0 & 0xffff) as u16;
                    let text = if (0xD800..=0xDBFF).contains(&unit) {
                        shared.pending_surrogate.store(unit, Ordering::Release);
                        None
                    } else if (0xDC00..=0xDFFF).contains(&unit) {
                        let hi = shared.pending_surrogate.swap(0, Ordering::AcqRel);
                        if hi != 0 {
                            String::from_utf16(&[hi, unit]).ok()
                        } else {
                            None
                        }
                    } else {
                        shared.pending_surrogate.store(0, Ordering::Release);
                        char::from_u32(u32::from(unit)).map(|c| c.to_string())
                    };
                    if let Some(cleaned) = text.as_deref().and_then(filter_text_input) {
                        shared
                            .events
                            .lock()
                            .push(OverlayInputEvent::TextInput(cleaned));
                    }
                }
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn child_focus_guard_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE && CHILD_NON_ACTIVATING.load(Ordering::Acquire) {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    let orig_proc = {
        let guard = CHILD_ORIG_PROCS.lock();
        guard
            .as_ref()
            .and_then(|map| map.get(&(hwnd.0 as isize)).copied())
    };
    if let Some(addr) = orig_proc {
        if addr != 0 {
            let prev: WNDPROC = unsafe { std::mem::transmute(addr) };
            return unsafe { CallWindowProcW(prev, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn enum_child_install_guard(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    let mut guard = CHILD_ORIG_PROCS.lock();
    let map = guard.get_or_insert_with(HashMap::new);
    let key = hwnd.0 as isize;
    if !map.contains_key(&key) {
        let guard_addr = child_focus_guard_proc as *const () as isize;
        let prev = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, guard_addr) };
        if prev != 0 {
            map.insert(key, prev);
        }
    }
    BOOL(1)
}

/// Windows 10/11 floating companion overlay (`Win32Overlay`).
pub struct Win32Overlay {
    caps: PlatformCapabilities,
    hwnd: HWND,
    shared_window_data: Box<WindowSharedData>,
    softbuffer_surface: SoftbufferSurface<Win32RawDisplay, Win32RawWindow>,
    state: OverlayWindowState,
    shared_self_rect: Arc<Mutex<Option<ScreenRectPx>>>,
}

unsafe impl Send for Win32Overlay {}

impl Win32Overlay {
    pub fn create(
        mut caps: PlatformCapabilities,
        config: OverlayConfig,
        shared_self_rect: Option<Arc<Mutex<Option<ScreenRectPx>>>>,
    ) -> Result<Self> {
        let build_number = query_windows_build_number();
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        let hinstance = unsafe { GetModuleHandleW(None) }
            .map(|m| HINSTANCE(m.0))
            .unwrap_or_default();
        let class_name = w!("LexiGameOverlayClass");

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let mut state =
            OverlayWindowState::new(SessionType::Win32, config).with_windows_build(build_number);

        let monitor_rect = query_primary_monitor_work_area();
        state.set_monitor_geometry_log(
            (monitor_rect.x, monitor_rect.y),
            (monitor_rect.w.max(1), monitor_rect.h.max(1)),
        );

        let mut ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        if state.effective_click_through() {
            ex_style |= WS_EX_TRANSPARENT;
        }

        let bounds = state
            .self_screen_rect_px()
            .unwrap_or_else(|| ScreenRectPx::new(16, 16, 400, 540));

        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                class_name,
                w!("LexiGame"),
                WS_POPUP,
                bounds.x,
                bounds.y,
                bounds.w.max(1) as i32,
                bounds.h.max(1) as i32,
                None,
                None,
                Some(hinstance),
                None,
            )
        }
        .map_err(|e| LexiGameError::OsPlatform(format!("Win32 CreateWindowExW failed: {e}")))?;

        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi > 0 {
            state.set_dpi_scale(dpi as f64 / 96.0);
        }

        let shared_window_data = Box::new(WindowSharedData {
            non_activating: AtomicBool::new(true),
            text_input_active: AtomicBool::new(false),
            dpi_scale_120: AtomicU32::new(state.fractional_scale_120),
            pending_surrogate: AtomicU16::new(0),
            events: Mutex::new(Vec::new()),
        });
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&*shared_window_data as *const WindowSharedData) as isize,
            );
        }

        let self_excluded = if build_number >= WIN10_WDA_EXCLUDEFROMCAPTURE_MIN_BUILD {
            unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok() }
        } else {
            false
        };

        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNA);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                bounds.x,
                bounds.y,
                bounds.w.max(1) as i32,
                bounds.h.max(1) as i32,
                SWP_NOACTIVATE,
            );
        }

        let nz_hwnd = NonZeroIsize::new(hwnd.0 as isize).ok_or_else(|| {
            LexiGameError::OsPlatform("Win32 CreateWindowExW returned null HWND".into())
        })?;
        let nz_inst = NonZeroIsize::new(hinstance.0 as isize);
        let softbuffer_surface = SoftbufferSurface::new(
            Arc::new(Win32RawDisplay),
            Win32RawWindow {
                hwnd: nz_hwnd,
                hinstance: nz_inst,
            },
        )?;

        caps.session_type = SessionType::Win32;
        caps.supports_noactivate = true;
        caps.supports_click_through = true;
        caps.supports_self_exclusion = self_excluded;

        let shared_self_rect = shared_self_rect.unwrap_or_else(|| Arc::new(Mutex::new(None)));
        *shared_self_rect.lock() = state.self_screen_rect_px();

        let overlay = Self {
            caps,
            hwnd,
            shared_window_data,
            softbuffer_surface,
            state,
            shared_self_rect,
        };
        overlay.install_child_focus_guards();
        Ok(overlay)
    }

    /// Subclasses any embedded WebView/child HWNDs (`Chrome_WidgetWin_*`) via `EnumChildWindows`
    /// so clicks on child windows return `MA_NOACTIVATE` whenever `NonActivating` mode is active.
    pub fn install_child_focus_guards(&self) {
        unsafe {
            let _ = EnumChildWindows(Some(self.hwnd), Some(enum_child_install_guard), LPARAM(0));
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn sync_dpi_from_window(&mut self) {
        let scale_120 = self
            .shared_window_data
            .dpi_scale_120
            .load(Ordering::Acquire);
        if scale_120 != self.state.fractional_scale_120 {
            self.state.set_fractional_scale_120(scale_120);
            *self.shared_self_rect.lock() = self.state.self_screen_rect_px();
        }
    }
}

impl Drop for Win32Overlay {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl PlatformOverlay for Win32Overlay {
    fn capabilities(&self) -> &PlatformCapabilities {
        &self.caps
    }

    fn set_click_through(&mut self, locked: bool) -> Result<()> {
        self.state.set_click_through(locked);
        let pass_through = self.state.effective_click_through();
        unsafe {
            let mut ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            ex |= WS_EX_LAYERED.0 as isize;
            if pass_through {
                ex |= WS_EX_TRANSPARENT.0 as isize;
            } else {
                ex &= !(WS_EX_TRANSPARENT.0 as isize);
            }
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        Ok(())
    }

    fn set_input_focus(&mut self, mode: OverlayMode) -> Result<()> {
        self.state.set_input_focus(mode);
        let non_act = mode == OverlayMode::NonActivating;
        self.shared_window_data
            .non_activating
            .store(non_act, Ordering::Release);
        self.shared_window_data
            .text_input_active
            .store(mode == OverlayMode::TextInputActive, Ordering::Release);
        CHILD_NON_ACTIVATING.store(non_act, Ordering::Release);
        self.install_child_focus_guards();

        unsafe {
            let mut ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            if non_act {
                ex |= WS_EX_NOACTIVATE.0 as isize;
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex);
            } else {
                ex &= !(WS_EX_NOACTIVATE.0 as isize);
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex);
                let _ = SetForegroundWindow(self.hwnd);
            }
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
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
        self.sync_dpi_from_window();
        self.state
            .set_dock_state(state, edge, width_log, height_log);
        if let Some(rect) = self.state.self_screen_rect_px() {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    rect.x,
                    rect.y,
                    rect.w.max(1) as i32,
                    rect.h.max(1) as i32,
                    SWP_NOACTIVATE,
                );
            }
            *self.shared_self_rect.lock() = Some(rect);
        }
        Ok(())
    }

    fn self_screen_rect_px(&self) -> Option<ScreenRectPx> {
        self.state.self_screen_rect_px()
    }

    fn present_rgba(&mut self, width: u32, height: u32, rgba_bytes: &[u8]) -> Result<()> {
        validate_rgba_or_bgra_len(width, height, rgba_bytes)?;
        self.softbuffer_surface
            .present_rgba(width, height, rgba_bytes)
    }

    fn poll_events(&mut self) -> Result<Vec<OverlayInputEvent>> {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, Some(self.hwnd), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    self.shared_window_data
                        .events
                        .lock()
                        .push(OverlayInputEvent::CloseRequested);
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        self.sync_dpi_from_window();
        let mut events = self.shared_window_data.events.lock();
        Ok(std::mem::take(&mut *events))
    }
}

fn query_primary_monitor_work_area() -> ScreenRectPx {
    unsafe {
        let hm = MonitorFromWindow(HWND(std::ptr::null_mut()), MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hm, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            let r = mi.monitorInfo.rcWork;
            return ScreenRectPx::new(
                r.left,
                r.top,
                (r.right - r.left).max(1) as u32,
                (r.bottom - r.top).max(1) as u32,
            );
        }
    }
    ScreenRectPx::new(0, 0, 1920, 1080)
}

// ---------------------------------------------------------------------------
// Windows Capture Backend: DXGI Desktop Duplication + WGC Fallback
// ---------------------------------------------------------------------------

struct DxgiState {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    monitor_id: String,
    _width: u32,
    _height: u32,
    dpi_scale: f64,
    staging: Option<(
        u32,
        u32,
        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
        ID3D11Texture2D,
    )>,
}

struct WgcState {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    frame_pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    monitor_id: String,
    dpi_scale: f64,
    staging: Option<(
        u32,
        u32,
        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
        ID3D11Texture2D,
    )>,
}

enum WinCapActive {
    Dxgi(DxgiState),
    Wgc(WgcState),
    Uninit,
}

/// Windows 10/11 screen capture backend: primary `IDXGIOutputDuplication`
/// (enumerating owning `IDXGIAdapter1` for Optimus compatibility + HDR tone-mapping)
/// with automatic `Windows.Graphics.Capture` fallback.
pub struct WinCaptureBackend {
    active: WinCapActive,
    status: CaptureStatus,
    source_mode: SourceMode,
    frame_counter: u64,
    target_hmonitor: Option<HMONITOR>,
    self_overlay_rect: Arc<Mutex<Option<ScreenRectPx>>>,
    self_excluded_by_dwm: bool,
}

unsafe impl Send for WinCaptureBackend {}
unsafe impl Sync for WinCaptureBackend {}

impl WinCaptureBackend {
    pub fn new(
        target_hmonitor: Option<HMONITOR>,
        self_overlay_rect: Arc<Mutex<Option<ScreenRectPx>>>,
        self_excluded_by_dwm: bool,
    ) -> Self {
        Self {
            active: WinCapActive::Uninit,
            status: CaptureStatus::Idle,
            source_mode: SourceMode::SubtitleWatch,
            frame_counter: 0,
            target_hmonitor,
            self_overlay_rect,
            self_excluded_by_dwm,
        }
    }

    fn resolve_target_hmonitor(&self) -> HMONITOR {
        if let Some(hm) = self.target_hmonitor {
            return hm;
        }
        unsafe {
            let fg = GetForegroundWindow();
            if !fg.0.is_null() {
                return MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
            }
            MonitorFromWindow(HWND(std::ptr::null_mut()), MONITOR_DEFAULTTOPRIMARY)
        }
    }

    fn init_dxgi(&self, target_hm: HMONITOR) -> Result<DxgiState> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()
                .map_err(|e| LexiGameError::Capture(format!("CreateDXGIFactory1 failed: {e}")))?;

            let mut adapter_idx = 0u32;
            while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                let mut output_idx = 0u32;
                while let Ok(output) = adapter.EnumOutputs(output_idx) {
                    if let Ok(desc) = output.GetDesc() {
                        if desc.AttachedToDesktop.as_bool()
                            && (desc.Monitor == target_hm || target_hm.0.is_null())
                        {
                            // Create ID3D11Device specifically on the adapter owning this output
                            // to prevent Optimus DXGI_ERROR_UNSUPPORTED (0x887a0004).
                            let mut device: Option<ID3D11Device> = None;
                            let mut context: Option<ID3D11DeviceContext> = None;
                            D3D11CreateDevice(
                                &adapter,
                                D3D_DRIVER_TYPE_UNKNOWN,
                                Default::default(),
                                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                                None,
                                D3D11_SDK_VERSION,
                                Some(&mut device),
                                None,
                                Some(&mut context),
                            )
                            .map_err(|e| {
                                LexiGameError::Capture(format!(
                                    "D3D11CreateDevice on owning IDXGIAdapter1 failed: {e}"
                                ))
                            })?;
                            let device = device.ok_or_else(|| {
                                LexiGameError::Capture("D3D11CreateDevice returned None".into())
                            })?;
                            let context = context.ok_or_else(|| {
                                LexiGameError::Capture(
                                    "D3D11CreateDevice context returned None".into(),
                                )
                            })?;

                            let output1: IDXGIOutput1 = output.cast().map_err(|e| {
                                LexiGameError::Capture(format!("IDXGIOutput1 cast failed: {e}"))
                            })?;
                            let duplication = output1.DuplicateOutput(&device).map_err(|e| {
                                LexiGameError::Capture(format!("DuplicateOutput failed: {e}"))
                            })?;

                            let w = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left)
                                .max(1) as u32;
                            let h = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top)
                                .max(1) as u32;
                            let dpi_scale = query_hmonitor_scale(desc.Monitor);
                            let name = String::from_utf16_lossy(
                                &desc.DeviceName
                                    [..desc.DeviceName.iter().position(|&c| c == 0).unwrap_or(32)],
                            );

                            return Ok(DxgiState {
                                device,
                                context,
                                duplication,
                                monitor_id: name,
                                _width: w,
                                _height: h,
                                dpi_scale,
                                staging: None,
                            });
                        }
                    }
                    output_idx += 1;
                }
                adapter_idx += 1;
            }
        }
        Err(LexiGameError::Capture(
            "no matching attached DXGI output found".into(),
        ))
    }

    fn init_wgc(&self, target_hm: HMONITOR) -> Result<WgcState> {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);

            // Pick adapter owning target_hm when available, else first adapter.
            let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| {
                LexiGameError::Capture(format!("CreateDXGIFactory1 for WGC failed: {e}"))
            })?;
            let adapter: IDXGIAdapter1 = find_adapter_for_hmonitor(&factory, target_hm)
                .or_else(|| factory.EnumAdapters1(0).ok())
                .ok_or_else(|| LexiGameError::Capture("no DXGI adapter for WGC".into()))?;

            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| LexiGameError::Capture(format!("WGC D3D11CreateDevice failed: {e}")))?;

            let device = device.ok_or_else(|| {
                LexiGameError::Capture("WGC D3D11CreateDevice returned None".into())
            })?;
            let context = context.ok_or_else(|| {
                LexiGameError::Capture("WGC D3D11CreateDevice context returned None".into())
            })?;

            let dxgi_device: IDXGIDevice = device
                .cast()
                .map_err(|e| LexiGameError::Capture(format!("IDXGIDevice cast failed: {e}")))?;
            let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device).map_err(|e| {
                LexiGameError::Capture(format!("CreateDirect3D11DeviceFromDXGIDevice: {e}"))
            })?;
            let winrt_device: IDirect3DDevice = inspectable
                .cast()
                .map_err(|e| LexiGameError::Capture(format!("IDirect3DDevice cast: {e}")))?;

            let interop =
                windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
                    .map_err(|e| {
                        LexiGameError::Capture(format!("IGraphicsCaptureItemInterop factory: {e}"))
                    })?;
            let item: GraphicsCaptureItem = interop
                .CreateForMonitor(target_hm)
                .map_err(|e| LexiGameError::Capture(format!("CreateForMonitor failed: {e}")))?;

            let size = item
                .Size()
                .map_err(|e| LexiGameError::Capture(format!("WGC item Size failed: {e}")))?;
            let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                1,
                size,
            )
            .map_err(|e| LexiGameError::Capture(format!("CreateFreeThreaded failed: {e}")))?;

            let session = frame_pool
                .CreateCaptureSession(&item)
                .map_err(|e| LexiGameError::Capture(format!("CreateCaptureSession failed: {e}")))?;

            if ApiInformation::IsPropertyPresent(
                h!("Windows.Graphics.Capture.GraphicsCaptureSession"),
                h!("IsBorderRequired"),
            )
            .unwrap_or(false)
            {
                let _ = session.SetIsBorderRequired(false);
            }
            session
                .StartCapture()
                .map_err(|e| LexiGameError::Capture(format!("WGC StartCapture failed: {e}")))?;

            Ok(WgcState {
                device,
                context,
                frame_pool,
                session,
                monitor_id: "wgc:monitor".to_string(),
                dpi_scale: query_hmonitor_scale(target_hm),
                staging: None,
            })
        }
    }

    fn readback_texture_bgra8(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        staging_slot: &mut Option<(
            u32,
            u32,
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
            ID3D11Texture2D,
        )>,
        src_tex: &ID3D11Texture2D,
    ) -> Result<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut src_desc = D3D11_TEXTURE2D_DESC::default();
            src_tex.GetDesc(&mut src_desc);

            let need_new = match staging_slot {
                Some((w, h, fmt, _)) => {
                    *w != src_desc.Width || *h != src_desc.Height || *fmt != src_desc.Format
                }
                None => true,
            };
            if need_new {
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Width: src_desc.Width,
                    Height: src_desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: src_desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut tex: Option<ID3D11Texture2D> = None;
                device
                    .CreateTexture2D(&staging_desc, None, Some(&mut tex))
                    .map_err(|e| {
                        LexiGameError::Capture(format!("CreateTexture2D staging failed: {e}"))
                    })?;
                let tex = tex.ok_or_else(|| {
                    LexiGameError::Capture("CreateTexture2D returned None".into())
                })?;
                *staging_slot = Some((src_desc.Width, src_desc.Height, src_desc.Format, tex));
            }

            let (_, _, _, staging_tex) = staging_slot.as_ref().expect("staging created");
            let full_box = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: src_desc.Width,
                bottom: src_desc.Height,
                back: 1,
            };
            context.CopySubresourceRegion(staging_tex, 0, 0, 0, 0, src_tex, 0, Some(&full_box));

            let staging_res: ID3D11Resource = staging_tex
                .cast()
                .map_err(|e| LexiGameError::Capture(format!("staging ID3D11Resource cast: {e}")))?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging_res, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| LexiGameError::Capture(format!("D3D11 Map staging failed: {e}")))?;

            let pitch = mapped.RowPitch as usize;
            let raw_slice = std::slice::from_raw_parts(
                mapped.pData as *const u8,
                pitch * (src_desc.Height as usize),
            );

            let bgra = if src_desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                hdr_fp16_scrgb_to_bgra8(src_desc.Width, src_desc.Height, pitch, raw_slice)
            } else if src_desc.Format == DXGI_FORMAT_R10G10B10A2_UNORM {
                r10g10b10a2_to_bgra8(src_desc.Width, src_desc.Height, pitch, raw_slice)
            } else {
                strided_bgra_to_tight_bgra8(src_desc.Width, src_desc.Height, pitch, raw_slice, true)
            };

            context.Unmap(&staging_res, 0);
            Ok((src_desc.Width, src_desc.Height, bgra?))
        }
    }
}

#[async_trait]
impl CaptureBackend for WinCaptureBackend {
    fn name(&self) -> &'static str {
        match self.active {
            WinCapActive::Dxgi(_) => "dxgi_dda",
            WinCapActive::Wgc(_) => "wgc",
            WinCapActive::Uninit => "dxgi_dda_wgc",
        }
    }

    async fn start(
        &mut self,
        source_mode: SourceMode,
        _roi_norm: Option<NormalizedRect>,
    ) -> Result<()> {
        self.source_mode = source_mode;
        let target_hm = self.resolve_target_hmonitor();
        match self.init_dxgi(target_hm) {
            Ok(dxgi) => {
                self.active = WinCapActive::Dxgi(dxgi);
                self.status = CaptureStatus::Active;
                Ok(())
            }
            Err(dxgi_err) => {
                tracing::warn!(error = %dxgi_err, "DXGI DDA init failed; falling back to Windows.Graphics.Capture");
                let wgc = self.init_wgc(target_hm)?;
                self.active = WinCapActive::Wgc(wgc);
                self.status = CaptureStatus::Active;
                Ok(())
            }
        }
    }

    async fn grab_frame(&mut self, roi_norm: Option<NormalizedRect>) -> Result<CaptureFrame> {
        if matches!(self.active, WinCapActive::Uninit) {
            self.start(self.source_mode, roi_norm).await?;
        }

        let (monitor_id, dpi_scale, full_w, full_h, full_bgra) = match &mut self.active {
            WinCapActive::Dxgi(dxgi) => {
                let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut desktop_res: Option<IDXGIResource> = None;
                let res = unsafe {
                    dxgi.duplication
                        .AcquireNextFrame(32, &mut frame_info, &mut desktop_res)
                };
                match res {
                    Ok(()) => {
                        let tex: ID3D11Texture2D = desktop_res
                            .ok_or_else(|| {
                                LexiGameError::Capture("AcquireNextFrame returned None".into())
                            })?
                            .cast()
                            .map_err(|e| {
                                LexiGameError::Capture(format!("DXGI resource cast: {e}"))
                            })?;
                        let rb = Self::readback_texture_bgra8(
                            &dxgi.device,
                            &dxgi.context,
                            &mut dxgi.staging,
                            &tex,
                        );
                        unsafe {
                            let _ = dxgi.duplication.ReleaseFrame();
                        }
                        let (w, h, bytes) = rb?;
                        (dxgi.monitor_id.clone(), dxgi.dpi_scale, w, h, bytes)
                    }
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                        return Err(LexiGameError::Capture(
                            "DXGI AcquireNextFrame timed out (no new desktop update)".into(),
                        ));
                    }
                    Err(e)
                        if e.code() == DXGI_ERROR_ACCESS_LOST
                            || e.code() == DXGI_ERROR_UNSUPPORTED =>
                    {
                        self.status = CaptureStatus::AccessLost;
                        self.active = WinCapActive::Uninit;
                        return Err(LexiGameError::Capture(format!(
                            "DXGI output duplication lost ({e}); re-init required"
                        )));
                    }
                    Err(e) => {
                        return Err(LexiGameError::Capture(format!(
                            "DXGI AcquireNextFrame error: {e}"
                        )));
                    }
                }
            }
            WinCapActive::Wgc(wgc) => {
                let frame = wgc.frame_pool.TryGetNextFrame().map_err(|e| {
                    LexiGameError::Capture(format!("WGC TryGetNextFrame not ready: {e}"))
                })?;
                let surface = frame.Surface().map_err(|e| {
                    LexiGameError::Capture(format!("WGC frame.Surface failed: {e}"))
                })?;
                let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(|e| {
                    LexiGameError::Capture(format!("IDirect3DDxgiInterfaceAccess cast: {e}"))
                })?;
                let tex: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(|e| {
                    LexiGameError::Capture(format!("WGC GetInterface<ID3D11Texture2D>: {e}"))
                })?;
                let (w, h, bytes) = Self::readback_texture_bgra8(
                    &wgc.device,
                    &wgc.context,
                    &mut wgc.staging,
                    &tex,
                )?;
                let _ = frame.Close();
                (wgc.monitor_id.clone(), wgc.dpi_scale, w, h, bytes)
            }
            WinCapActive::Uninit => unreachable!(),
        };

        let (rect, bgra_bytes) = crop_bgra8(full_w, full_h, &full_bgra, roi_norm)?;
        self.frame_counter += 1;
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let mut frame = CaptureFrame {
            frame_id: self.frame_counter,
            timestamp_ms: ts_ms,
            source_mode: self.source_mode,
            monitor_id,
            dpi_scale,
            screen_rect_px: rect,
            width: rect.w,
            height: rect.h,
            bgra_bytes,
        };

        if !self.self_excluded_by_dwm {
            let self_rect = *self.self_overlay_rect.lock();
            apply_self_exclusion_mask(&mut frame, self_rect);
        }

        self.status = if frame.is_near_black() {
            CaptureStatus::DrmBlackFrame
        } else {
            CaptureStatus::Active
        };
        Ok(frame)
    }

    async fn stop(&mut self) -> Result<()> {
        if let WinCapActive::Wgc(wgc) = &self.active {
            let _ = wgc.session.Close();
            let _ = wgc.frame_pool.Close();
        }
        self.active = WinCapActive::Uninit;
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

fn find_adapter_for_hmonitor(
    factory: &IDXGIFactory1,
    target_hm: HMONITOR,
) -> Option<IDXGIAdapter1> {
    unsafe {
        let mut idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(idx) {
            let mut oidx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(oidx) {
                if let Ok(desc) = output.GetDesc() {
                    if desc.Monitor == target_hm {
                        return Some(adapter);
                    }
                }
                oidx += 1;
            }
            idx += 1;
        }
    }
    None
}

fn query_hmonitor_scale(hm: HMONITOR) -> f64 {
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    unsafe {
        if GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0 {
            return (dpi_x as f64) / 96.0;
        }
    }
    1.0
}

// ---------------------------------------------------------------------------
// Windows Hotkeys: RegisterHotKey (WM_HOTKEY) + NamedPipeCtlServer
// ---------------------------------------------------------------------------

struct WinHotkeyBinding {
    id: i32,
    action: HotkeyAction,
    modifiers: HOT_KEY_MODIFIERS,
    vk: u32,
}

const DEFAULT_WIN_HOTKEYS: [WinHotkeyBinding; 8] = [
    WinHotkeyBinding {
        id: 1,
        action: HotkeyAction::Snip,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: b'S' as u32,
    },
    WinHotkeyBinding {
        id: 2,
        action: HotkeyAction::CursorLookup,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: b'X' as u32,
    },
    WinHotkeyBinding {
        id: 3,
        action: HotkeyAction::ToggleWatch,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: b'W' as u32,
    },
    WinHotkeyBinding {
        id: 4,
        action: HotkeyAction::ToggleClickThrough,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: b'L' as u32,
    },
    WinHotkeyBinding {
        id: 5,
        action: HotkeyAction::ToggleDock,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: b'H' as u32,
    },
    WinHotkeyBinding {
        id: 6,
        action: HotkeyAction::AnalyzeSentence,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: b'A' as u32,
    },
    WinHotkeyBinding {
        id: 7,
        action: HotkeyAction::SaveCard,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: b'D' as u32,
    },
    WinHotkeyBinding {
        id: 8,
        action: HotkeyAction::RevealHint,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: VK_SPACE.0 as u32,
    },
];

/// Windows global hotkey router (`RegisterHotKey` message pump + `\\.\pipe\lexigame-ctl`).
pub struct WinHotkeyRouter {
    pipe: Option<NamedPipeCtlServer>,
    hotkey_rx: Option<tokio::sync::mpsc::UnboundedReceiver<HotkeyAction>>,
    thread_id: Option<u32>,
    thread_handle: Option<std::thread::JoinHandle<()>>,
    bind_pipe: bool,
}

impl WinHotkeyRouter {
    pub fn new() -> Self {
        Self {
            pipe: None,
            hotkey_rx: None,
            thread_id: None,
            thread_handle: None,
            bind_pipe: true,
        }
    }

    pub fn with_pipe_listener(mut self, enabled: bool) -> Self {
        self.bind_pipe = enabled;
        self
    }

    /// Receives the next [`CtlCommand`] from either `\\.\pipe\lexigame-ctl` or `RegisterHotKey`.
    pub async fn next_command(&mut self) -> Result<Option<CtlCommand>> {
        match (&mut self.pipe, &mut self.hotkey_rx) {
            (Some(pipe), Some(hk)) => {
                tokio::select! {
                    cmd = pipe.recv_command() => Ok(cmd),
                    act = hk.recv() => Ok(act.map(CtlCommand::from)),
                }
            }
            (Some(pipe), None) => Ok(pipe.recv_command().await),
            (None, Some(hk)) => Ok(hk.recv().await.map(CtlCommand::from)),
            (None, None) => Ok(None),
        }
    }
}

impl Default for WinHotkeyRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WinHotkeyRouter {
    fn drop(&mut self) {
        if let Some(tid) = self.thread_id.take() {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.thread_handle.take() {
            let _ = handle.join();
        }
    }
}

#[async_trait]
impl HotkeyRouter for WinHotkeyRouter {
    fn backend_name(&self) -> &'static str {
        "win32_register_hotkey+named_pipe"
    }

    async fn register_defaults(&mut self) -> Result<()> {
        if self.bind_pipe && self.pipe.is_none() {
            self.pipe = Some(NamedPipeCtlServer::bind_default()?);
        }
        if self.hotkey_rx.is_some() {
            return Ok(());
        }

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (tid_tx, tid_rx) = std::sync::mpsc::sync_channel::<u32>(1);

        let handle = std::thread::Builder::new()
            .name("lexigame-win32-hotkeys".into())
            .spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let tid = GetCurrentThreadId();
                let _ = tid_tx.send(tid);

                for b in DEFAULT_WIN_HOTKEYS {
                    if let Err(e) = RegisterHotKey(None, b.id, b.modifiers, b.vk) {
                        tracing::warn!(id = b.id, error = %e, "RegisterHotKey failed");
                    }
                }

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    if msg.message == WM_HOTKEY {
                        let id = msg.wParam.0 as i32;
                        if let Some(b) = DEFAULT_WIN_HOTKEYS.iter().find(|b| b.id == id) {
                            let _ = tx.send(b.action);
                        }
                    } else {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                for b in DEFAULT_WIN_HOTKEYS {
                    let _ = UnregisterHotKey(None, b.id);
                }
            })
            .map_err(|e| LexiGameError::Hotkey(format!("spawn Win32 hotkey thread: {e}")))?;

        self.thread_id = tid_rx.recv().ok();
        self.thread_handle = Some(handle);
        self.hotkey_rx = Some(rx);
        Ok(())
    }

    async fn next_action(&mut self) -> Result<Option<HotkeyAction>> {
        match (&mut self.pipe, &mut self.hotkey_rx) {
            (Some(pipe), Some(hk)) => {
                tokio::select! {
                    act = pipe.recv() => Ok(act),
                    act = hk.recv() => Ok(act),
                }
            }
            (Some(pipe), None) => Ok(pipe.recv().await),
            (None, Some(hk)) => Ok(hk.recv().await),
            (None, None) => Ok(None),
        }
    }

    fn is_uipi_blocked(&self) -> bool {
        detect_uipi_elevation_warning()
    }
}
