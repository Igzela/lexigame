# LexiGame Engineering Spec: Cross-Platform Floating Overlay, Capture, Hotkeys & App Stack

**Owner:** `res-os-overlay`  
**Target Platforms:** Windows 10 (19041+) / Windows 11, Linux Wayland (KDE KWin, GNOME Mutter, wlroots: Sway/Hyprland/Labwc), Linux X11  
**Primary Architectural Invariant:** External, OS-mediated overlay, capture, and hotkeys — **zero DLL/SO injection, zero swapchain hooks, zero process memory reading, zero `WH_KEYBOARD_LL` / synthetic input hooks**.

---

## 1. Executive Architecture Decision

### Recommended Stack: **Tauri v2 (Rust Core + TypeScript/Web UI)**
With **Slint (`layer-shika` / `winit`)** or **`egui`** designated as the pure-Rust Escape Hatch if WebKitGTK Wayland transparency regressions appear on a target distro during Milestone 1 testing.

#### Why Tauri v2 Wins for LexiGame
1. **Single Native Systems Backend (Zero Serialization Tax):** The Rust core owns Win32 (`windows`), Windows capture (`IDXGIOutputDuplication` + `windows-capture`), Linux Wayland portals (`ashpd` + `pipewire`), X11 (`x11rb`), ONNX OCR (`ort` / `oar-ocr`), FSRS SQLite (`rusqlite`), and low-latency audio (`rodio` + `cpal`) inside one binary — passing cropped `BGRA8` ROI buffers directly in memory without Python/Node IPC serialization.
2. **HTML/DOM Superiority for SLA Comprehension UX:** LexiGame's Live Subtitle Watch requires every word to be clickable, arbitrary multi-line spans to be drag-selectable (`Range` / `Selection`), Ruby/IPA/CJK mixed typography, translucent dark scrims, and progressive learning cards. Web DOM provides this natively; immediate-mode `egui` and declarative `Slint` would require building a custom multi-line rich-text layout and selection engine.
3. **Low Resource Footprint Beside 3D Games:** ~5–15 MB base installer (~25–55 MB with mobile ONNX OCR weights), **~45–90 MB idle RAM**, `<200 ms` startup — avoiding Electron's ~180–400 MB idle RAM and Chromium GPU process contention.
4. **KDE Wayland + wlroots Native Layer-Shell Support:** Unlike Electron (Chromium Ozone uses `xdg_toplevel` only) and PySide6 (no official Python bindings for `layer-shell-qt`), Tauri v2's Linux GTK3 `WebviewWindow` can initialize **`gtk-layer-shell` (`zwlr_layer_shell_v1`)** before mapping (`visible(false)` -> `window.gtk_window()` -> `gtk_layer_init_for_window()` -> `show()`).

#### GUI Stack Comparison Matrix

| Criterion | **Tauri v2** (Recommended) | **Electron** | **PySide6 / Qt6** | **Rust `egui` / `Slint`** (Plan B) |
| :--- | :--- | :--- | :--- | :--- |
| **Windows Overlay** (`TOPMOST`, `NOACTIVATE`, `TRANSPARENT`, `WDA_EXCLUDEFROMCAPTURE`) | Full via Rust `windows` crate + `WM_MOUSEACTIVATE` subclass for WebView2 | Full built-in (`focusable:false`, `setContentProtection`, `setIgnoreMouseEvents`) | Partial via Qt flags; needs `ctypes`/C++ for `WDA_EXCLUDEFROMCAPTURE` & `WM_MOUSEACTIVATE` | Full via `raw-window-handle` + `windows` crate |
| **Linux KDE / wlroots Wayland** (`wlr-layer-shell`) | **Supported** via `visible(false)` + `window.gtk_window()` + `gtk-layer-shell` | **Unsupported** (Chromium Ozone uses `xdg_toplevel`; requires manual KWin rules or XWayland) | **Blocked in pure Python** (no official `layer-shell-qt` Python bindings; needs C++/Shiboken6) | **Supported** (`Slint` `layer-shika` / `sctk`; `egui` via custom `sctk` runner) |
| **Linux GNOME Wayland** | `xdg_toplevel` fallback (or opt-in `--xwayland`) | `xdg_toplevel` + native `GlobalShortcutsPortal` | `xdg_toplevel` fallback | `xdg_toplevel` fallback |
| **Capture / Hotkey / OCR Native Integration** | Direct in-process Rust (`windows`, `ashpd`, `pipewire`, `x11rb`, `ort`) | Requires native Node addons (`napi-rs`) anyway for DXGI/WGC/PipeWire/XShm | Python + C extensions (`onnxruntime`, `winrt`, Cython/dbus); GIL & packaging friction | Direct in-process Rust |
| **Interactive Multi-Line Selection + CJK/IPA/Ruby UI** | **Excellent** (Native DOM spans, CSS, `<ruby>`, virtual scroll) | **Excellent** | Fair (`QTextBrowser` limited; `QWebEngineView` adds full Chromium bloat) | **Weak** (No CSS/Ruby or rich cross-line span selection out of the box) |
| **Base Installer / Idle RAM** | **~5–15 MB** / **~45–90 MB** | **~120–200 MB** / **~180–400 MB** | **~60–120 MB** / **~60–120 MB** | **~3–15 MB** / **~10–30 MB** |

