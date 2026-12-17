# LexiGame Build, Packaging & Game Compatibility Guide
# LexiGame 编译构建、打包与全平台游戏兼容性指南

This guide covers building LexiGame from source on Linux and Windows 10/11, runtime data/codec requirements, scientific learning workflow calibration, Zero-Touch anti-cheat architecture, and practical setup steps across every supported display environment.

本文档包含 LexiGame 在 Linux 与 Windows 10/11 上的源码构建、本地数据布局、科学学习方法论、零侵入防作弊边界，以及各操作系统与游戏场景的实战配置指南。

---

## 1. Building from Source / 从源码构建

LexiGame follows **ADR-001** (`docs/research/verification-and-synthesis.md`): a Pure-Rust `egui` + `smithay-client-toolkit` + `x11rb` + `windows` workspace designed to compile cleanly without `webkit2gtk`, `libgtk-layer-shell`, `libclang`/`bindgen`, `openssl-sys`, or `alsa-sys` on Linux.

### 1.1 Linux Prerequisites & Build / Linux 依赖与编译

#### Ubuntu / Debian (`22.04+ / 24.04`)

```bash
sudo apt-get update && sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config \
  libwayland-dev libxkbcommon-dev libx11-dev \
  libxcb1-dev libxcb-shm0-dev libxcb-xfixes0-dev libxcb-shape0-dev \
  libxcb-randr0-dev libxcb-xinput-dev \
  libfontconfig1-dev libfreetype6-dev libglib2.0-dev \
  python3-gi gir1.2-gstreamer-1.0 gir1.2-gst-plugins-base-1.0 \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-pipewire \
  desktop-file-utils
```

#### Fedora (`42+ / 45`)

Notice that default Fedora KDE workstations often already carry the Wayland/X11/GLib/fontconfig `-devel` headers plus `python3-gobject` and `gstreamer1`-`pipewire` runtime plugins—no `clang`, `webkit2gtk4.1-devel`, or `alsa-lib-devel` required:

```bash
# Only needed if starting from a minimal Fedora image:
sudo dnf install -y \
  gcc pkgconf-pkg-config wayland-devel libxkbcommon-devel \
  libX11-devel libxcb-devel fontconfig-devel freetype-devel glib2-devel \
  python3-gobject gstreamer1-plugins-base gstreamer1-plugins-good pipewire-gstreamer \
  desktop-file-utils
```

#### Build, Self-Test & Package (Linux)

```bash
# 1. Build offline SQLite dictionary & verify query schema/latency
python3 scripts/build_lexicon.py --output data/lexicon.db
python3 scripts/build_lexicon.py --self-test

# 2. Verify PipeWire GStreamer bridge (uses videotestsrc, works headless/CI)
/usr/bin/python3 helpers/pw_screencast_bridge.py --self-test

# 3. Preview or fetch ONNX PP-OCR models + libonnxruntime
python3 scripts/fetch_ocr_models.py --dry-run
# python3 scripts/fetch_ocr_models.py

# 4. Run Rust tests & build release binaries
cargo test --workspace
cargo build --release --workspace

# 5. Stage portable tarball (and optionally AppImage if appimagetool is installed)
./packaging/linux/package-linux.sh --version 0.1.0 --bin-dir target/release --out-dir dist
```

- **Optional Audio Feature (`native-audio`)**: On Linux, default builds use `LinuxCliAudioSink` (`pw-play` -> `paplay` -> `aplay` -> `gst-launch-1.0`) so `alsa-lib-devel` is never required. To compile `rodio`/`cpal` directly on Linux, install `alsa-lib-devel` / `libasound2-dev` and pass `--features native-audio` to `lexigame-os`.
- **Desktop Entry Identity**: Install `packaging/linux/io.lexigame.LexiGame.desktop` into `~/.local/share/applications/` (or use `install-user.sh` from the packaged tarball) so `xdg-desktop-portal` `GlobalShortcuts` v2 and `ScreenCast` `restore_token` persist cleanly.

---

### 1.2 Windows 10 / 11 Prerequisites & Build / Windows 构建与打包

#### Prerequisites

1. **Visual Studio Build Tools 2022** (Desktop development with C++ + Windows 10/11 SDK, providing `mt.exe` and MSVC linker).
2. **Rust (`x86_64-pc-windows-msvc`)** via `rustup`.
3. **Python 3.12+** (for building `lexicon.db` and fetching OCR weights).
4. **NSIS 3.x** (`makensis` — for building `LexiGame-*-setup.exe`).

#### Build & Package (PowerShell)

