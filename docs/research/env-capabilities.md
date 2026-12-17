# LexiGame Local Host Environment Capabilities & Cross-Packaging Report

**Target Workspace:** `/home/charlie/.gemini/antigravity/scratch/lexigame`
**Probe Mode:** Strictly read-only inspection (no system packages installed, no system state modified).
**Date of Probe:** 2026-12-15

---

## 1. Executive Summary & Immediate Buildability Verdict

This workstation runs **Fedora Linux 45 (KDE Plasma Desktop Edition)** on **x86_64** with **KDE Plasma / KWin 6.8.4** under a live **Wayland** session (`WAYLAND_DISPLAY=wayland-1`) plus **XWayland 24.1.15** (`DISPLAY=:0`), **1.5x fractional display scaling** (`1920x1080` physical -> `1280x720` logical), **xdg-desktop-portal 1.22.1** (`kde` 6.8.4 + `gtk` 1.15.3 backends), and **PipeWire 1.6.12 / WirePlumber 0.5.19**.

### What Can Be Built, Run, and Tested Right Here (Zero System Package Installs)

| Candidate Stack | Local Build & Run Status (As-Is) | Blocking Gaps / Notes |
|---|---|---|
| **Python 3.15 + PySide6 (6.11.2)** | **READY IMMEDIATELY** | `PySide6 6.11.2` (`QtCore`, `QtWidgets`, `QtGui`, `QtDBus`, `QtWebEngineWidgets`, `QtQuick`, `QtMultimedia`, `QtTextToSpeech`, `QtSql` + `QSQLITE`), `opencv-python 5.1.0`, `numpy 2.5.5`, `pillow 12.3.0`, `RapidFuzz 3.14.5`, `dbus-next 0.2.3`, `dasbus 1.7`, `evdev 1.9.3` are pre-installed. `layer-shell-qt 6.8.4` (`liblayer-shell.so`) is installed, though `PySide6.QtWaylandClient` Python bindings are absent (must configure shell integration via `QT_WAYLAND_SHELL_INTEGRATION` / `libLayerShellQtInterface.so.6` or KWin/portal mechanisms). |
| **Python 3.15 + PyGObject (GTK3 / WebKit2GTK 4.1)** | **READY IMMEDIATELY** | `gi 3.58.1` with `Gtk 3.0`, `Gtk 4.0`, `WebKit2 4.1`, `Adw 1`, `Gst 1.0`, `AyatanaAppIndicator3 0.1`, `GdkX11 3.0` work out-of-the-box. (`WebKit 6.0` and `GdkWayland 3.0` GI typelibs are absent; `GdkWayland-4.0.typelib` is present). |
| **Python 3.12 (`uv` managed) + Web/OCR/Test Wheels** | **READY (with offline cache / online PyPI)** | `uv 0.12.7` has `cpython-3.12.14` and `cpython-3.11.16` pre-installed locally, plus `~/.cache/uv` wheels for `pytest`, `playwright`, `fastapi`, `pydantic`, `numpy`, `pillow`, `httpx`, `ruff`, `mypy`. Host has live PyPI access outside sandbox; note Python 3.15 is bleeding-edge so ML/OCR wheels (`onnxruntime`, `rapidocr-onnxruntime`) are safer on `uv --python 3.12`. |
| **Rust Core + Pure-Rust / X11 / Wayland (`egui` / `iced` / `slint`)** | **PARTIALLY READY** | `rustc 1.96.0`, `cargo 1.96.0`, `gcc 16.2.1`, `cmake 4.3.0`, `wayland-devel 1.26.0`, `wayland-protocols-devel 1.50`, `libX11-devel 1.8.13`, `libxcb-devel 1.17.0`, `libxkbcommon-devel 1.13.1`, `glib2-devel` are installed. **Blocker:** `clang` / `libclang` are missing, so any Rust crate requiring `bindgen` (`pipewire-rs`, `libspa-sys`, `tesseract-sys`) fails to compile without `dnf install clang-devel`. `libdbus-1`, `openssl`, `sqlite3`, `alsa`, `libpulse` `-devel` headers are also missing (use pure-Rust `zbus`, `rustls`, and `rusqlite` with `bundled` feature via `gcc`). |
| **Tauri v2 (Rust + WebKit2GTK)** | **BLOCKED (missing system `-devel` RPMs)** | `cargo-tauri` / `tauri-cli` are not installed, **all** Linux Tauri C/GTK/WebKit development headers are missing (`gtk+-3.0`, `webkit2gtk-4.1`, `javascriptcoregtk-4.1`, `libsoup-3.0`, `ayatana-appindicator3-0.1`, `librsvg-2.0` `.pc` files `MISSING`; runtime `.so` libs exist, `-devel` RPMs do not), and `libgtk-layer-shell.so.0` / `gtk4-layer-shell` are not installed. Requires `sudo dnf install` before `cargo tauri` can link or use `gtk-layer-shell` on this machine. |
| **Electron** | **NETWORK REQUIRED + NO CACHE** | `node v22.23.2`, `npm 10.9.8`, `bun 1.4.0` are installed, but no `electron`, `electron-builder`, or Chromium binaries are cached locally. |
| **Windows Cross-Compilation from Linux** | **NOT AVAILABLE LOCALLY** | Only `x86_64-unknown-linux-gnu` Rust target is installed; `mingw-w64`, `lld`, `llvm-rc`, `cargo-xwin`, `zig`, `wine`, `makensis`, `osslsigncode`, `pyinstaller`, `nuitka` are all missing. Windows packaging/testing requires **GitHub Actions `windows-latest`** (or installing cross-tools). |