---

## 2. Floating Window Mechanics (Always-On-Top, Non-Activating, Click-Through, DPI)

### 2.1 Windows 10 / Windows 11 Spec

#### A. Extended Window Styles (`GWL_EXSTYLE`)
Configure the overlay `WebviewWindow` with `transparent: true`, `decorations: false`, `alwaysOnTop: true`, `skipTaskbar: true`, `focusable: false`, then apply Win32 styles via `windows::Win32::UI::WindowsAndMessaging`:

| Win32 Style / Flag | Value / Purpose | Engineering Rule & Gotcha |
| :--- | :--- | :--- |
| `WS_EX_TOPMOST` | Places overlay in the topmost standard Z-order band (`HWND_TOPMOST`). | Re-assert non-destructively via `SetWindowPos(hwnd, HWND_TOPMOST, ..., SWP_NOMOVE \| SWP_NOSIZE \| SWP_NOACTIVATE)` only on monitor/mode events; **never** poll `SetWindowPos` in a tight timer loop. |
| `WS_EX_TOOLWINDOW` | Excludes companion dock from `Alt+Tab` switcher and taskbar. | Combine with `skipTaskbar: true`. |
| `WS_EX_NOACTIVATE` | Prevents clicking the overlay from stealing foreground focus (`WM_KILLFOCUS`) from the game. | **WebView2 Pitfall:** WebView2 hosts child HWNDs (`Chrome_WidgetWin_0`, `Chrome_WidgetWin_1`, `Chrome_RenderWidgetHostHWND`) that still attempt activation on mouse click. **Must** subclass/filter `WM_MOUSEACTIVATE` on parent + child WebView2 HWNDs (via `EnumChildWindows`) and return `MA_NOACTIVATE` (`3`) whenever `input_edit_mode == false`. |
| `WS_EX_LAYERED` + `WS_EX_TRANSPARENT` | Enables true OS click-through pass-through to the game beneath. | `WS_EX_TRANSPARENT` **only** passes pointer clicks through when `WS_EX_LAYERED` is also set. Toggle `WS_EX_TRANSPARENT` dynamically when switching between `🔒 Click-Through Lock` and `🔓 Interactive` (or holding Modifier Peek key). |
| `WDA_EXCLUDEFROMCAPTURE` (`0x11`) | `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` (Win10 2004 / Build `19041+`). | Makes DWM completely omit LexiGame's overlay from **both** DXGI Desktop Duplication and WGC frames — preventing recursive self-OCR even when the dock overlaps subtitles. Runtime-check OS build `>= 19041` before calling. |

#### B. Handling Text Input Without Focus Stealing
When `WS_EX_NOACTIVATE` / `set_focusable(false)` is active on Windows, WebView2 cannot receive `keydown` events for typing into a search box or custom note field.
- **State Machine:**
  - `OverlayMode::NonActivating` (default): `WS_EX_NOACTIVATE` set + `WM_MOUSEACTIVATE -> MA_NOACTIVATE`. Word clicks, TTS playback, hint reveals, and FSRS card saves work via pointer events **without** triggering `WM_KILLFOCUS` in the game.
  - `OverlayMode::TextInputActive` (triggered only when user explicitly clicks an `<input>`/`<textarea>` or opens Settings): temporarily strip `WS_EX_NOACTIVATE`, call `SetForegroundWindow(hwnd)` + `MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)`, then restore `WS_EX_NOACTIVATE` on `blur` or `Esc`.

#### C. DPI Scaling & Physical <-> Logical Coordinate Contract
- Declare **`PerMonitorV2`** (`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`) in the Windows application manifest (`tauri.conf.json` / `.manifest`).
- Never mix raw Win32 logical coordinates with physical capture pixels:
  - Query window scale factor: `s_m = GetDpiForWindow(hwnd) as f64 / 96.0` (or `GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI)` for target capture monitor).
  - Handle `WM_DPICHANGED` to keep dock dimensions crisp across mixed-DPI monitors (`100%` + `150%` setups).
  - Canonical conversion (matching `ocr-and-selection.md` §6.1 and `ux-and-game-compat.md` §3.2):
    $$x_{\text{phys}} = \text{round}\big((x_{\text{log}} - X_m) \cdot s_m\big), \quad w_{\text{phys}} = \text{round}(w_{\text{log}} \cdot s_m)$$
    Persist per-game subtitle ROIs in **normalized `[0.0, 1.0]` ratios** relative to capture target dimensions $(W_{\text{phys}}, H_{\text{phys}})$.

