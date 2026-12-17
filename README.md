# LexiGame — Cross-Platform Zero-Touch Game English Companion

**Play any game, understand deeply ("学懂"), and retain durably ("学会") — natively on Linux (Wayland / X11) and Windows 10/11 with zero DLL injection.**

**LexiGame 是一款跨平台（Linux Wayland/X11 & Windows 10/11）零侵入防作弊游戏英语学习悬浮伴侣：不注入 DLL、不 Hook 渲染管线、不读游戏内存，让你在任何游戏中边玩边“学懂”地道英语、并用科学间隔重复真正“学会”。**

---

## Core Design Pillars / 核心设计理念

### 1. Scientific SLA & Cognitive Retention Methodology / 科学语言习得方法论

LexiGame rejects pseudo-science and passive word-list cramming. Every UI interaction and database table maps directly to peer-reviewed Second Language Acquisition (SLA) and cognitive memory research (detailed citations in [`docs/research/learning-science.md`](docs/research/learning-science.md)):

| Principle / 科学原理 | What LexiGame Actually Does / LexiGame 实现机制 |
| :--- | :--- |
| **Krashen `i+1` + Nation Lexical Coverage + IRT** | Quantifies proficiency on the logarithmic **SUBTLEX Zipf** scale ($\theta_{\text{Zipf}}$ via 1PL logistic IRT) targeting **95%–98% coverage**. A **4-stage Fantasy-Lore Filter** strips invented proper nouns (*Malenia*, *Novigrad*) while preserving real literary/archaic English (*slay*, *usurp*, *blight*, *forfeit*). |
| **FSRS-5 Spaced Repetition** | Embedded **FSRS-5** (`fsrs-rs`, 19 weights including same-day short-term stability $w_{17}, w_{18}$) models **Difficulty ($D$)**, **Stability ($S$)**, and **Retrievability ($R$)**—eliminating SM-2 "ease hell" with ~20%–30% fewer reviews. Passive sightings never falsely inflate FSRS `stability`. |
| **Paivio Dual Coding Theory** | Every saved flashcard binds **4 channels**: target lemma + authentic game sentence, IPA + cached neural TTS audio, a compressed **WebP game screenshot crop** (`<= 1280×720`, target masked during review), and game/register context. |
| **Desirable Difficulties (Bjork / Finn & Metcalfe)** | Adapts to play pace: **Flow-First** instant meaning during real-time combat, optional **Scaffolded** mode in CRPGs/VNs, and **4-tier progressive hint disclosure** in post-session Cloze review (with a Hint-Capped FSRS grading guard). |
| **Noticing & Involvement Load (Schmidt / Laufer & Hulstijn)** | Uncluttered live stream highlights at most **2 `i+1` targets per line** plus due FSRS badges, tracks cross-game natural encounters (`N >= 3` gentle save nudges), and turns high-need gameplay curiosity into active Cloze generation. |
| **Lexical Approach & Clause Scaffolding (`句式拆解`)** | Matches separable phrasal verbs (*ward ... off*) and gaming slang (*aggro*, *proc*, *poise*, *iframe*) via Aho-Corasick, supports cross-line span selection, and breaks complex RPG sentences into literal chunk alignments, main/subordinate clauses, tense/aspect/mood, and inversions (`Should he seek...`). |

---

### 2. Zero-Touch Anti-Cheat Guarantee / 零注入防作弊安全承诺

Legacy hook-based translators inject DLLs (`LunaHost32.dll`, `LD_PRELOAD`) or hook graphics swapchains (`Present`, `vkQueuePresentKHR`) and read process memory—behaviors indistinguishable from game cheats. **LexiGame never touches the game process:**

- **Zero DLL / `.so` / `LD_PRELOAD` injection** — runs strictly as an independent OS user-space companion process.
- **Zero D3D / OpenGL / Vulkan swapchain hooks** — captures pixels only via OS compositor APIs (`IDXGIOutputDuplication` / `Windows.Graphics.Capture`, `xdg-desktop-portal` ScreenCast + PipeWire, X11 `XShmGetImage`).
- **Zero `OpenProcess` / `ReadProcessMemory` / `/proc/<pid>/mem`** — reads only public window title / `WM_CLASS` / Wayland `app_id` metadata for per-game ROI profile selection.
- **Zero `WH_KEYBOARD_LL` / `SendInput` / `/dev/input` hooks** — routes hotkeys via OS-sanctioned APIs (`RegisterHotKey`, `org.freedesktop.portal.GlobalShortcuts`, X11 `XI_RawKeyPress` / `XGrabKey`, or `lexigame-ctl` UNIX domain socket).
- **Self-Capture Exclusion** — uses `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` on Windows 10 (`19041+`)/11 and window-targeted capture or overlay ROI masking on Linux so LexiGame never OCRs its own window.

> **Honest Limits / 坦诚边界**: Because LexiGame refuses process injection, it cannot overlay legacy **Exclusive Fullscreen** swapchains or capture **DRM/HDCP**-protected surfaces, and Riot Vanguard may hide same-screen topmost overlays over Valorant/LoL. Use **Borderless Windowed** (recommended), **Second Monitor Mode**, **Mini-HUD**, or **Tier 4 Hotkey Freeze-Snip**—see [`docs/BUILD_AND_COMPATIBILITY.md`](docs/BUILD_AND_COMPATIBILITY.md).

---

### 3. Platform & Game Compatibility Summary / 平台与游戏兼容性总览