---

## 2. Host OS, Hardware, and Live Desktop Environment

### 2.1 OS, Kernel & Hardware
Observed via `uname -a`, `/etc/os-release`, `lscpu`, `lspci`, `free -h`, `df -h`, `vulkaninfo --summary`, `eglinfo -B`:

- **Distro:** `Fedora Linux 45 (KDE Plasma Desktop Edition)`, `ID=fedora`, `VERSION_ID=45`, `VARIANT_ID=kde`
- **Kernel:** `Linux 7.3.8-300.fc45.x86_64 #1 SMP PREEMPT_DYNAMIC Sun Dec 6 18:01:07 UTC 2026 x86_64`
- **CPU:** `11th Gen Intel(R) Core(TM) i5-1145G7 @ 2.60GHz` — 8 logical CPUs, supports `avx2`, `avx512f`, `avx512_vnni`, `fma` (favorable for CPU ONNX inference).
- **Memory & Disk:** `15 GiB` RAM + `27 GiB` swap; `/home/charlie` on `/dev/nvme0n1p3` with `339 GiB` available.
- **GPU / Graphics:**
  - `00:02.0 VGA compatible controller: Intel Corporation TigerLake-LP GT2 [Iris Xe Graphics] (rev 01)`
  - `/dev/dri/card1` + `/dev/dri/renderD128`
  - **Mesa 26.2.8**: OpenGL 4.6 Core / 4.6 Compat / OpenGL ES 3.2; EGL 1.5; **Vulkan 1.4.354** (`Intel(R) Iris(R) Xe Graphics (TGL GT2)`) + `llvmpipe` CPU fallback (`GPU1`).
  - **VA-API 1.24.0**: `/usr/lib64/dri-nonfree/iHD_drv_video.so` initializes cleanly.
  - Installed Vulkan implicit layers: `MangoHud` (`0.8.3~rc1`), `VkLayer_FROG_gamescope_wsi`, `VK_LAYER_VALVE_steam_overlay_64`, `VkLayer_MESA_anti_lag`, `VkLayer_MESA_device_select`.

### 2.2 Live KDE Wayland Session, Fractional Scaling & XWayland
Observed on the live user session (`BypassSandbox: true`):

- **Session Env:**
  - `XDG_CURRENT_DESKTOP=KDE`, `XDG_SESSION_DESKTOP=KDE`, `XDG_SESSION_TYPE=wayland`
  - `DESKTOP_SESSION=/usr/share/wayland-sessions/plasma.desktop`
  - `WAYLAND_DISPLAY=wayland-1` (`/run/user/1000/wayland-1`)
  - `DISPLAY=:0` (XWayland sockets `/tmp/.X11-unix/X0`, `X1`)
  - `XDG_RUNTIME_DIR=/run/user/1000`, `DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus`
  - `QT_IM_MODULE=fcitx`, `GTK_IM_MODULE=fcitx`, `QT_WAYLAND_RECONNECT=1`