#### D. Borderless Windowed vs. Fullscreen Optimizations (FSO) vs. Exclusive Fullscreen (FSE) & ZBIDs
- **DX12 & Windows 11 FSO ("Optimizations for windowed games"):** Modern DX12 games and DX10/11 FSO games use DXGI Flip Model (`Independent Flip` / `Hardware Composed: Independent Flip` via Multiplane Overlays, MPO). When LexiGame's topmost `HWND` sits over the screen, DWM either assigns LexiGame a separate hardware MPO plane or gracefully composites it with ~1-frame overhead.
- **Legacy Exclusive Fullscreen (FSE):** DX9/OpenGL/Vulkan or FSO-disabled DX11 exclusive swapchains take direct display ownership and bypass DWM — **no standard `WS_EX_TOPMOST` HWND can draw over FSE**.
- **Z-Order Bands (`ZBID` / `SetWindowBand`) & `uiAccess="true"`:** Undocumented `SetWindowBand` (`ZBID_UIACCESS`) can float above certain immersive/UWP surfaces only if the manifest declares `uiAccess="true"`, **the binary is Authenticode-signed with a trusted certificate**, and **installed under `Program Files` / `System32`**. It still **cannot** draw over true legacy FSE or Riot Vanguard protected bands, and breaks portable `.exe` execution. Therefore, **LexiGame must NOT rely on `uiAccess="true"` or `SetWindowBand`**; instead, handle FSE/Vanguard via the 4-Tier Fallback UX (`ux-and-game-compat.md` §1.4: Guided Borderless -> Second Monitor -> Mini-HUD -> Hotkey Capture-to-Companion).

---

### 2.2 Linux Window Mechanics (X11, Wayland `wlr-layer-shell`, KDE KWin, GNOME Mutter, XWayland)

#### A. Display Server & Compositor Capabilities Matrix

| Mechanism | **Linux X11** | **KDE Wayland (Plasma 5.27+ / 6)** | **wlroots (Sway, Hyprland, Labwc, River)** | **GNOME Wayland (Mutter)** |
| :--- | :--- | :--- | :--- | :--- |
| **Always-on-Top Protocol** | EWMH `_NET_WM_STATE_ABOVE` + `_NET_WM_WINDOW_TYPE_UTILITY` (or `override_redirect` fallback) | **`zwlr_layer_shell_v1`** (`Layer::Overlay` via `gtk-layer-shell`) | **`zwlr_layer_shell_v1`** (`Layer::Overlay` via `gtk-layer-shell`) | **No `wlr-layer-shell`**. Standard `xdg_toplevel` only (user *"Always on Top"* or optional GNOME Shell Extension). |
| **Non-Activating Overlay** | `WM_HINTS` `InputHint = False` + `_NET_WM_USER_TIME = 0` | `keyboard_interactivity = KeyboardMode::None` (switch to `OnDemand` only for text input) | `keyboard_interactivity = KeyboardMode::None` / `OnDemand` | Not supported on `xdg_toplevel` natively; click temporarily focuses LexiGame. |
| **Click-Through Input Mask** | **`XFixesSetWindowShapeRegion`** (`ShapeInput` empty `XserverRegion` via `x11rb::protocol::xfixes`) | **`gdk_window_input_shape_combine_region`** (GTK3) with empty `cairo::Region` -> `wl_surface.set_input_region` | Same (`wl_surface.set_input_region`) | Compositor/toolkit-limited; use Edge-Collapse / Auto-Hide dock mode. |
| **Global Positioning `(x, y)`** | Full EWMH / X11 `ConfigureWindow` | Edge anchors + pixel margins via `wlr-layer-shell` | Edge anchors + pixel margins via `wlr-layer-shell` | **Forbidden on Wayland `xdg_toplevel`**; user drags once per session / WM remembers. |
| **Fullscreen Game Behavior** | Beware WM **Fullscreen Unredirection** (KWin/Picom bypassing compositor hides overlays; disable unredirection or use Borderless Windowed). | Direct scanout automatically suspends while overlay surface is visible; KWin composites overlay cleanly above Borderless/Fullscreen games. | Compositor renders `Layer::Overlay` above fullscreen surfaces (unless tearing/direct-scanout explicitly locks output). | Fullscreen unredirection + lack of `layer-shell` prevents reliable same-screen docking; use Second Monitor or maximized snip dialog. |