```powershell
# 1. Build & verify offline lexicon.db
python scripts\build_lexicon.py --output data\lexicon.db
python scripts\build_lexicon.py --self-test

# 2. Run tests (including Windows backend & WASAPI Shared native-audio)
cargo test --workspace
cargo test -p lexigame-os --features native-audio
cargo build --release --workspace --target x86_64-pc-windows-msvc

# 3. Build NSIS installer (.exe)
makensis `
  /DVERSION=0.1.0 `
  /DBIN_DIR=..\..\target\x86_64-pc-windows-msvc\release `
  /DDATA_DIR=..\..\data `
  /DROOT_DIR=..\.. `
  packaging\windows\installer.nsi
```

#### Windows Runtime Notes (WebP & MSVC)

- **WebP Screenshots**: LexiGame encodes compressed game ROI crops (`<= 1280×720`) directly in-process via Rust's pure-Rust/bundled WebP encoder—no Microsoft Store WebP extension is required.
- **MSVC Redistributable**: The prebuilt ONNX Runtime binary (`onnxruntime.dll`) fetched by `scripts\fetch_ocr_models.py` depends on the **Microsoft Visual C++ 2015–2022 Redistributable (x64)**. If your system lacks it, install `vc_redist.x64.exe` from Microsoft or rely on Windows' built-in `Windows.Media.Ocr` fast path (requires the Windows English OCR optional language feature).
- **Per-User Manifest (`packaging/windows/lexigame.manifest`)**: Declares `PerMonitorV2` DPI awareness, Windows 10/11 compatibility GUIDs, UTF-8 active codepage, and `asInvoker` (`uiAccess="false"`) so `RegisterHotKey` operates in the same integrity level as standard games.

---

## 2. Local Data & Media Layout / 本地数据与媒体目录布局

All runtime user data, SQLite WAL databases, and Dual-Coding media live under one unified root (Seam 5):

- **Linux**: `$XDG_DATA_HOME/lexigame/` (defaults to `~/.local/share/lexigame/`)
- **Windows**: `%LOCALAPPDATA%\LexiGame\` *(intentionally outside Roaming `%APPDATA%` to avoid syncing large caches)*

### Runtime Binaries & Environment Overrides

- **Desktop App Binary**: `lexigame` (Linux) / `lexigame.exe` (Windows) — Wayland `app_id` & X11 `StartupWMClass`: `io.lexigame.LexiGame`
- **IPC Control CLI**: `lexigame-ctl` (Linux) / `lexigame-ctl.exe` (Windows)
- **Supported Environment Variables**:
  - `LEXIGAME_DATA_DIR`: Override root data directory (`lexigame.db`, `media/`, `models/`)
  - `LEXIGAME_LEXICON_DB`: Override read-only `lexicon.db` path
  - `LEXIGAME_PW_BRIDGE`: Override path to `helpers/pw_screencast_bridge.py` (set automatically by `lexigame-launch.sh`)
  - `LEXIGAME_MODELS_DIR`: Override ONNX PP-OCR models directory
  - `LEXIGAME_ORT_LIB`: Override explicit `libonnxruntime.so` / `onnxruntime.dll` path
  - `LEXIGAME_CTL_SOCKET`: Override UNIX domain socket path for `lexigame-ctl` (Linux)

```text
<DATA_ROOT>/
├── lexigame.db                         # User FSRS-5 state, IRT theta_zipf, encounter logs, lore overrides
├── lexicon.db                          # Read-only offline dictionary, irregular inflections, MWE & Zipf DB
├── media/
│   ├── screenshots/<xx>/<sha256>.webp  # Deduplicated ROI crops (WebP Q82, <= 1280x720)
│   └── audio/<voice>/<sha256>.opus     # Cached TTS pronunciation clips (or .wav)
└── models/                             # PP-OCRv4/v5 ONNX detection & recognition weights + ORT shared lib
```

---

## 3. Zero-Touch Anti-Cheat Guarantee / 零侵入防作弊保证

LexiGame treats anti-cheat safety as a strict architectural invariant:

| Cheat Vector (Never Used) | LexiGame External Mechanism | Why Anti-Cheats Permit It |
| :--- | :--- | :--- |
| DLL / `.so` / `LD_PRELOAD` injection | Separate native user-space window (`WS_EX_TOPMOST` / `wlr-layer-shell` / `xdg_toplevel`) | Zero code loaded into game address space |
| DirectX / Vulkan / OpenGL hooks | OS compositor capture (`IDXGIOutputDuplication`, WGC, PipeWire ScreenCast, `XShmGetImage`) | Identical to OBS Studio / Snipping Tool |
| `OpenProcess` / `ReadProcessMemory` / `/proc/<pid>/mem` | Public window title / `WM_CLASS` / `app_id` inspection only | Zero process handle or memory boundary access |
| `WH_KEYBOARD_LL` / `SendInput` / `/dev/input` | OS-routed `RegisterHotKey`, Portal `GlobalShortcuts`, `XI_RawKeyPress` / `XGrabKey`, or UDS CLI | Discrete chord notification only; zero input interception or macros |
| Self-capture feedback loop | `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (`Win10 >= 19041`) / Window stream or ROI rect mask | DWM omits LexiGame from captures automatically |