- **Compositor & KDE Stack Versions:**
  - `kwin 6.8.4` (`kwin-6.8.4-1.fc45.x86_64`), `plasmashell 6.8.4` (`plasma-workspace-6.8.4-1.fc45.x86_64`)
  - `kwayland-6.8.4`, `kf6-kwindowsystem-6.32.0`, `kf5-kwindowsystem-5.116.0`
  - `layer-shell-qt-6.8.4-1.fc45.x86_64` (`/usr/lib64/libLayerShellQtInterface.so.6.8.4` and `/usr/lib64/qt6/plugins/wayland-shell-integration/liblayer-shell.so`)
  - `kglobalacceld-6.8.4`, `kf6-kglobalaccel-6.32.0`
  - `kpipewire-6.8.4` (`libKPipeWire.so.6`, `libKPipeWireDmaBuf.so.6`, `libKPipeWireRecord.so.6`)
  - `xorg-x11-server-Xwayland 24.1.15-1.fc45`, `xwaylandvideobridge-0.5.2-1.fc45`, `gamescope-3.16.31-1.fc45`
- **Display Geometry & Fractional DPI Scaling (`kscreen-doctor -o`):**
  - Output `1 eDP-1`: Physical mode `1920x1080@60.00`
  - **`Scale: 1.5`** -> Logical desktop geometry: **`0,0 1280x720`**
  - **Architectural Implication:** LexiGame **must** handle fractional scaling (`1.5x`) consistently between Wayland logical overlay coordinates (`1280x720`), ScreenCast PipeWire buffer / Spectacle pixel coordinates (`1920x1080`), and XWayland coordinates (which may be compositor-scaled depending on KDE settings).

### 2.3 Wayland Compositor Protocols Advertised by `kwin_wayland 6.8.4`
Observed directly via `wayland-info` on `wayland-1`:

- **Overlay / Window / Scaling Protocols Present:**
  - `zwlr_layer_shell_v1` (**version 5**) — KWin 6.8.4 natively supports wlr-layer-shell overlays!
  - `org_kde_plasma_shell` (version 8), `org_kde_plasma_window_management` (version 21)
  - `xdg_wm_base` (version 6), `xdg_activation_v1` (version 1), `xdg_wm_dialog_v1` (version 1)
  - `wp_fractional_scale_manager_v1` (version 1), `wp_viewporter` (version 1)
  - `wp_alpha_modifier_v1` (version 1), `ext_background_effect_manager_v1` (version 1)
  - `ext_data_control_manager_v1` (version 1), `wl_data_device_manager` (version 3)
  - `zwp_keyboard_shortcuts_inhibit_manager_v1` (version 1), `zwp_pointer_constraints_v1` (version 1), `wp_pointer_warp_v1` (version 1)
  - `zkde_screencast_unstable_v1` (version 6), `zwp_linux_dmabuf_v1` (version 6)
- **Protocols Installed in `/usr/share/wayland-protocols/` (`1.50`) but NOT Advertised by KWin 6.8.4:**
  - `ext_image_copy_capture_manager_v1` (**ABSENT** on live compositor)
  - `ext_foreign_toplevel_list_v1` (**ABSENT** on live compositor)
  - **Architectural Implication:** Do **not** depend on `ext-image-copy-capture-v1` or `ext-foreign-toplevel-list-v1` on KDE Plasma 6.8.4; use `xdg-desktop-portal` ScreenCast + PipeWire (or `org.kde.KWin.ScreenShot2` / Spectacle fallback) and `org_kde_plasma_window_management` / portal window picker.

### 2.4 `xdg-desktop-portal`, PipeWire, DBus Services & Capture Utilities
- **Portal Packages & Config:**
  - `xdg-desktop-portal-1.22.1-2.fc45`, `xdg-desktop-portal-kde-6.8.4-1.fc45`, `xdg-desktop-portal-gtk-1.15.3-6.fc45`
  - `/usr/share/xdg-desktop-portal/kde-portals.conf`: `default=kde`, `Settings=kde;gtk;`, `Secret=kwallet`, `Notification=plasmanotify`.