#### B. Tauri v2 + `gtk-layer-shell` Initialization Lifecycle (KDE & wlroots Wayland)
Because GTK3 forbids calling `gtk_layer_init_for_window()` after a `GtkWindow` is realized/mapped:
1. Define the overlay window in `tauri.conf.json` (or `WebviewWindowBuilder`) with **`"visible": false`**.
2. In Tauri `setup()`, detect session & compositor (`WAYLAND_DISPLAY` set and `libgtk-layer-shell.so.0` loadable + `gtk_layer_is_supported()` returns `true` — which is `true` on KDE KWin and wlroots, and `false` on GNOME Mutter and X11).
3. If `gtk_layer_is_supported()`:
   - Retrieve `let gtk_win = webview_window.gtk_window()?;` (`gtk::ApplicationWindow`, GTK3 `gtk ^0.18`).
   - Call `init_for_window(&gtk_win)` -> `set_layer(Layer::Overlay)` -> `set_exclusive_zone(-1)` (so it floats over games without shrinking game viewport!) -> `set_anchor(Edge::Right, true)` (plus user-configured margin) -> `set_keyboard_mode(KeyboardMode::None)`.
   - Set WebKitGTK transparent background (`rgba(0,0,0,0)`).
   - Call `webview_window.show()?`.
   *(Note: If a future Tauri/Tao bump realizes inside `build()` even with `visible(false)`, use `tao::platform::unix::WindowBuilderExtUnix::new_from_gtk_window` on a freshly constructed unmapped `gtk::ApplicationWindow`.)*
4. **Dynamic Click-Through on GTK3 / Wayland:**
   - Do **not** rely solely on rapid `mouseenter`/`mouseleave` JS IPC toggles (which lag by 1 frame asynchronously on Wayland and risk missing fast cursor sweeps).
   - Provide an explicit **Click-Through Lock (`Ctrl+Shift+L`)** + **Modifier Peek (`Alt`)** calling `gdk_window.input_shape_combine_region(Some(&empty_region), 0, 0)` on the realized `GdkWindow`, OR update the Cairo `Region` with the union of interactive widget `getBoundingClientRect()` rectangles only on layout resize!

#### C. Graceful Degradation for Missing `libgtk-layer-shell.so.0`, KDE Rules & GNOME Mutter
- **Runtime Shared Library Observation:** Local environment probing on a standard KDE Plasma Wayland workstation shows `libwebkit2gtk-4.1.so.0`, `libpipewire-0.3.so.0`, `libX11.so.6`, `libXfixes.so.3`, and `libXi.so.6` are present at runtime, whereas **`libgtk-layer-shell.so.0` is NOT preinstalled by default**.
- **Rule:** Never hard-link `libgtk-layer-shell.so.0` as an unconditional dynamic crash risk without packaging it:
  - Bundle `libgtk-layer-shell.so.0` inside AppImage and declare `libgtk-layer-shell0` / `gtk-layer-shell` in `.deb`/`.rpm` dependencies.
  - Also load symbols via `libloading` (or guard gracefully) so if missing, LexiGame falls back to `xdg_toplevel` instead of failing to start.