---

## 4. Practical Game Compatibility Setup Guide / 分平台游戏兼容性实战指南

### 4.1 Windows 10 (19041+) & Windows 11

1. **Recommended Display Mode — Borderless Windowed + Win11 Flip Model (FSO)**:
   - Set your game to **Borderless Windowed** (*Windowed Fullscreen* / 无边框窗口模式).
   - On **Windows 11**, open *Settings -> System -> Display -> Graphics -> Default graphics settings* and keep **Optimizations for windowed games (窗口化游戏优化)** **ON**.
   - **Why**: Modern DX12 titles and Win11 FSO-upgraded DX10/11 titles run in **DXGI Flip Model (Independent Flip / Hardware MPO)**, giving native Exclusive Fullscreen scanout latency while allowing LexiGame's `WS_EX_TOPMOST | WS_EX_NOACTIVATE` overlay to sit cleanly on top without triggering `WM_KILLFOCUS` pauses.
   - **Legacy Exclusive Fullscreen (FSE)** bypasses DWM completely: no zero-hook external `HWND` can draw above FSE. Switch to Borderless Windowed or use the 4-tier fallback below.

2. **Anti-Cheat Specific Guidance / 主流反作弊指南**:
   - **Easy Anti-Cheat (EAC) & BattlEye (BE) & VAC**: Fully safe and functional in **Borderless Windowed** or **Second Monitor Mode**. Never pair LexiGame with third-party DLL borderless-injection tools on protected games.
   - **Riot Vanguard (`vgk.sys` — *Valorant*, *League of Legends*)**:
     - Safe from bans (zero injection / `RegisterHotKey` only), **but Vanguard strictly blocks `BitBlt` scraping and may hide same-screen topmost overlays over the game surface**.
     - **Recommended Setup for Vanguard**: Use **Second Monitor Mode** (Display 1 game, Display 2 LexiGame dock) with **Borderless Windowed** and display-level DXGI/WGC capture, or use **Tier 4 Hotkey Freeze-Snip (`Ctrl+Shift+S`)**.

3. **Windows HDR Note / HDR 显示器说明**:
   - When Windows HDR is active, DXGI Desktop Duplication and WGC deliver **FP16 scRGB (`R16G16B16A16_FLOAT`)** or **10-bit PQ (`R10G10B10A2_UNORM`)** buffers. LexiGame automatically applies linear/PQ-to-sRGB Reinhard tone-mapping into `BGRA8` before OCR so bright white/yellow HDR subtitles never wash out or clip.

4. **Hybrid Optimus Laptops & Elevation (UIPI) / 双显卡笔记本与权限隔离**:
   - **Optimus / MUXless Laptops**: LexiGame enumerates `IDXGIFactory1::EnumAdapters1` to bind the `IDXGIOutput` to its owning iGPU/dGPU adapter automatically, falling back to `Windows.Graphics.Capture` if DXGI output ownership moves.
   - **Admin Elevation (UIPI)**: Do **not** launch games *"As Administrator"* unless strictly required. Windows UIPI drops global `RegisterHotKey` messages to an unelevated LexiGame process while an elevated game holds foreground focus.

5. **Second-Monitor Mode (Zero Occlusion, Zero MPO Contention) / 副屏伴学模式**:
   - Ideal for competitive shooters, Vanguard games, or older DX9 titles locked to Exclusive Fullscreen: run your game on **Monitor 1** and place LexiGame expanded on **Monitor 2**. Capture runs silently on Monitor 1 (`<1%` CPU), streaming clickable subtitles, `句式拆解`, and FSRS saves to Monitor 2 with zero HUD overlap.

---

### 4.2 Linux KDE Plasma Wayland (`Plasma 5.27+ / 6.x`)

KDE Plasma Wayland is LexiGame's flagship Linux desktop environment:

1. **Native `wlr-layer-shell` Overlay (Zero GTK Layer-Shell Required)**:
   - Via `smithay-client-toolkit` (`sctk`), LexiGame binds `zwlr_layer_shell_v1` directly on `Layer::Overlay` with `exclusive_zone(-1)` (does not shrink your game viewport!) and `KeyboardMode::None` (switches to `OnDemand` only when you click a text search/settings field).
   - **Click-Through Lock (`Ctrl+Shift+L`)** clears the Wayland input region (`wl_surface.set_input_region` with an empty `wl_region`) so combat clicks pass straight through; holding the **Peek Modifier (`Alt`)** temporarily restores hit-testing.

2. **First-Run `ScreenCast` Portal Permission (`restore_token`)**:
   - On your first Subtitle Watch or Snip, `xdg-desktop-portal-kde` opens the system screen-share prompt.
   - **Tip**: Choose **Window (`SourceType::Window`)** targeting your game window whenever possible! Window capture automatically omits LexiGame's overlay surface and persists approval via `PersistMode::ExplicitlyRevoked` (`restore_token`) so future sessions start silently with **zero prompt**.
   - If you choose **Entire Screen (`SourceType::Monitor`)** (useful when a game spawns sub-windows), LexiGame automatically masks its own dock rectangle before running OCR.
   - Frame transport uses `/usr/bin/python3` + `PyGObject` `Gst 1.0` (`pipewiresrc` in `helpers/pw_screencast_bridge.py`).

3. **Fractional Scaling (`1.25x` / `1.5x`)**:
   - KDE Wayland uses `wp_fractional_scale_manager_v1` (e.g., `1920×1080` physical at `1.5x` -> `1280×720` logical).
   - LexiGame tracks physical capture pixels separately from logical dock layout and stores all per-game Watch ROIs as **normalized `[0.0, 1.0]` ratios**, so changing display scale or window resolution keeps subtitle boxes aligned automatically.

4. **Global Hotkeys (`GlobalShortcuts` v2)**:
   - Ensure `io.lexigame.LexiGame.desktop` is installed (`~/.local/share/applications/` or `/usr/share/applications/`) with `StartupWMClass=io.lexigame.LexiGame`. KDE `xdg-desktop-portal` registers global chords cleanly via `org.freedesktop.portal.GlobalShortcuts`.

---

### 4.3 Linux GNOME Wayland (`Mutter`)

GNOME Mutter deliberately omits `zwlr_layer_shell_v1` and restricts apps from programmatically moving windows globally:

1. **Window Docking & Always-on-Top Fallback**:
   - LexiGame detects the missing `zwlr_layer_shell_v1` global at startup and opens cleanly as a standard `xdg_toplevel` surface.
   - Right-click LexiGame's header or press `Alt+Space` -> enable **"Always on Top" (总是置顶)** and drag the compact dock once to your preferred screen edge (or place it on a **Second Monitor**).
   - **Mode B Screen Snip**: On trigger, LexiGame captures a frozen ScreenCast frame *first* and renders the selection canvas inside a maximized LexiGame snip viewport so tooltip text never disappears before you draw the crop box.

2. **Global Shortcuts (GNOME `48+` vs GNOME `< 48`)**:
   - **GNOME 48+**: Supports `org.freedesktop.portal.GlobalShortcuts` natively once `io.lexigame.LexiGame.desktop` is installed.
   - **GNOME `< 48`**: `GlobalShortcuts` portal is unavailable—bind GNOME Custom Shortcuts (*Settings -> Keyboard -> Keyboard Shortcuts -> Custom Shortcuts*) directly to `lexigame-ctl`:
     - Screen Snip: `lexigame-ctl trigger snip`
     - Cursor Lookup: `lexigame-ctl trigger cursor-lookup`
     - Toggle Subtitle Watch: `lexigame-ctl trigger toggle-watch`
     - Toggle Click-Through Lock: `lexigame-ctl trigger toggle-click-through`
     - Toggle Dock Collapse: `lexigame-ctl trigger toggle-dock`

3. **Opt-In `--xwayland` Flag**:
   - `lexigame-launch.sh --xwayland` falls back to X11/XWayland if desired, **but is not default**: XWayland introduces blurry fractional scaling, potential fullscreen unredirection flicker, and blocked background X11 keygrabs on GNOME `>= 49`.

---

### 4.4 Linux X11