- **Live Portal Interfaces & Versions (`gdbus` / `busctl --user` on `org.freedesktop.portal.Desktop`):**
  - `org.freedesktop.portal.ScreenCast` **v6** (`AvailableSourceTypes = 7` [Monitor | Window | Virtual], `AvailableCursorModes = 7`, `CreateSession`, `SelectSources`, `Start`, `OpenPipeWireRemote`)
  - `org.freedesktop.portal.GlobalShortcuts` **v2** (`CreateSession`, `BindShortcuts`, `ListShortcuts`, `ConfigureShortcuts`, `Activated`/`Deactivated` signals)
  - `org.freedesktop.portal.Screenshot` **v2** (`Screenshot`, `PickColor`)
  - `org.freedesktop.portal.RemoteDesktop` **v2**, `org.freedesktop.portal.InputCapture` **v2**, `org.freedesktop.portal.Clipboard` **v1**, `org.freedesktop.portal.GameMode` **v4**
- **Live KWin DBus Services:** `org.kde.KWin`, `org.kde.KWin.ScreenShot2`, `org.kde.kglobalaccel` (hosted by `kwin_wayland`); `org.kde.Spectacle` / `org.kde.spectacle` (activatable).
- **PipeWire & WirePlumber:**
  - `pipewire 1.6.12` (`pipewire-0` & `pipewire-0-manager` sockets active, `pipewire-pulse`, `pipewire-alsa`, `pipewire-jack`)
  - `wireplumber 0.5.19` active
  - GStreamer plugins verified (`gst-inspect-1.0`): `pipewiresrc`, `pipewiresink`, `pulsesink`, `alsasink`, `waylandsink`, `ximagesink` all available.
- **Capture / Clipboard / Input CLI Availability:**
  - **Present:** `/usr/bin/spectacle` (`6.8.4`, supports `-b` background, `-r` region, `-a` active window, `-m` current monitor, `-f` fullscreen, `-o` output, `-c` clipboard, `-n` no-notify, `-R` record), `wl-copy` / `wl-paste` (`wl-clipboard 2.3.0`), `gdbus`, `busctl`, `dbus-send`, `kscreen-doctor`, `gamescope`, `xrandr`, `xprop`, `xdpyinfo`.
  - **Missing (`NOT FOUND`):** `grim`, `slurp`, `xclip`, `xsel`, `xdotool`, `ydotool`, `kdotool`, `qdbus`, `qdbus6`, `xwininfo`, `gtk-layer-shell` (`libgtk-layer-shell.so.0` absent; only `layer-shell-qt 6.8.4` is installed). (Note: `wlroots 0.20.2` library RPM is installed, though `grim`/`slurp` are not).

---

## 3. Sandbox vs. Live Host Execution Constraints

Important for any automated agent or CI runner executing commands on this machine:

| Aspect | Default Terminal Sandbox (`BypassSandbox: false`) | Live Host (`BypassSandbox: true`) |
|---|---|---|
| **Network / DNS** | Blocked (`curl` fails exit 6: Could not resolve host) | **Online** (`HTTP/2 200` verified to `pypi.org/simple/`, `index.crates.io/config.json`, `registry.npmjs.org/vite`) |
| **`/run/user/1000` & Wayland** | Isolated empty `/run/user` mount; `XDG_RUNTIME_DIR` unset/invalid | Active (`WAYLAND_DISPLAY=wayland-1`, `pipewire-0`, `bus`) |
| **`/tmp/.X11-unix` (XWayland)** | Isolated empty `/tmp/.X11-unix` mount | Active (`X0`, `X1` at `DISPLAY=:0`) |
| **Capabilities / Seccomp** | `CapEff=0`, `NoNewPrivs=1`, `Seccomp=2`; `/usr/bin/kwin_wayland` returns `Operation not permitted` | Normal user session access (`busctl --user`, `wayland-info`, `kscreen-doctor` work) |
| **Headless Qt Testing** | **`QT_QPA_PLATFORM=offscreen` works inside sandbox** (verified `PySide6` `QApplication`, `QImage`, `QTextToSpeech`, `QSqlDatabase`) | Live Wayland/XWayland GUI windows work |

---

## 4. Toolchains, System `-devel` Headers & Offline Caches

### 4.1 Compilers, Build Systems & Native Toolchains
- **C / C++ & Build Tools:**
  - `gcc 16.2.1` / `g++ 16.2.1` (`Red Hat 16.2.1-3`), `cmake 4.3.0`, `ninja 1.13.2`, `meson 1.12.1`, `pkg-config 2.5.1`, `make 4.4.1`, `wayland-scanner`
  - **Missing:** `clang`, `clang++`, `libclang.so`, `lld`, `patchelf`, `appimagetool`, `linuxdeploy`.