- **KDE Window Rule Fallback (`xdg_toplevel` mode):** If layer-shell is unavailable, prompt once with a 1-click helper/instructions for KWin Window Rules: match window class -> *Keep above others: Force (Yes)*, *Accept focus: Force (No)*, *Block compositing: Force (No)*.
- **GNOME Mutter Strategy (`wlr-layer-shell` absent):**
  1. **Default Native Wayland Mode:** Runs cleanly as `xdg_toplevel`; user pins *"Always on Top"* (`Alt+Space`) or places LexiGame on a Second Monitor. Flow B1 Drag-Region Snip renders the frozen ScreenCast frame inside a maximized LexiGame snip canvas (bypassing Mutter's block on self-positioned fullscreen overlays).
  2. **Opt-In XWayland Flag (`--xwayland` / `GDK_BACKEND=x11`):** On GNOME, X11 `override_redirect` windows map into Mutter's `META_LAYER_OVERRIDE_REDIRECT` top stack group and support `XFixes` click-through + `(x, y)` positioning. **Trade-offs:** blurry fractional HiDPI scaling under XWayland, potential fullscreen unredirection flickering, and blocked global X11 keygrabs on GNOME >= 49 — therefore strictly opt-in, never default.
  3. **Optional Companion GNOME Extension (Post-MVP):** A tiny D-Bus GNOME Shell extension calling `Meta.Window.make_above()` can be offered optionally for GNOME Wayland single-monitor users.

#### D. Critical Linux WebKitGTK Rendering Pitfalls (Verified)
1. **NVIDIA + WebKitGTK DMABUF Crash (`Error 71` / Blank Window):** WebKitGTK's DMABUF renderer crashes or renders blank on NVIDIA proprietary drivers. **Fix:** At the top of `main()` before spawning threads or GTK, detect NVIDIA (`/sys/module/nvidia` or `/proc/driver/nvidia/version` exists) and **only then** set `WEBKIT_DISABLE_DMABUF_RENDERER=1`. Do **not** force it unconditionally on AMD/Intel Mesa, where disabling DMABUF can trigger `EGL_BAD_PARAMETER` aborts.
2. **AppImage `linuxdeploy` `GDK_BACKEND=x11` Trap:** Standard `linuxdeploy-plugin-gtk` scripts often force `GDK_BACKEND=x11`, silently breaking `gtk-layer-shell` by forcing XWayland! LexiGame's custom AppImage `AppRun` hook must preserve native Wayland (`GDK_BACKEND=wayland` when `WAYLAND_DISPLAY` is present unless `--xwayland` is passed).

---

## 3. Screen Capture & Global Hotkeys Without Game Hooking

### 3.1 Cross-Platform Capture Backend Architecture

| Platform | Primary Capture API | Secondary / Fallback API | Performance & Format Notes | Self-Exclusion Strategy |
| :--- | :--- | :--- | :--- | :--- |
| **Windows 10/11** | **DXGI Desktop Duplication** (`IDXGIOutputDuplication` via `windows` crate) | **`Windows.Graphics.Capture` (WGC)** via `windows-capture` crate (for occluded target HWNDs or DDA-blocked laptops) | DDA: `<2 ms` GPU crop readback, zero yellow border on unpackaged apps. WGC: `DrawBorderSettings::WithoutBorder` requires **Win11 (22000+) / Win10 20348+ AND MSIX `graphicsCaptureWithoutBorder`**; unpackaged `.exe` gets yellow border (guard `IsBorderRequired` via `ApiInformation::IsPropertyPresent` to avoid `0x80004002` `E_NOINTERFACE`). | **`SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`** (Win10 `19041+`) — DWM omits LexiGame from both DDA & WGC automatically. |
| **Linux Wayland** (KDE, GNOME, wlroots) | **`xdg-desktop-portal` `ScreenCast` + PipeWire** (`ashpd` + `pipewire` crates) | **One-off Snip Fallbacks:** `spectacle -b -n -o` (KDE), `grim` (`wlr-screencopy`, **wlroots only**, fails on KWin/Mutter), `org.freedesktop.portal.Screenshot` | Persist approval via `PersistMode::ExplicitlyRevoked` (`persist_mode=2`) + saved `restore_token` (user grants permission **once**). Prefer `SourceType::Window` targeting the game window; map `MemFd`/`MemPtr` SHM buffers cleanly to `BGRA8`. Avoid `KWin.ScreenShot2` (`X-KDE-DBUS-Restricted-Interfaces`) & `Shell.Screenshot` (blocked). | **`SourceType::Window`** captures only the game surface (overlay excluded!). When using `SourceType::Monitor`, mask/hide overlay rect or pause Watch during overlap. |
| **Linux X11** | **MIT-SHM `XShmGetImage`** (`x11rb::protocol::shm`) | **`XGetImage`** (`x11rb::protocol::xproto::get_image`, remote/no-SHM fallback) | `XShmGetImage` reads ROI rectangle directly via shared memory (`<5 ms`, zero X socket copy). Supports direct `(x, y, w, h)` subregion crop. | Target game `Window` ID or mask LexiGame overlay rect (`screen_rect_px`). |

#### Critical Windows Capture Engineering Details
1. **NVIDIA Optimus / MUXless Hybrid Laptop Bug (`DXGI_ERROR_UNSUPPORTED` / `0x887a0004`):** Never pass `NULL` (`D3D_DRIVER_TYPE_HARDWARE`) blindly to `D3D11CreateDevice` when initializing `IDXGIOutputDuplication`. Enumerate `IDXGIFactory1::EnumAdapters1`, locate the `IDXGIAdapter1` that owns the target `IDXGIOutput` (typically the **iGPU** wired to the laptop display), and create the `ID3D11Device` **on that exact adapter**. If a monitor moves to dGPU (MUX / external HDMI), fall back dynamically to re-enumerating or WGC.
2. **HDR Color Formats (`R16G16B16A16_FLOAT` / `R10G10B10A2_UNORM`):** When Windows HDR is active, DDA / WGC deliver FP16 scRGB (`R16G16B16A16_FLOAT`) or 10-bit PQ (`R10G10B10A2_UNORM`). Normalize to `BGRA8` SDR (linear/PQ -> sRGB clamp + soft Reinhard tone-map) before handing `CaptureFrame` to OCR so HDR white subtitles aren't clipped or washed out.
3. **Device Reset Resilience:** Catch `DXGI_ERROR_ACCESS_LOST` (UAC prompt, lock screen, fullscreen mode toggle) and recreate `IDXGIOutputDuplication` with exponential backoff (`100 ms -> 500 ms -> 2 s`).

#### Critical Linux Wayland Capture Engineering Details
1. **First-Time Portal UX:** On launch of Watch/Snip on Wayland, call `ashpd::desktop::screencast::Screencast` with `SelectSourcesOptions` (`SourceType::Window | SourceType::Monitor`, `CursorMode::Hidden` or `Metadata`, `PersistMode::ExplicitlyRevoked`, and stored `restore_token` from SQLite config). If `restore_token` is valid, KDE Plasma 5.27+/6 and GNOME 42+ silently resume the PipeWire stream on future runs with **zero dialog**.
2. **PipeWire Frame Pacing for Low CPU:** Never decode/copy every 60–144 Hz PipeWire frame! Keep a single ring/latest-frame slot inside the PipeWire callback, copy **only the ROI crop** (or full frame only on Snip hotkey trigger) at the OCR sampler cadence (`4–8 Hz`), keeping background CPU `<1%`.
3. **Standardized Future Protocol:** Track `ext-image-copy-capture-v1` (emerging compositor-neutral Wayland capture protocol) as a future zero-portal enhancement once KWin/Mutter/wlroots ship it broadly.

---

### 3.2 Cross-Platform Global Hotkeys

| Platform | Mechanism | Anti-Cheat & Privilege Behavior | Known Limitations & Fallback |
| :--- | :--- | :--- | :--- |
| **Windows 10/11** | **`RegisterHotKey`** (`WM_HOTKEY` + `MOD_NOREPEAT`) on dedicated message thread | Safe public OS API; **zero** per-keystroke context switch (unlike `WH_KEYBOARD_LL`), **never** triggers EAC/BattlEye/Vanguard hook detections; works alongside Raw Input games. | **UIPI Boundary:** If the game runs **As Administrator** and LexiGame runs unelevated, Windows UIPI drops `RegisterHotKey` while the elevated game has focus. Surface an explicit status indicator (*"Game elevated — run LexiGame elevated or run game normally for hotkeys"*). |
| **Linux Wayland (Tier 1)** | **`org.freedesktop.portal.GlobalShortcuts`** (`ashpd::desktop::global_shortcuts`) | Fully compositor-sanctioned (`xdg-desktop-portal-kde` on Plasma 5.27+/6, `xdg-desktop-portal-gnome` on **GNOME 48+**, `xdg-desktop-portal-hyprland`). | **Mandatory `.desktop` Identity:** App **must** install a matching reverse-DNS `.desktop` file (`io.lexigame.LexiGame.desktop`) or GNOME silently rejects shortcut registration. Note: `tauri-plugin-global-shortcut` / `global-hotkey` crates.io stable release still lacks merged Wayland portal support (PR #172), so LexiGame calls `ashpd` directly! |
| **Linux X11 (Tier 2)** | **`XInput2` `XI_RawKeyPress`** (or `XGrabKey` with `0`, `LockMask`, `Mod2Mask`, `LockMask \| Mod2Mask`) | `XI_RawKeyPress` on root window ignores NumLock/CapsLock mask permutations and **observes** chords without swallowing keys needed by games. | XWayland `XGrabKey` requires KDE's *"Allow legacy X11 apps to read keystrokes"* setting and is blocked on GNOME >= 49 when unfocused. |
| **Linux Universal (Tier 3)** | **UNIX Domain Socket / CLI Trigger (`lexigame-ctl trigger <action>`)** | Zero permissions required, `<5 ms` local IPC latency. | Essential fallback for **Sway, Labwc, GNOME < 48**, or headless setups lacking `GlobalShortcuts` portal: user binds DE shortcut natively to `lexigame-ctl trigger snip`. |

---

## 4. Packaging, Build & Distribution Strategy

### 4.1 Windows Packaging
- **Primary Distribution:** **NSIS (`.exe`) & MSI (`.msi`)** via `tauri build`, with `webView2InstallationMode: { "type": "downloadBootstrapper" }` (keeps installer small; or `embedBootstrapper` for offline).
- **Optional Borderless-WGC Build:** **MSIX** package declaring `<uap11:Capability Name="graphicsCaptureWithoutBorder"/>` for Windows 11 users who rely on WGC window-isolated capture without the yellow border.
- **Prerequisites (Build):** MSVC Build Tools, Windows 10/11 SDK, Rust toolchain (`x86_64-pc-windows-msvc`). Cross-build cleanly via GitHub Actions `windows-latest` runner.

### 4.2 Linux Packaging
- **Primary Formats:** **`.deb`**, **`.rpm`**, and **`.AppImage`** (note: build/package on an older baseline LTS container such as Ubuntu 22.04 for broad `glibc` compatibility).
  - Explicitly declare runtime dependencies in `.deb`/`.rpm`: `libwebkit2gtk-4.1-0` / `webkit2gtk4.1`, `libgtk-layer-shell0` / `gtk-layer-shell`, `pipewire` (`libpipewire-0.3`), `xdg-desktop-portal`.
  - **AppImage Custom Wrapper:** Bundle `libgtk-layer-shell.so.0` inside the AppImage and ensure `AppRun` does **not** inject `GDK_BACKEND=x11`.
  - **Mandatory `.desktop` File:** Install `io.lexigame.LexiGame.desktop` with `StartupWMClass` / app ID matching `ashpd` portal identity so `GlobalShortcuts` & `ScreenCast` `restore_token` persist properly.
- **Flatpak Caution:** Avoid Flatpak as the primary overlay distribution format unless `xdg-desktop-portal` + `wlr-layer-shell` socket permissions are explicitly tested — Flatpak sandboxing breaks `XFixes`/XWayland fallback and restricts direct socket triggers (`lexigame-ctl`).
- **Local Dev Build Note (Observed on KDE Wayland Dev Host):** Runtime `.so` libs (`libwebkit2gtk-4.1.so.0`, `libpipewire-0.3.so.0`, `libXfixes.so.3`, `libXi.so.6`) are present, while `-devel` pkg-config headers (`webkit2gtk-4.1`, `gtk+-3.0`, `gtk-layer-shell-0`, `libpipewire-0.3`, `xfixes`, `xi`) must be installed in the Linux build container/workstation before `cargo build`.

---

## 5. Actionable Crate & Module Blueprint + Cross-Module Contracts

### 5.1 Verified Rust Backend Crate Stack (`Cargo.toml` Architecture)

| Subsystem | Verified Crate(s) | Platform Scope | Responsibility |
| :--- | :--- | :--- | :--- |
| **App Shell & WebView** | `tauri` (v2), `tao` | All | Window lifecycle, IPC commands/events, tray, asset protocol |
| **Windows Native & Capture** | `windows` (Win32 + WinRT), `windows-capture` | `#[cfg(target_os = "windows")]` | `WS_EX_*`, `WM_MOUSEACTIVATE`, `WDA_EXCLUDEFROMCAPTURE`, `GetDpiForWindow`, `RegisterHotKey`, DXGI DDA, WGC fallback |
| **Linux Wayland Overlay** | `gtk-layer-shell` (`0.8.x`, `gtk ^0.18`), `gdk` (`^0.18`), `cairo-rs` | `#[cfg(target_os = "linux")]` | `zwlr_layer_shell_v1` `Layer::Overlay`, `KeyboardMode::None/OnDemand`, `input_shape_combine_region` |
| **Linux Portals & PipeWire** | `ashpd` (`screencast`, `global_shortcuts`), `pipewire` | `#[cfg(target_os = "linux")]` | `ScreenCast` + `PersistMode` `restore_token`, PipeWire video stream, `GlobalShortcuts` portal |
| **Linux X11 Fallback** | `x11rb` (`shm`, `xfixes`, `xinput`, `xproto`) | `#[cfg(target_os = "linux")]` | `XShmGetImage`, `XFixesSetWindowShapeRegion` click-through, `XI_RawKeyPress` / `XGrabKey` |
| **Global Hotkeys (X11/Win)** | `global-hotkey` (or direct `RegisterHotKey` + `x11rb` + `ashpd` unified trait) | All | Unified `HotkeyRouter` emitting `HotkeyAction` events |
| **OCR, NLP, Storage, Audio** | `ort`, `oar-ocr`/`rapidocr-core`, `fast_image_resize`, `rusqlite`, `rodio`, `cpal` | All | Aligned with `ocr-and-selection.md` and `nlp-and-translation.md` |

### 5.2 Cross-Module Contracts (`os_compat` <-> `ocr_pipeline` <-> `ui`)

#### 1. Capture Frame Output (`os_compat` -> `ocr_pipeline`, aligned with `ocr-and-selection.md` §6.1)
```rust
pub struct ScreenRectPx { pub x: i32, pub y: i32, pub w: u32, pub h: u32 }

pub struct CaptureFrame {
    pub frame_id: u64,
    pub timestamp_ms: u64,
    pub source_mode: SourceMode,        // SubtitleWatch | ManualSnip
    pub monitor_id: String,             // e.g. "DISPLAY1" | "DP-1" | "window:<id>"
    pub dpi_scale: f64,                 // physical_px / logical_px
    pub screen_rect_px: ScreenRectPx,   // ROI origin & extent in physical pixels
    pub pixel_format: PixelFormat,      // Always normalized to BGRA8
    pub width: u32,
    pub height: u32,
    pub bgra_bytes: Vec<u8>,            // Cropped physical pixel buffer (stride = width * 4)
}
```

#### 2. Overlay Control & Hotkey IPC (`os_compat` <-> Tauri Frontend UI)
- **Tauri Commands (Frontend -> Rust):**
  - `set_overlay_click_through(locked: bool)` -> toggles `WS_EX_TRANSPARENT` (Win) / empty `cairo::Region` (Wayland) / `XFixes` `ShapeInput` (X11).
  - `set_overlay_input_focus(editing: bool)` -> switches `NonActivating <-> TextInputActive` (`WS_EX_NOACTIVATE` + `MA_NOACTIVATE` on Win; `KeyboardMode::None <-> OnDemand` on Wayland).
  - `set_overlay_dock_state(state: Expanded | MiniHud | CollapsedPill, edge: Left | Right, width_log: u32)` -> updates layer-shell margins/size or Win32 `SetWindowPos` preserving `SWP_NOACTIVATE`.
  - `get_platform_capabilities() -> PlatformCapabilities`: reports `{ os, session_type: "wayland_layershell" | "wayland_xdg" | "x11" | "win32", supports_noactivate, supports_click_through, supports_self_exclusion, hotkey_backend, capture_backend }` so the UI honestly adapts GNOME/Exclusive-Fullscreen guidance without silent failures.
- **Tauri Events (Rust -> Frontend):**
  - `lexigame://hotkey` (`"snip" | "cursor_lookup" | "toggle_watch" | "toggle_click_through" | "toggle_dock"`)
  - `lexigame://capture-status` (`"active" | "drm_black_frame" | "access_lost" | "portal_cancelled"`)

---

## 6. Risk Register & Milestone-1 Verification Checklist

| Risk | Severity | Concrete Mitigation | M1 Verification Gate |
| :--- | :--- | :--- | :--- |
| **`gtk-layer-shell` init panics after GTK realize** | High | Always construct overlay `visible: false` (or `new_from_gtk_window`), check `gtk_layer_is_supported()`, call `init_for_window()` before `.show()`. | Launch on KDE Plasma 6 Wayland; verify overlay floats above fullscreen borderless game without stealing focus. |
| **Missing `libgtk-layer-shell.so.0` crashes startup** | High | Bundle `.so` in AppImage, declare in `.deb`/`.rpm`, and `libloading`-guard symbols with `xdg_toplevel` fallback. | Boot release artifact on clean KDE Fedora/Ubuntu VM without dev packages installed. |
| **WebView2 `Chrome_WidgetWin_1` steals game focus on click** | High | Subclass parent + WebView2 child HWNDs (`EnumChildWindows`), return `MA_NOACTIVATE` on `WM_MOUSEACTIVATE` unless `TextInputActive`. | Click subtitle words over a Borderless DX11/DX12 game on Win11; verify game never triggers `WM_KILLFOCUS` / auto-pause. |
| **NVIDIA WebKitGTK DMABUF crash / AMD `EGL_BAD_PARAMETER`** | High | Set `WEBKIT_DISABLE_DMABUF_RENDERER=1` in `main()` **only** when NVIDIA kernel driver is detected. | Smoke-test AppImage on both NVIDIA proprietary and AMD Mesa KDE Wayland systems. |
| **Optimus laptop DXGI DDA `0x887a0004` (`DXGI_ERROR_UNSUPPORTED`)** | Medium | Create `ID3D11Device` on the `IDXGIAdapter1` owning the target `IDXGIOutput`; auto-fall back to WGC if unsupported. | Verify monitor capture on hybrid iGPU+dGPU Windows laptop. |
| **GNOME Wayland lacks `wlr-layer-shell` & global positioning** | Medium | Detect Mutter (`!gtk_layer_is_supported()`), surface clear 1-time *"Pin Always on Top / Second Monitor"* card, and open frozen ScreenCast snip inside maximized viewport. | Verify Watch + Snip + `GlobalShortcuts` (GNOME 48+) / `lexigame-ctl` (GNOME <48) on GNOME Wayland session. |