- Uses EWMH `_NET_WM_STATE_ABOVE` + `WM_HINTS` `InputHint=False` (non-activating clicks), `XFixesSetWindowShapeRegion` for click-through lock, `XShmGetImage` (`<5 ms` shared-memory ROI capture), and `XI_RawKeyPress` / `XGrabKey` (masking NumLock `Mod2` and CapsLock `Lock`).
- **Important WM Setting (Fullscreen Unredirection)**: If your window manager suspends compositing for fullscreen windows (e.g., KDE *"Allow applications to block compositing"* or Picom `--unredir-if-possible`), external overlays cannot draw over fullscreen games. Either set the game to **Borderless Windowed** or disable compositor unredirection for that window.

---

### 4.5 Proton / Wine / Steam Deck / Emulators

- **Proton / Wine / Bottles / Lutris**: Always run **LexiGame natively on the Linux host**—never inside the Wine/Proton prefix and with zero `WINEDLLOVERRIDES`. Host PipeWire ScreenCast or X11 `XShm` captures Proton games transparently.
- **Steam Deck / SteamOS**:
  - **Desktop Mode (Handheld or Docked): Full Support** — runs KDE Plasma Wayland (`zwlr_layer_shell_v1` + PipeWire ScreenCast + `GlobalShortcuts`).
  - **Gaming Mode (`Gamescope`) Constraint**: Gamescope isolates a single fullscreen game surface and does not permit arbitrary third-party floating companion docks over active gameplay. Switch to **Desktop Mode** (or dock with a secondary display) for live LexiGame sessions.
- **RetroArch & Standalone Emulators** (Dolphin, PCSX2, RPCS3, PPSSPP, Ryujinx, ScummVM, DOSBox):
  1. **Disable heavy CRT / scanline shaders**: Horizontal scanlines slice pixel-font glyph strokes and hurt OCR accuracy.
  2. **Use Windowed / Borderless with Integer Scaling** and select LexiGame's **`pixel` font profile**, which applies strict integer nearest-neighbor upscaling (`2x`/`3x`) so crisp 5×7 bitmap fonts remain razor-sharp.

---

## 5. 4-Tier Fallback Ladder for Exclusive Fullscreen & Protected Games / 独占全屏四级回退策略

| Tier | Mode | Best For |
| :--- | :--- | :--- |
| **Tier 1** | **Guided Borderless Windowed** | Default DX10/11/12/Vulkan games (with Win11 FSO or KDE Wayland compositing) |
| **Tier 2** | **Second Monitor Companion** | Dual-monitor setups, Riot Vanguard titles, or stubborn Exclusive Fullscreen games |
| **Tier 3** | **Portable Mini-HUD (`360×96 px`) / Edge Pill (`28×96 px`)** | Action games with tight screen margins |
| **Tier 4** | **Hotkey Freeze-Snip (`Ctrl+Shift+S`) -> Session Inbox** | Legacy DX9/OpenGL Exclusive Fullscreen on a single monitor (saves frame + OCR to inbox for zero-rush review) |

If LexiGame detects consecutive near-black captured frames (`luminance stddev < 1.0`), it automatically pauses OCR and displays a clear non-blocking notice pointing to **DRM/HDCP protection** or **Exclusive Fullscreen** rather than burning CPU.

---

## 6. Scientific Learning Loop Reference / 科学学习闭环参考

1. **In-Game Micro-Lookup (`<30 ms` offline dict, `<3 s` glance)**:
   - **Flow-First (`flow_instant`, default for action games)**: Reveals context-matched Chinese gloss, lemma (`slain -> slay`), POS, IPA, TTS audio, and register tag immediately.
   - **Scaffolded (`scaffolded`, optional for CRPGs/VNs)**: Shows Tier 0/1 structural + English cue first so you actively retrieve before pressing `Space` to reveal Chinese (Bjork's Desirable Difficulties).
   - **Clause Breakdown (`句式拆解`)**: Click `[Analyze]` or drag across wrapped lines for literal chunk alignment, main/subordinate clauses, tense/aspect/mood, and reusable grammar frames.
2. **1-Click Dual-Coding Save (`S`)**:
   - Saves word/chunk + sentence + WebP game screenshot + TTS audio to local SQLite (`lexigame.db`) with zero external Anki daemon required (optional AnkiConnect / `.apkg` export supported).
3. **Post-Session 90-Second Visual Cloze Review**:
   - Presents **masked game screenshot + Cloze sentence + optional sentence TTS**, steps cleanly through **Tier 0 -> Tier 1 -> Tier 2** hints with a **Hint-Capped FSRS-5 grading guard**, and computes personalized parameters automatically once `>= 200` authentic review logs accumulate.