- **Rust / Cargo:**
  - `rustc 1.96.0 (ac68faa20 2026-05-25)`, `cargo 1.96.0`, `rustup 1.29.0` (`clippy` & `rustfmt` installed)
  - Installed target: **only `x86_64-unknown-linux-gnu`**
  - Verified `rustc` compiles and executes native binaries inside sandbox.
  - **Cargo cache (`~/.cargo/registry/cache/index.crates.io-1949cf8c6b5b557f`):** 543 `.crate` tarballs cached (includes `tokio`, `reqwest`, `axum`, `serde`, `serde_json`, `rusqlite 0.40.0`, `libsqlite3-sys 0.38.0`, `rustls`, `aws-lc-rs`, `openssl-src`, `hyper`, `tower`, `chrono`). **Not cached:** `tauri`, `wry`, `tao`, `egui`, `eframe`, `iced`, `slint`, `zbus`, `ashpd`, `pipewire`, `ort`, `xcap`, `global-hotkey`, `windows`.
- **Node.js / Bun:**
  - `node v22.23.2`, `npm 10.9.8`, `npx 10.9.8`, `corepack 0.34.6` (`/home/charlie/.local/bin/`)
  - `bun 1.4.0` (`/home/charlie/.bun/bin/bun`)
  - **Missing:** `pnpm`, `yarn`, `deno`, `vitest`, `electron-builder`, `electron-forge`.
  - Global npm contains only `corepack` and `npm`. `~/.npm/_npx` has `@electron/asar` and `chrome-devtools-mcp`. `~/.bun/install/cache` has 92 entries.

### 4.2 Python Ecosystem & Fedora 44->45 Upgrade Hazard
- **System Python:** `/usr/bin/python3` -> **Python 3.15.2** (`pip 26.1.2`, `python3-devel 3.15.2`).
- **`uv` Toolchain:** `/home/charlie/.local/bin/uv` **0.12.7**, with pre-downloaded interpreters:
  - `cpython-3.12.14-linux-x86_64-gnu` (`~/.local/share/uv/python/cpython-3.12-linux-x86_64-gnu/bin/python3.12`)
  - `cpython-3.11.16-linux-x86_64-gnu` (`~/.local/share/uv/python/cpython-3.11-linux-x86_64-gnu/bin/python3.11`)
- **Pre-installed System Python 3.15 Packages (Ready Offline):**
  - **GUI:** `PySide6 6.11.2` + `shiboken6 6.11.2` (`QtCore`, `QtWidgets`, `QtGui`, `QtDBus`, `QtQuick`, `QtQml`, `QtQuickControls2`, `QtWebEngineWidgets`, `QtWebEngineCore`, `QtWebChannel`, `QtMultimedia`, `QtTextToSpeech`, `QtSql`, `QtSvg`, `QtOpenGL`, `QtTest`), `PyGObject 3.58.1` (`gi`), `wxPython 4.2.5` (GTK3), `pycairo 1.28.0`.
  - **Vision / Arrays / Fuzzy:** `opencv-python 5.1.0.95` (`cv2 5.1.0`), `numpy 2.5.5`, `pillow 12.3.0`, `RapidFuzz 3.14.5`, `dlib 20.0.1`.
  - **DBus / Input / Audio / HTTP / Storage:** `dbus-next 0.2.3`, `dasbus 1.7`, `dbus-python 1.5.1`, `evdev 1.9.3`, `libevdev 0.13.1`, `xkbregistry 0.3`, `PyAudio 0.2.13`, `httpx 0.28.1`, `requests 2.34.2`, `sqlite3` (stdlib).
  - **Missing on Python 3.15:** `onnxruntime`, `rapidocr_onnxruntime`, `pytesseract`, `playwright`, `pytest`, `fsrs`, `spacy`, `nltk`, `mss`, `jeepney`.