| Platform / 平台 | Overlay & Focus / 悬浮与防抢焦点 | Screen Capture / 屏幕捕获 | Global Hotkeys / 全局热键 |
| :--- | :--- | :--- | :--- |
| **Windows 10 (`19041+`) / 11** | `WS_EX_TOPMOST \| WS_EX_NOACTIVATE \| WS_EX_TOOLWINDOW`, `WS_EX_TRANSPARENT` click-through, `PerMonitorV2` DPI | DXGI Desktop Duplication (Optimus iGPU-matched + HDR tone-map) & WGC fallback | `RegisterHotKey` (`WM_HOTKEY`, keep game unelevated) |
| **Linux KDE Plasma Wayland** (`5.27+ / 6.x`) | Native **`zwlr_layer_shell_v1`** (`Layer::Overlay`, `KeyboardMode::None/OnDemand`), empty `wl_region` click-through, `1.5x` fractional scaling | `xdg-desktop-portal` **ScreenCast v6** (`restore_token`) + PipeWire helper (`pw_screencast_bridge.py`) | `org.freedesktop.portal.GlobalShortcuts` v2 + `lexigame-ctl` UDS |
| **Linux GNOME Wayland** (`Mutter`) | Honest `xdg_toplevel` fallback (no `wlr-layer-shell`; use *"Always on Top"* / Second Monitor / maximized Snip) | `xdg-desktop-portal` ScreenCast + PipeWire (`restore_token`) | `GlobalShortcuts` (**GNOME 48+**) / `lexigame-ctl` DE shortcuts (`GNOME < 48`) |
| **Linux X11** | `_NET_WM_STATE_ABOVE` + `InputHint=False` + `XFixes` click-through (disable WM fullscreen unredirection) | `XShmGetImage` (`x11rb`) | `XI_RawKeyPress` / `XGrabKey` + `lexigame-ctl` |
| **Proton / Wine / Steam Deck** | Native Linux host overlay (zero Wine prefix tweaks); **Steam Deck Desktop Mode** full support; Gaming Mode Gamescope precluded | Host PipeWire ScreenCast / X11 `XShm` | Host portal / DE shortcuts |

---

## Pure-Rust Architecture (ADR-001) / 纯 Rust 原生架构

Under [`docs/research/verification-and-synthesis.md`](docs/research/verification-and-synthesis.md) (ADR-001), LexiGame runs as a lightweight pure-Rust native workspace (`egui` + `smithay-client-toolkit` + `x11rb` + `windows` crate + `ort` dynamic ONNX PP-OCR + `rusqlite` bundled + `fsrs`) with **zero `webkit2gtk`, zero `libgtk-layer-shell`, zero `libclang`, and zero `alsa-sys` dependencies** on default Linux builds:

- `crates/lexigame-types` — Canonical frozen contracts (`CaptureFrame`, `OcrSnapshot`, `LookupRequest`, `LexiGameSentenceAnalysis`, `FsrsCard`, traits)
- `crates/lexigame-os` — Win32 / Wayland `sctk` / X11 overlay, capture, hotkeys, and audio sinks (`native-audio` feature for `rodio`/`cpal` WASAPI, CLI sink on Linux)
- `crates/lexigame-ocr` — Preprocessing (Sobel/dHash debounce, pixel integer vs Lanczos3 scaling), ONNX PP-OCR (`ort`), WinRT OCR fast path, reading-order & Voronoi hitbox mapping
- `crates/lexigame-nlp` — Offline `<30ms` lookup (`lexicon.db`, irregular morphology, Aho-Corasick gaming slang/MWE, POS disambiguation), Pure-Rust offline clause chunker, and strict-JSON LLM/NMT providers
- `crates/lexigame-sla` — 1PL Zipf IRT calibration, 4-stage `lore_filter`, FSRS-5 scheduler, Dual-Coding SQLite WAL store
- `crates/lexigame-ui` — 3-state floating companion dock (Expanded / Mini-HUD / Edge Pill), live clickable stream, frozen-snip canvas, 4-stage learning drawer & 90s Cloze review
- `crates/lexigame-ctl` & `crates/lexigame-app` — UNIX domain socket / IPC trigger CLI and desktop entrypoint
- `helpers/pw_screencast_bridge.py` — `/usr/bin/python3` PyGObject `Gst 1.0` `pipewiresrc` frame bridge (no `pipewire-devel` / `clang` needed)
- `scripts/build_lexicon.py` & `scripts/fetch_ocr_models.py` — Offline `lexicon.db` builder and SHA256-verified PP-OCR ONNX model downloader

---

## Quick Start / 快速开始

### 1. Build Offline Lexicon & Verify Helpers / 构建离线词库并自检

```bash
# Build offline SQLite lexicon (zero third-party Python deps)
python3 scripts/build_lexicon.py --output data/lexicon.db
python3 scripts/build_lexicon.py --self-test

# Verify Linux PipeWire GStreamer bridge (uses videotestsrc, no display required)
/usr/bin/python3 helpers/pw_screencast_bridge.py --self-test

# Optional: fetch PP-OCR ONNX detection & recognition weights
python3 scripts/fetch_ocr_models.py --dry-run
```

### 2. Build & Test Rust Workspace / 编译与测试 Rust 工作区

```bash
cargo test --workspace
cargo build --release --workspace
```

### 3. Launch on Linux / 在 Linux 启动

```bash
# Preserves native Wayland (wlr-layer-shell on KDE/wlroots); sets XDG_DATA_HOME & bridge paths
./packaging/linux/lexigame-launch.sh
```

For full platform setup instructions (Borderless Windowed, Win11 Flip Model FSO, Vanguard/EAC/BattlEye, HDR, KDE fractional scaling, GNOME 48+ vs `<48` shortcuts, Steam Deck Desktop Mode, and RetroArch shaders), read **[`docs/BUILD_AND_COMPATIBILITY.md`](docs/BUILD_AND_COMPATIBILITY.md)**.

For dataset licenses and third-party notices (separating MIT/Apache-2.0 code from CC-BY / CC-BY-SA lexicon datasets), see [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