- **CRITICAL: Orphaned Python 3.14 User Packages Hazard:**
  - `/usr/bin/python3` upgraded from 3.14 to 3.15, leaving packages in `~/.local/lib/python3.14/site-packages/` (`onnxruntime 1.29.0`, `sherpa_onnx 1.13.6`, `playwright 1.63.0`, `pytest 9.1.1`, `py3langid 0.4.0`, `keyboard 0.13.5`, `fastapi 0.133.1`, `pydantic 2.13.5`, `sqlalchemy 2.1.3`).
  - Consequently, `~/.local/bin/pytest`, `~/.local/bin/playwright`, `~/.local/bin/onnxruntime_test`, `~/.local/bin/sherpa-onnx-cli` all fail with `ModuleNotFoundError` because their shebang is `#!/usr/bin/python3` (now 3.15.2).
  - **Recommendation:** Do **not** rely on bare `pytest` / `playwright` from `~/.local/bin` or assume Python 3.15 has PyPI wheels for `onnxruntime` / `rapidocr` / `spacy`. Use explicit project virtualenvs via `uv` — e.g., `uv venv --python 3.12` (unless consuming Fedora's system `python3-pyside6` 6.11.2 directly, where `/usr/bin/python3` is Python 3.15.2).
- **`uv` Offline Wheel Cache (`~/.cache/uv/wheels-v6/pypi/`):** Contains cached wheels for `pytest`, `pytest-asyncio`, `playwright` (Python package only; no browser downloads in `~/.cache/ms-playwright`), `ruff`, `mypy`, `numpy`, `pillow`, `pydantic`, `fastapi`, `uvicorn`, `httpx`, `jeepney`, `secretstorage`, `scipy`, `lxml`.

### 4.3 `pkg-config` & System `-devel` Headers Matrix
Only **43 `*-devel` RPMs** are installed (`rpm -qa '*-devel'`). Runtime shared libraries exist for many toolkits, **but their C/C++ development headers (`.pc` / `/usr/include/`) are mostly absent**:

| Library / Area | Runtime Binary / `.so` | `pkg-config` / `-devel` Headers | Impact |
|---|---|---|---|
| **Wayland Core & Protocols** | `libwayland-client.so.0` (1.26.0) | **YES:** `wayland-client 1.26.0`, `wayland-server`, `wayland-egl`, `wayland-protocols 1.50` | Rust/C Wayland clients compile locally. |
| **X11 / XCB / XKB** | `Xwayland 24.1.15`, `libX11`, `libxcb` | **YES:** `x11 1.8.13`, `xcb 1.17.0` (+ `shm`, `randr`, `composite`, `damage`, `xfixes`, `xtest`, `xinput`, `shape`), `xext 1.3.6`, `xkbcommon 1.13.1`, `xkbregistry` | X11/XCB screen capture & input compile locally (note standalone `xfixes.pc`/`xtst.pc` missing, use `xcb-xfixes`/`xcb-xtest`). |
| **GLib / Cairo / Pango / Fonts / Evdev** | Yes | **YES:** `glib-2.0`, `gio-2.0`, `cairo`, `pango`, `freetype2`, `fontconfig`, `harfbuzz`, `libevdev`, `libxml-2.0`, `python3-devel 3.15.2` | Native text/2D rendering & evdev compile locally. |
| **GTK3 / GTK4 / WebKit2GTK / AppIndicator** | `gtk3 3.24.52`, `gtk4 4.24.2`, `webkit2gtk4.1 2.54.3`, `libayatana-appindicator-gtk3` + GI typelibs | **NO (`MISSING`):** `gtk+-3.0`, `gtk4`, `webkit2gtk-4.1`, `webkitgtk-6.0`, `javascriptcoregtk-4.1`, `libsoup-3.0`, `ayatana-appindicator3-0.1`, `librsvg-2.0` | **Tauri v2 Rust build blocked** without `dnf install *-devel`; **PyGObject (`gi`) GTK3 + WebKit2 4.1 works now**. |
| **Qt6 (`qt6-qtbase` 6.11.2, `layer-shell-qt` 6.8.4)** | Full Qt6 6.11.2 runtime + `PySide6 6.11.2` + `libLayerShellQtInterface.so.6.8.4` | **NO (`MISSING`):** `Qt6Core`, `Qt6Widgets`, `Qt6Gui`, `Qt6WaylandClient`, `/usr/include/qt6/` | **PySide6 6.11.2 works now**; C++/Rust Qt6 linking blocked without `qt6-qtbase-devel`. |
| **DBus / PipeWire / Audio** | `libdbus-1.so.3`, `libpipewire-0.3.so.0` (1.6.12), `libpulse.so.0`, `libasound.so.2`, `portaudio` | **NO (`MISSING`):** `dbus-1`, `libpipewire-0.3`, `libspa-0.2`, `libpulse`, `alsa`, `libudev` (`udev.pc` is data-only) | Rust `pipewire-rs` blocked (missing `pipewire-devel` + `clang`/`libclang`); use pure-Rust `zbus` or Python `dbus-next`/`dasbus`/`gi` + GStreamer `pipewiresrc`. |
| **SQLite / OpenSSL** | `libsqlite3.so.0` (3.54.1), `libssl.so.3` / `libssl.so.4` | **NO (`MISSING`):** `sqlite3`, `openssl` | Python `sqlite3` / `QSQLITE` and Rust `rusqlite` (`bundled`) / `rustls` work without headers. |
| **OCR (`tesseract` / `onnxruntime`)** | `libtesseract.so.5.5.5`, `libleptonica.so.6`, `/usr/share/tesseract/tessdata/eng.traineddata` (`tesseract` CLI **NOT FOUND**) | **NO (`MISSING`):** `tesseract`, `lept`, `libonnxruntime` | C/Rust bindings to system tesseract/onnxruntime lack headers; use Python `onnxruntime`/`rapidocr-onnxruntime` (`uv --python 3.12`) or Rust `ort` prebuilt download (`load-dynamic`). |

---

## 5. OCR, Audio/TTS & Headless Test Capabilities

### 5.1 OCR & Image Processing Ready Now
- `opencv-python 5.1.0.95` (`cv2`), `numpy 2.5.5`, `pillow 12.3.0`, `RapidFuzz 3.14.5` are pre-installed in Python 3.15.
- `tesseract-libs 5.5.5` + `tesseract-langpack-eng 4.1.0` (`eng.traineddata` at `/usr/share/tesseract/tessdata/eng.traineddata`), though the `tesseract` CLI binary and `pytesseract` are not installed.
- `onnxruntime` / `rapidocr-onnxruntime` are not installed in Python 3.15 (`onnxruntime 1.29.0` exists only in orphaned 3.14 site-packages). Installing `onnxruntime` + `rapidocr-onnxruntime` via `uv` into a Python 3.12 venv works online from the host.

### 5.2 TTS & Audio Playback Ready Now
- **System TTS:** `espeak-ng 1.52.0` + `speech-dispatcher 0.12.1` (`spd-say`) installed with English voices (`en-us`, `en-gb`, `en-gb-scotland`, etc.). `piper` is not installed.
- **Qt6 TextToSpeech (`PySide6.QtTextToSpeech`):** Verified in offscreen mode: available engines `['flite', 'kokoro', 'mock', 'speechd']`; `speechd` works immediately with 420 voices. Note: `KokoroTextToSpeechPlugin.so` ships in Fedora's Qt 6.11, but selecting `'kokoro'` fails with `"Kokoro is not installed. Missing: kokoro, torch"`.
- **Audio Output:** `pipewire 1.6.12`, `pipewire-pulse`, `wireplumber 0.5.19`, `PySide6.QtMultimedia`, `PyAudio 0.2.13`, `portaudio 19.7.0`, `aplay`, `paplay`, `ffmpeg`, `gst-launch-1.0` (`pipewiresink`, `pulsesink`, `alsasink`).

### 5.3 Headless & Automated Test Capabilities
- **Missing headless display servers:** `Xvfb`, `weston`, `cage`, `sway` are **NOT FOUND**. (`gamescope 3.16.31` is installed, requires DRM/host display).
- **Missing JS/browser test stacks:** `vitest`, `chromium`, `google-chrome` are **NOT FOUND**; `~/.cache/ms-playwright` does not exist (`firefox 161.0` is installed). `bun test` (via `bun 1.4.0`) and `node --test` (via `node v22.23.2`) work offline for pure JS/TS unit tests.
- **Working Headless GUI/Unit Tests (Verified Inside Sandbox):**
  - `QT_QPA_PLATFORM=offscreen python3` with `PySide6.QtTest` / `QtWidgets` / `QtGui` / `QtSql` (`QSQLITE`) / `QtTextToSpeech` runs completely inside sandbox without display sockets or network.
  - `python3 -m unittest` works natively; `pytest 9.0.3` + `pytest-asyncio 1.3.0` are cached in `~/.cache/uv` for `uv` virtualenvs.
  - `cargo test` works offline inside sandbox for pure-Rust crates and the 543 cached crates.
- **Containerized Clean-Room Testing:** `podman 6.2.1`, `toolbox`, `distrobox`, `flatpak 1.18.6` are installed on the host.

---

## 6. Windows Cross-Packaging & Portability Implications

### 6.1 Local Cross-Build Gap
This Fedora host has **zero Windows cross-compilation or installer-packaging tools installed**:
- `rustup target list --installed` -> only `x86_64-unknown-linux-gnu` (`x86_64-pc-windows-msvc`, `x86_64-pc-windows-gnu` not installed).
- `x86_64-w64-mingw32-gcc`, `lld`, `llvm-rc`, `zig`, `cargo-zigbuild`, `cargo-xwin`, `wine`, `wine64`, `makensis`, `osslsigncode`, `pyinstaller`, `nuitka`, `briefcase`, `electron-builder`, `electron-forge`, `msbuild`, `dotnet` -> **ALL NOT FOUND**.

### 6.2 Stack-Specific Windows Cross-Packaging Implications
1. **Python + PySide6 (+ RapidOCR/ONNX) Packaging:**
   - Python Windows executables (PyInstaller / Nuitka / cx_Freeze / standalone embedded zip) **cannot be cross-built from Linux** because native `.pyd`/`.dll` wheels (`PySide6`, `shiboken6`, `onnxruntime`, `opencv-python`) must match Windows x86_64 ABI.
   - **Recommended workflow:** Develop and test natively on Fedora 45 (Python 3.12 via `uv`, matching Windows Python 3.12 ABI) and package Windows builds on **GitHub Actions `windows-latest`** (`uv sync --frozen` + PyInstaller/Nuitka + NSIS/Inno Setup).
   - **Bonus:** Using `Python 3.12` (instead of Fedora 45's bleeding-edge `3.15`) guarantees uniform binary wheel availability (`PySide6`, `onnxruntime`, `rapidocr-onnxruntime`, `fsrs`, `pywin32`, `winocr`/`winsdk`) across Linux and Windows. (Note: if using Fedora's system `PySide6 6.11.2` locally on 3.15 for rapid prototyping, keep app code compatible with Python >=3.12 and `PySide6 >=6.8` so CI `windows-latest` on Python 3.12 matches cleanly).
2. **Tauri v2 Packaging:**
   - Requires WebView2 + Windows SDK + WiX/NSIS on Windows, AND requires installing ~6 missing `-devel` RPMs (`webkit2gtk4.1-devel`, `gtk3-devel`, `libsoup3-devel`, `libayatana-appindicator-gtk3-devel`, `librsvg2-devel`, `openssl-devel`) + `cargo-tauri` just to compile on this Linux machine.
   - Windows `.msi`/`.exe` installers must be built on **GitHub Actions `windows-latest`** (`tauri-apps/tauri-action`).
3. **Pure Rust (`egui`/`eframe` or `slint`) Cross-Compilation:**
   - Could theoretically cross-compile Windows `.exe` from Linux if `rustup target add x86_64-pc-windows-msvc` + `cargo-xwin` + `lld` were installed, **provided** no `bindgen` C dependencies are used. Even then, Win32 overlay (`WS_EX_NOACTIVATE`, `WS_EX_TOPMOST`, `SetWindowDisplayAffinity`), DXGI Desktop Duplication, `Windows.Media.Ocr`, and `RegisterHotKey` **cannot be executed or verified without Windows** (`wine` is not installed and WinRT OCR fails on Wine anyway).

### 6.3 Recommended CI & Local Verification Strategy (`gh 2.106.1` + `git 2.56.1` Installed)
- **Dual-OS GitHub Actions Matrix:**
  - `windows-latest`: Build Windows binary/installer, run core unit tests + Windows adapter smoke tests (Win32 flags, DXGI/GDI capture mock/live, WinRT OCR / ONNX OCR, SAPI/WinRT TTS).
  - `ubuntu-24.04` (or Fedora 45 container via `podman`): Build Linux binary/AppImage/wheel, run core unit tests + `QT_QPA_PLATFORM=offscreen` GUI tests.
- **Local Verification on This Machine:**
  - Fast offline unit/headless GUI checks inside sandbox (`QT_QPA_PLATFORM=offscreen`, `cargo test`, `bun test`/`node --test`).
  - Live KDE Wayland (`1.5x` fractional scaling, `zwlr_layer_shell_v1` / `kwin 6.8.4`, `ScreenCast v6` + PipeWire, `GlobalShortcuts v2`, `XWayland` game windows) interactive verification directly on the host desktop (`BypassSandbox: true` or native terminal).
