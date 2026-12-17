# LexiGame UX, Anti-Cheat Safety & Universal Game Compatibility Blueprint

**Owner:** `res-ux-game-compat`  
**Scope:** Anti-cheat safety & universal game compatibility ("什么游戏都可以用"), competitive landscape benchmarks, and end-to-end UX blueprint for the cross-platform (Linux + Windows) floating companion overlay.

---

## 1. Anti-Cheat Safety & Universal Game Compatibility ("什么游戏都可以用")

### 1.1 The Core Architectural Invariant: Zero-Touch OS-Mediated Pipeline

Legacy game translators (`LunaTranslator`, `Textractor`, Special K / RivaTuner-style overlays) achieve extraction or rendering by attaching to the game process—injecting DLLs, hooking `IDXGISwapChain::Present` / `vkQueuePresentKHR` / `glXSwapBuffers`, patching `LD_PRELOAD`, or reading process memory. On modern multiplayer and kernel-protected titles, **process attachment is indistinguishable from cheat tooling**.

LexiGame achieves universal compatibility by obeying a strict **Zero-Touch Invariant**:

| Prohibited Technique (Cheat Signature) | LexiGame Alternative (OS-Sanctioned External Path) | Why Anti-Cheats Permit It |
| :--- | :--- | :--- |
| **DLL / `.so` Injection** (`CreateRemoteThread`, proxy `dxgi.dll`, `LD_PRELOAD`, `LunaHost32.dll`) | **Separate Native Process** with standard OS windowing (`WS_EX_TOPMOST` / Wayland `wlr-layer-shell` / `xdg_toplevel`) | Never loads code into game address space or alters module checksums. |
| **Graphics API / Swapchain Hooking** (D3D/OpenGL/Vulkan hooks) | **Compositor-Level Screen/Window Capture** (`Windows.Graphics.Capture`, DXGI Desktop Duplication, `xdg-desktop-portal` ScreenCast + PipeWire, X11 `XShmGetImage`) | Reads composited display/window surfaces via OS APIs identical to OBS Studio, Discord, and Snipping Tool. |
| **Process Memory Reading** (`OpenProcess`, `ReadProcessMemory`, `/proc/<pid>/mem`, `ptrace`) | **Zero process handles or memory reads** (uses only public OS window-title / `WM_CLASS` / Wayland `app_id` metadata for per-game ROI profile selection) | Never opens game process handles or touches heap/stack/anti-cheat boundaries. |
| **Low-Level Input Hooks & Synthetic Input** (`SetWindowsHookEx(WH_KEYBOARD_LL / WH_MOUSE_LL)`, raw `/dev/input`, `SendInput` / `xdotool` macros) | **OS-Routed Hotkeys** (`RegisterHotKey` -> `WM_HOTKEY` on Windows; `org.freedesktop.portal.GlobalShortcuts` / DE shortcut IPC on Wayland; `XGrabKey` on X11) | OS dispatches discrete hotkey events only for registered chords without intercepting raw keyboard/mouse streams or injecting synthetic game inputs. |
| **Self-Capture Feedback / Stream Leak** | **`SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`** (Win10 2004+, build 19041+) + ROI exclusion masking on Linux/older Win10 | DWM omits LexiGame's own window from WGC/DXGI captures automatically, preventing recursive OCR loops on its own text. |

> [!IMPORTANT]
> **Hard Honesty Boundary (No "100% Bypass" Claims):** Because LexiGame refuses to inject hooks or touch kernel memory, it **cannot** render on top of legacy **Exclusive Fullscreen** swapchains that bypass the OS compositor, and it **cannot** read frames from windows protected by hardware **HDCP/DRM** or **`SetWindowDisplayAffinity`** (`WDA_MONITOR` / `WDA_EXCLUDEFROMCAPTURE`). Instead, LexiGame handles these cases gracefully via explicit detection and a 4-tier fallback UX (Section 1.4).

---

### 1.2 Anti-Cheat & Platform Compatibility Matrix

| Target Environment / Anti-Cheat | Architecture & Enforcement | Overlay & Capture Behavior | LexiGame Compatibility & Required Configuration |
| :--- | :--- | :--- | :--- |
| **Easy Anti-Cheat (EAC)** (Windows & Linux/Proton) | **Windows:** Kernel driver (`Ring 0`), blocks untrusted DLL loads, `WH_KEYBOARD_LL` macro hooks, and `PROCESS_VM_READ`.<br>**Linux/Steam Deck:** Opt-in user-space compatibility module (`Proton EasyAntiCheat Runtime`) per game developer flag. | External topmost companion window works cleanly in **Borderless Windowed**. WGC / DXGI Desktop Duplication and PipeWire ScreenCast work without triggering kicks. | **Safe & Full Support** in Borderless Windowed (or Second Monitor). Never use `WH_KEYBOARD_LL` or DLL-based borderless patchers on protected processes. |
| **BattlEye (BE)** (Windows & Linux/Proton) | **Windows:** Kernel driver (`Ring 0`), aggressively blocks unverified DLL injection, `ReadProcessMemory`, and unsigned overlays hooking D3D.<br>**Linux:** Opt-in `Proton BattlEye Runtime`. | Separate OS window over Borderless Windowed and OS screen capture (WGC/DXGI/PipeWire) are permitted. | **Safe & Full Support** in Borderless Windowed / Second Monitor. |
| **Riot Vanguard (`vgk.sys`)** (Windows only; blocks Linux/Proton) | Always-on Windows kernel driver (`Ring 0`). Aggressively blocks `BitBlt`/`GetDC` window scraping (returns black frames), blocks unauthorized `WS_EX_TOPMOST` layered overlays over protected swapchains, and rejects unwhitelisted capture certificates (e.g., OBS pre-31.1 dual-cert fixes). | **High-restriction environment:** Same-monitor floating overlays over Valorant/LoL may be hidden or suppressed by Vanguard; `BitBlt` fails with black frames; WGC window capture can fail if GPU mismatch or Exclusive Fullscreen is used. | **Safe (no ban risk from `RegisterHotKey` + separate process), Partial Same-Screen UX:** Must use **Borderless Windowed** + **Display-level WGC/DXGI** (not `BitBlt`) + matching GPU preference. Default recommendation for Vanguard titles: **Second Monitor Mode** or **Tier 4 Hotkey Capture-to-Companion**; explicitly warn user that same-monitor topmost overlays can be suppressed by Vanguard. |
| **Valve Anti-Cheat (VAC)** (Windows & Native Linux/Proton) | User-mode signature + server-side heuristic validation. Bans untrusted module injection, memory tampering, and input automation (`SendInput`). | Fully permissive of external non-injecting companion windows, OS hotkeys, and desktop/window capture. | **Safe & Full Support** across Borderless Windowed, Second Monitor, and Snip modes. |
| **Proton / Wine / Bottles / Lutris** (Linux Desktop) | Windows game executes inside Wine/Proton prefix (typically via XWayland or experimental Wine Wayland driver). | **LexiGame runs natively on the Linux host**, never inside the Wine prefix. Captures via host compositor (`ScreenCast`+PipeWire on Wayland, `XShmGetImage` on X11). | **Safe & Full Support** across all Wine/Proton versions with zero prefix tweaks or `WINEDLLOVERRIDES`. |
| **Steam Deck / SteamOS** | **Desktop Mode:** Runs KDE Plasma (`KWin` Wayland/X11).<br>**Gaming Mode:** Runs **Gamescope** micro-compositor isolating the game (`-w`/`-h`). `GAMESCOPE_EXTERNAL_OVERLAY` forces rigid fullscreen canvas stretching and breaks input routing; **Decky Loader** plugins run inside `steamwebhelper` web UI only and cannot host native arbitrary floating windows over games. | **Desktop Mode:** Full support (`wlr-layer-shell` side dock + PipeWire ScreenCast).<br>**Gaming Mode:** External floating companion windows cannot reliably dock over active gameplay inside Gamescope. | **Desktop Mode (Docked or Handheld): Full Support.**<br>**Gaming Mode Constraint:** Recommend switching to **Desktop Mode** (or running docked with an external display) for live overlay; inside Gaming Mode, Gamescope precludes arbitrary side-docking without compositor integration. |
| **RetroArch & Standalone Emulators** (Dolphin, PCSX2, RPCS3, PPSSPP, Azahar/Citra, Ryujinx, ScummVM, DOSBox) | RetroArch exposes an optional `AI Service` (`ai_service_enable`, raw framebuffer HTTP POST to ZTranslate/VGTranslate), while standalone emulators span Vulkan, OpenGL, DX11/12, and software backends with zero unified text hook. | External OS capture works identically across **every** emulator, core, and ROM without configuring core-specific plugins or framebuffer APIs. | **Safe & Universal Support.** Requires two emulator-specific UX advisories: **(1) Disable heavy CRT/scanline shaders** (scanlines slice horizontal/vertical glyph strokes, degrading OCR), and **(2) Use Windowed/Borderless with Integer Scaling** (keeps bitmap pixel fonts crisp for OCR upscaling). |
| **Native Windows & Linux Games** (DX10/11/12, Vulkan, OpenGL, SDL, Unity, Unreal, Godot, Ren'Py, RPG Maker, Web/HTML5) | Standard OS surfaces composited by DWM (Win), KWin/Mutter (Wayland), or Xorg/KWin (X11). | External capture + non-activating companion works universally regardless of engine, font rendering, or static/packed assets. | **Safe & Full Support** in Borderless Windowed or Windowed mode. |
| **DRM / HDCP / Protected Surfaces** | Video cutscenes, launchers, or apps calling `SetWindowDisplayAffinity(WDA_MONITOR / WDA_EXCLUDEFROMCAPTURE)` or HDCP hardware paths. | OS capture returns solid black or omitted frames by hardware/DWM policy. | **Honest Diagnostic UX:** If captured ROI frame exhibits near-zero luminance variance (`stddev < 1.0` across consecutive samples), pause OCR and display a concise non-blocking notice: *"Protected/DRM surface or Exclusive Fullscreen detected — switch to Borderless Windowed or use Second Monitor."* |

---

### 1.3 Display Pipeline Physics: Why Borderless Windowed Works Without Sacrificing Performance

Historically, players avoided Borderless Windowed mode because DWM forced `BitBlt` composition, adding 1–3 frames of latency. Modern desktop compositors eliminate this penalty while keeping external overlays functional:

- **Windows 10/11 (DXGI Flip Model, Independent Flip & MPO):**
  - Enabling **Windows 11 "Optimizations for windowed games"** (upgrades DX10/11 windowed games to DXGI Flip Model) combined with **Multiplane Overlay (MPO)** allows the game to occupy Hardware Plane 0 (**Independent Flip**, bare-metal scanout latency) while an external transparent/topmost companion window occupies Hardware Plane 1 blended directly by the display controller—or falls back cleanly to 1-frame DWM composition when MPO planes are exhausted or on mixed-refresh-rate setups where users disable MPO (`OverlayTestMode = 5`).
  - **Legacy Exclusive Fullscreen** takes exclusive display output ownership and bypasses DWM entirely: a non-hooking external `HWND` simply cannot appear above it.
- **Linux (KDE KWin / GNOME Mutter / X11):**
  - **Wayland Direct Scanout:** When a single surface fills the screen uninterrupted, KWin/Mutter scans out directly to DRM/KMS. When LexiGame's companion overlay surface (`wlr-layer-shell` on KWin/wlroots or always-on-top `xdg_toplevel` on Mutter) is visible, the Wayland compositor cleanly composites both surfaces without breaking game execution.
  - **X11 Unredirect Fullscreen:** Window managers like KWin historically unredirected fullscreen windows (suspending compositing), which broke external overlays or caused tearing/flicker. Keeping games in **Borderless Windowed** or disabling unredirection / compositor blocking ensures reliable layering and `XFixes` click-through.

---

### 1.4 4-Tier Fallback UX for Exclusive Fullscreen & Restricted Games

When a game defaults to Exclusive Fullscreen, runs under strict Riot Vanguard overlay suppression, or runs on a resource-constrained setup, LexiGame implements a structured fallback ladder:

1. **Tier 1 — Guided Borderless Windowed (Default Recommended Path):**
   - On first launch per game (or when black-frame / Z-order occlusion is detected), show a non-modal one-time setup card: *"Enable **Borderless Windowed** (Windowed Fullscreen) in game settings for live floating lookup. On Windows 11, keep **Optimizations for windowed games** ON for exclusive-fullscreen latency."*
   - Explicitly **avoid** force-stripping `WS_BORDER` via `SetWindowLong` on third-party game processes so anti-cheat boundary integrity stays 100% intact.
2. **Tier 2 — Second Monitor Companion Mode (Zero Occlusion, Zero MPO Risk):**
   - User plays in **Exclusive Fullscreen** (or Vanguard-protected Borderless) on **Display 1**; LexiGame docks cleanly on **Display 2**.
   - WGC / DXGI / PipeWire captures `Display 1` (or the game window), streaming live clickable subtitles, snips, clause breakdowns, and mini-review to `Display 2` with **zero latency impact, zero MPO flicker, and zero screen real-estate loss** on the game monitor.
3. **Tier 3 — Portable Mini-HUD / Edge-Peek Ticker (Single-Screen Minimal Footprint):**
   - For action games or cramped HUDs in Borderless Windowed mode, the full side dock collapses into a semi-transparent **Mini-HUD Ticker** (`~360 × 92 px`, 1–2 lines) anchored along a dead margin, expanding into the full Learning Drawer only when a word is clicked or hotkey-triggered.
4. **Tier 4 — Hotkey Capture-to-Companion ("Freeze & Inspect" for Unavoidable Exclusive Fullscreen):**
   - For legacy DX9/OpenGL titles that lack Borderless Windowed mode on a single-monitor setup:
     1. User presses Global Hotkey (`Ctrl+Shift+X` or `Ctrl+Shift+S`).
     2. LexiGame grabs the display frame via OS capture API (or queues the latest PipeWire/DXGI frame), runs OCR, and optionally raises the companion window (explicit user-initiated focus switch, safe vs background focus-steal) OR silently saves the captured frame + OCR text to the **Session Inbox**.
     3. User inspects words/syntax and hits `[★ Save to FSRS]` (or defers to post-session review), then presses `Esc` / `Alt+Tab` to return immediately to Exclusive Fullscreen.

---

### 1.5 Cross-OS Compatibility & Feature Parity Matrix

| Capability | Windows 10/11 | Linux KDE Wayland | Linux GNOME Wayland | Linux X11 | Steam Deck (Desktop / Gaming Mode) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Always-on-Top Companion** | `WS_EX_TOPMOST` + `WS_EX_TOOLWINDOW` | `zwlr_layer_shell_v1` (KWin Plasma 5.27+/6) | Standard `xdg_toplevel` + User/WM *"Always on Top"* (no `wlr-layer-shell` in Mutter) | `_NET_WM_STATE_ABOVE` + `_NET_WM_WINDOW_TYPE_UTILITY` | **Desktop:** KDE Wayland (`wlr-layer-shell`)<br>**Gaming:** Not supported over Gamescope |
| **Non-Activating Clicks** | `WS_EX_NOACTIVATE` (no `WM_KILLFOCUS` to game) | Layer-shell `keyboard_interactivity = None / OnDemand` | Standard focus rules (clicking dock focuses LexiGame; use hotkey/peek return) | `_NET_WM_STATE_SKIP_TASKBAR` + WM hints / `NoFocus` | **Desktop:** Yes via KWin<br>**Gaming:** N/A |
| **Click-Through Lock** | `WS_EX_LAYERED` + `WS_EX_TRANSPARENT` toggle | Empty `wl_region` input region on layer surface | Limited/WM-dependent; rely on Auto-Hide / Edge-Collapse | `XFixes` empty input `XserverRegion` | **Desktop:** Yes<br>**Gaming:** N/A |
| **Programmatic Window Placement** | Full `(x, y, w, h)` per monitor & DPI | Edge anchor + pixel margins via `wlr-layer-shell` | **User drags once** (Wayland forbids app global `move(x,y)`) | Full `(x, y, w, h)` via EWMH | **Desktop:** Edge anchor + margins |
| **Screen / Window Capture** | `Windows.Graphics.Capture` (WGC) / DXGI Duplication | `org.freedesktop.portal.ScreenCast` + PipeWire (`restore_token`) | `org.freedesktop.portal.ScreenCast` + PipeWire (`restore_token`) | `XShmGetImage` | **Desktop:** PipeWire ScreenCast |
| **Global Hotkeys** | `RegisterHotKey` (`WM_HOTKEY`) | `org.freedesktop.portal.GlobalShortcuts` / KGlobalAccel | `org.freedesktop.portal.GlobalShortcuts` (Mutter 45+) / DE custom shortcut IPC | `XGrabKey` (masking `Mod2`/`Lock`) | **Desktop:** Portal GlobalShortcuts / KGlobalAccel |
| **Self-Capture Exclusion** | `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` | Window-targeted PipeWire stream or ROI mask | Window-targeted PipeWire stream or ROI mask | ROI mask / window-targeted capture | Window-targeted PipeWire stream |

---

## 2. Competitive Landscape & UX Lessons

Benchmarking five existing ecosystems clarifies exactly why no current tool satisfies **cross-platform + anti-cheat-safe + English deep-comprehension & retention**:

### 2.1 Detailed Tool Analysis

1. **LunaTranslator**
   - **Mechanism:** Windows-first modular app combining `LunaHost32.dll` / `LunaSubprocess32.exe` process text-hooking with OCR fallback (`PP-OCRv5`, WindowsOCR, Tesseract), Magpie upscaler binding, built-in segmentation/dictionaries, Yomitan browser bridge, and AnkiConnect (`2055492159`).
   - **Strengths to Adopt:** Window-bound OCR region tracking (tracks game window moves/resizes), Magpie coordinate awareness, effortless 1-click Anki media export, and clean toggle between embedded mode and compact floating bar.
   - **Critical Gaps:** Relies heavily on DLL injection for its primary workflow (incompatible with EAC/BattlEye/Vanguard); Windows-only core causes native Linux/Wayland OCR and Magpie window-binding failures under Wine; overwhelming multi-tab settings maze; optimized for Japanese VNs rather than English clause structure, register, or `i+1` grading.

2. **Yomitan (formerly Yomichan)**
   - **Mechanism:** Manifest V3 browser extension offering Shift-hover scan, deinflection, local `.zip` dictionaries (including Kaikki/Wiktionary `wty` English packs), audio playback, and AnkiConnect card export.
   - **Strengths to Adopt:** Gold-standard **sub-100ms inline lookup ergonomics**—hover/click token inspection, recursive lookup inside definitions, visual flags for known/already-mined terms, and 1-click export.
   - **Critical Gaps:** Trapped inside browser DOMs (using it on 3D games requires brittle clipboard/WebSocket texthooker chains); reveals the Chinese/L1 answer immediately on hover (**anti-desirable-difficulty**, undermining active recall); zero syntactic clause breakdown; zero built-in FSRS or image-anchored mini-review.

3. **Game2Text (& Modern Electron Successor YomiNinja)**
   - **Mechanism:** *Game2Text* pairs a crop-box OCR bridge (Tesseract/cloud OCR) with Yomitan-style popups and AnkiConnect screenshot+audio card generation. *YomiNinja* modernizes this in Electron using PaddleOCR/MangaOCR, embedding Yomitan directly inside a transparent overlay (supporting X11 and experimental Wayland).
   - **Strengths to Adopt:** Per-game saved ROI profiles (eliminating repetitive region drawing), automatic game screenshot + audio attachment to mined cards, and mapping OCR bounding boxes into clickable interactive spans.
   - **Critical Gaps:**
     - *Game2Text* suffers from Tesseract misses on stylized/outlined fonts, system clipboard pollution/race conditions when auto-copying, and multi-window focus ping-pong.
     - *YomiNinja's* direct over-game transparent overlay collides with Wayland security (GNOME Mutter lacks `wlr-layer-shell` and global coordinate positioning), risks overlapping shifting 3D HUDs when text lengths expand, and carries Electron extension/IPC RAM overhead alongside heavy 3D games.
     - Neither tool offers English `句式拆解` (clause/inversion/tense analysis), game-lore filtering, or progressive hint tiers.

4. **ShareX / ScreenOCR (Manual Snip Utilities: Windows Snipping Tool, Spectacle, NormCap)**
   - **Mechanism:** Global hotkey -> freeze screen overlay -> user drags crop box -> executes `Windows.Media.Ocr` or Tesseract CLI -> outputs plain text to dialog or clipboard.
   - **Strengths to Adopt:** Surgical, instantaneous **"point-and-snip"** mental model for non-subtitle UI (item tooltips, skill trees, lore books, quest logs).
   - **Critical Gaps:** Strictly episodic & flow-breaking (dims/freezes screen synchronously, dumps raw unparsed text, then closes); zero continuous Subtitle Watch; zero word clickability, morphology, clause breakdown, TTS, or FSRS retention loop.

5. **Anki Desktop + AnkiConnect + FSRS Workflows**
   - **Mechanism:** Anki `23.10+` embeds native FSRS (Difficulty $D$, Stability $S$, Retrievability $R$; updated to FSRS-5 in `24.11+` modeling in-day reviews). Mining tools push notes via `AnkiConnect` (`localhost:8765`).
   - **Strengths to Adopt:** Mathematically superior **FSRS scheduling** (cuts redundant review load significantly vs. SM-2 while preserving retention), multimodal cards (sentence + screenshot + audio), and clean deck isolation.
   - **Critical Gaps ("The Mining & Maintenance Tax"):**
     - Requires Anki Desktop open in the background + fragile AnkiConnect add-on & brittle note-field template mapping.
     - AnkiConnect lacks clean first-class FSRS `memory_state` API control and risks triggering bulk rescheduling or sibling clustering without add-on tuning.
     - Rapidly bloats media collections with uncompressed PNGs/WAVs.
     - **Context Disconnect:** Forces users to quit gaming and open a separate desktop flashcard app rather than closing the loop with a 90-second in-companion visual mini-review.
   - **LexiGame Strategy:** Ship a **zero-dependency embedded FSRS engine (`SQLite` + `rs-fsrs`/`py-fsrs`)** out-of-the-box with automatic WebP screenshot compression and TTS audio caching, while treating **AnkiConnect / `.apkg` export** as an optional 1-click power-user sync!

### 2.2 Competitive Benchmark Matrix

| Feature / Dimension | LunaTranslator | Yomitan | Game2Text / YomiNinja | ShareX / ScreenOCR | Anki + FSRS | **LexiGame (Target)** |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Linux (KDE/GNOME Wayland + X11) + Win10/11** | Windows-first (Wine quirks) | Browser only | Game2Text: Win/Mac<br>YomiNinja: Win + X11 / exp. Wayland | ShareX: Win only | Desktop app | **Native Cross-Platform Parity** |
| **Anti-Cheat Safe (Zero Injection)** | No (DLL hook primary) | N/A (Browser) | Yes (OCR path) | Yes | N/A | **100% Zero-Touch OS Capture** |
| **Live Subtitle Watch + History Scrollback** | Yes | Clipboard/Hooker | Yes (OCR region) | No | No | **Yes (Debounced ROI + Clickable Stream)** |
| **Instant Arbitrary Screen Snip** | Yes | No | Partial (crop box) | **Yes (Best-in-class)** | No | **Yes (Frozen-Buffer Snip + Cursor Box)** |
| **Cross-Line Drag Phrase Selection** | Partial | No (single scan start) | Partial | Raw text copy | No | **Yes (Span Selection across Wraps)** |
| **English Pedagogy (Hints, `i+1`, Lore Filter, `句式拆解`)** | Weak (JP-centric) | Dictionary only | Dictionary only | None | Manual | **Core Differentiator (SLA-Grounded)** |
| **Zero-Setup Embedded FSRS + Media Cards** | No (AnkiConnect) | No (AnkiConnect) | No (AnkiConnect) | No | Yes (External App) | **Built-in SQLite FSRS + Optional Anki Sync** |

---

## 3. End-to-End UX Blueprint for the Floating Side Companion

### 3.1 Spatial Architecture & Compact Side Companion Dock

Rather than overlaying unpredictable floating boxes directly across arbitrary coordinates of a 3D viewport (which fails on GNOME Wayland, collides with moving HUDs, and breaks on resize), LexiGame uses a **single unified Floating Side Companion Window** paired with ephemeral on-demand capture overlays.

```text
+---------------------------------------------------+  <- Compact Edge Pill (Collapsed: 28x96px)
| [L]                                               |     Wakes on hover / hotkey / new subtitle
+---------------------------------------------------+

+---------------------------------------------------+  <- Side Companion Dock (Default: 400 x 540 px)
| [L] LexiGame | 🎮 Elden Ring | 🔓 | ⚙ | ✂️ | ─ | × |  <- Titlebar (Drag, Mode, Lock, Opacity, Snip, Collapse)
+---------------------------------------------------+
| [● Watch: Subtitle ROI]  [✂️ Snip]  [📚 Review(7)] |  <- Mode Switcher & Live Status
+---------------------------------------------------+
| LIVE STREAM (latest lines; scrollback preserved)  |
|  10:14  "Wait—have you seen the Tarnished?"       |  <- Every word clickable; drag across words/lines
|  10:15  "Had he not _forfeited_ his grace, the    |  <- Subtle cues: _i+1 underline_, [Lore] muted,
|          _oath_ would have _held_."  [⚡Analyze]   |     ✓ saved dot; [⚡Analyze] full-line breakdown
+---------------------------------------------------+
| LEARNING DRAWER (Progressive, Non-Modal)          |
|  forfeited -> forfeit (v. past/pp)  /ˈfɔːrfɪt/ 🔊  |  <- Stage 0: Lemma, POS, IPA, TTS, Cue (<30ms)
|  💡 Hint: gave up or lost as a penalty for error  |     (Desirable Difficulty: cue before L1!)
|  [Space: Reveal ZH]  [⚡ Clause Breakdown]  [★ Save] |
|  -----------------------------------------------  |
|  ▸ ZH: 丧失；因违约而失去   [COCA #5800 · i+1]    |  <- Stage 1: Context-matched Chinese + band
|  ▸ 句式拆解 (Conditional Inversion):               |  <- Stage 2: Clause tree + literal map + pattern
|    • [Had he not V-pp], [S would have V-pp]       |     (Virtual past counter-factual inversion)
|    • [主句] the oath would have held              |
|    • [搭配] forfeit one's grace / oath holds      |
|  [★ Save to FSRS Deck (+ Screenshot + Audio)]     |  <- Stage 3: 1-click save -> toast "Due in 1d"
+---------------------------------------------------+
```

#### Dock Ergonomics & Comfort Controls
1. **3-State Window Lifecycle:**
   - **Expanded Side Dock (`380–440 px` wide, resizable height):** Full stream + Learning Drawer.
   - **Mini-HUD Ticker (`360 × 96 px`):** Single latest utterance + inline word chips; clicking any word expands the Learning Drawer smoothly.
   - **Collapsed Edge Pill (`28 × 96 px`):** Semi-transparent tab pinned to left/right edge. Auto-collapses after configurable inactivity (`15s / 30s / Off`); auto-peeks subtly on new OCR subtitle (configurable) or wakes on cursor hover / global hotkey (`Ctrl+Shift+H`).
2. **Opacity, Scrim & Typography:**
   - **Opacity Slider (`35%–98%`):** Controls background card alpha only—**never dims foreground text alpha**, preserving crisp readability via an adaptive dark-slate translucent scrim (`rgba(15, 18, 26, alpha)`).
   - **Font Scaling (`12 px – 24 px`, `0.85x – 1.60x`):** Reflows token chips cleanly inside fixed dock width without horizontal scrollbars.
3. **Click-Through Lock Toggle (`🔓 Interactive` <-> `🔒 Click-Through`, Hotkey `Ctrl+Shift+L`):**
   - **Locked Mode (`WS_EX_TRANSPARENT` / empty `wl_region` / `XFixes` shape):** All mouse clicks and wheel events pass transparently through the dock to the game behind it—zero combat interference.
   - **Modifier Peek-Unlock:** While locked, holding a configurable modifier (e.g., `Alt` or `Ctrl+Shift`) temporarily restores hit-testing so the user can click one word and release back to full click-through without toggling state!
   - **Focus-Preserving Clicks:** On Windows (`WS_EX_NOACTIVATE`) and KDE Wayland (`wlr-layer-shell` `keyboard_interactivity = None` unless editing), clicking words, playing TTS, expanding hints, and saving cards **never steals OS focus (`WM_KILLFOCUS`)** from the game—preventing games from auto-pausing or flashing taskbars. Focus is requested (`OnDemand`) **only** when the user explicitly clicks a text input (e.g., custom note search or API key settings).

---

### 3.2 Dual Capture & Lookup Modes + Pixel-to-Token Coordinate Contract

#### Mode A: Live Subtitle Watch Stream
1. **Per-Game ROI Calibration (1-Time Setup):** User clicks `[Set Watch Zone]` -> draws a rectangle over the game's subtitle/dialogue area (supports 1–2 saved zones per game profile, keyed by window title / `app_id` / `WM_CLASS` + display aspect ratio, with manual profile selector fallback).
2. **Smart Capture & Stabilization:** Background worker samples the ROI at low cadence (`4–8 Hz` downscaled diff check -> `<1%` CPU), waits for typewriter/fade-in stabilization (from `ocr-and-selection`), runs local OCR (`<200ms`), and deduplicates repeating lines.
3. **Interactive Stream Rendering:**
   - Recognized lines append to the **Rolling Subtitle Stream** (`5–20` recent lines preserved in memory so timed dialogue that disappears in-game remains clickable in the dock!).
   - **Tokenization & SLA Visual Grammar:** Each word is rendered as an interactive span carrying `(token_text, char_start, char_end, line_id, ocr_conf)`. Non-intrusive cues:
     - Faint dotted underline: estimated `i+1` target word.
     - Connected hover pill: multi-word phrasal verb / collocation (`hold back`, `give in`).
     - Subtle green/amber dot: already in user's FSRS deck (click increments passive/active encounter).
     - Muted italic + `[Ignore Lore]` quick-tag on hover: detected proper noun / fantasy name.
   - **Dual Mouse Actions:**
     - **Click / Hover-Scan a Word:** Instantly opens Stage 0/1 lookup in Learning Drawer (passing `word + full_sentence + char_offsets + ocr_conf` to NLP disambiguation).
     - **Click-and-Drag Across Any Span (Including Multi-Line Wraps):** Standard text selection across token spans (even spanning line 1 -> line 2) surfaces a compact inline pill `[⚡ Explain Selection]` `[🔊 Read]` `[★ Save Chunk]`, sending the exact substring + surrounding sentence to the Clause Breakdown pipeline (`句式拆解`).

#### Mode B: Instant Screen Snip / Cursor-Region Lookup
Designed for non-subtitle UI: **inventory tooltips, quest logs, skill trees, crafting tables, codex lore**.
1. **Flow B1 — Drag-Region Snip (`Ctrl+Shift+S` or `[✂️ Snip]`):**
   - **Freeze-Frame First:** On trigger, LexiGame immediately grabs a fresh frame from the active capture stream (WGC / DXGI / PipeWire / `XShmGetImage`) *before* drawing any selection UI, so hover-triggered tooltips don't vanish when the cursor moves!
   - **Selection Surface:**
     - On Windows / X11 / KDE Wayland (`wlr-layer-shell` fullscreen overlay), draws a crisp translucent crosshair canvas directly over the frozen desktop buffer (never stealing game state).
     - On GNOME Wayland (where arbitrary fullscreen positioning of custom app overlays is blocked by Mutter), opens the frozen desktop frame inside a maximized LexiGame snip viewport (or invokes `org.freedesktop.portal.Screenshot` interactive mode) so the user draws the box with identical accuracy.
   - **Snip Result View:** Runs OCR immediately (`<200ms`) and loads the cropped image + overlaid clickable/drag-selectable token stream right inside the Companion Dock—allowing the user to verify stylized font OCR visually, click any word inside the tooltip, drag-select a passive skill description, or save the tooltip screenshot directly to FSRS.
2. **Flow B2 — Cursor-Region Instant Lookup ("1-Key Tooltip Snap", `Ctrl+Shift+D`):**
   - Captures a configurable bounding box (default `480 × 260 px` centered/offset near cursor) with a single keypress—zero mouse dragging! Ideal for rapid hovering over RPG item stats.
   - *Wayland Cursor Fallback:* Where Wayland security restricts querying global cursor `(x, y)` outside LexiGame's window, LexiGame reads cursor coordinates from PipeWire `SPA_META_Cursor` stream metadata when available, or seamlessly falls back to Flow B1 (Frozen Drag-Region Snip).

#### Cross-Module Pixel & Coordinate Contract (Alignment with `os-compatibility` & `ocr-and-selection`)
To avoid coordinate drift on multi-monitor and mixed-DPI setups (`100%` / `125%` / `150%` / `200%`), all modules exchange coordinates under one canonical contract:

- **Capture Buffer Space (`phys`):** Raw `BGRA8`/`RGBA8` frames live in **physical display pixels** $(W_{phys} \times H_{phys})$ relative to the captured target origin $(0, 0)$ (either monitor top-left or captured window client rect).
- **Logical Screen Space (`log`):** UI events and saved per-game ROI definitions convert using the target monitor's scale factor $s_m$ (`GetDpiForMonitor / 96.0` on Windows; `wl_output` / logical layout scale on Wayland/X11) and monitor origin $(X_m, Y_m)$:
  $$x_{phys} = \text{round}\big((x_{log} - X_m) \cdot s_m\big), \quad w_{phys} = \text{round}(w_{log} \cdot s_m)$$
- **Normalized ROI Persistence (`norm ∈ [0.0, 1.0]`):** Saved per-game ROI profiles store **normalized ratios** $(x_{phys}/W_{phys},\; y_{phys}/H_{phys},\; w_{phys}/W_{phys},\; h_{phys}/H_{phys})$ so a user switching from `1080p` desktop to `1600×900` windowed or `1440p` keeps the exact subtitle box aligned automatically.
- **OCR Box -> Companion Token Mapping:** OCR returns physical crop-relative boxes; Mode A maps them purely into logical reading-order paragraphs & clickable DOM/widget token spans (`char_start..char_end`) inside the fixed-width dock (decoupled from game screen coords), while Mode B's visual thumbnail scales the cropped image proportionally (`scale = canvas_w / crop_w_phys`) so interactive word hitboxes sit 1:1 over the captured tooltip graphic.

---

### 3.3 Seamless Learning Drawer: Comprehension -> Retention Loop

Every lookup follows a **< 3 second non-flow-breaking arc** grounded in cognitive SLA principles (avoiding both raw L1 spoiler-dumping and multi-step Anki friction):

1. **Stage 0 — Instant Retrieval Cue (`< 30 ms` offline, zero-spoiler):**
   - Clicking a word immediately displays: `surface -> lemma` (e.g. `slain -> slay`), POS tag, IPA + `[🔊]` auto/click TTS audio, register/domain badge (`literary` / `game mechanics` / `i+1`), and a **short English cue / contextual synonym** (e.g., *"to kill violently in battle (past participle)"*).
   - Encourages active mental retrieval (Bjork's *Desirable Difficulties*)—many intermediate learners recognize the word from the cue alone and return straight to the game in `<1s`!
2. **Stage 1 — Context-Matched Meaning (1 Click / `Space`):**
   - Reveals concise Chinese sense prioritized by sentence POS (e.g., `cast` as verb *"施放(法术)"* vs noun *"演员表/铸件"*), frequency band (`COCA #4200`), and expandable secondary senses.
   - Includes 1-click `[🚫 Lore / Ignore]` for invented fantasy proper nouns so future lines stay clean.
3. **Stage 2 — Syntactic & Sentence-Pattern Breakdown (`句式拆解`, on demand):**
   - Clicking `[⚡ Analyze]` on a subtitle line or a cross-line dragged span shows the offline structural gloss immediately while streaming structured JSON (`0.5–2s` local/online LLM):
     - **Natural Chinese Translation** (context-faithful).
     - **Literal Chunk Alignment** (maps English syntactic chunks directly to Chinese phrases).
     - **Clause & Pattern Tree (`句式拆解`):** Highlights main clause, subordinate clauses, tense/aspect/mood (e.g., inverted counterfactual conditional *Had he not...*), ellipsis, and extracts the reusable sentence skeleton + key collocations (clickable for saving).
4. **Stage 3 — 1-Click "Save to FSRS Deck with Screenshot + Audio" (`★ Save` or `S`):**
   - Writes atomically to LexiGame's local **SQLite + FSRS-5** store (no Anki background process required):
     - **Payload:** Target word/chunk + lemma, context-matched definition + English cue, full sentence (auto-Cloze target masked), optional `句式拆解` JSON snippet, **compressed WebP game screenshot** (ROI + context frame capped at `<= 1280×720` to avoid media bloat), cached **TTS audio clip** (word + sentence), and game metadata.
     - **Duplicate Handling:** If the term is already in the deck, button displays `[✓ In Deck (3×)]`; clicking logs an additional natural encounter and optionally attaches the new game scene screenshot without creating duplicate review cards.
   - Optional background **AnkiConnect (`localhost:8765`) / `.apkg` batch export** syncs saved cards for users maintaining external Anki collections.
5. **Stage 4 — Post-Session Mini-Review Mode (90-Second Closure Loop):**
   - Triggered voluntarily via `[📚 Review (N)]` badge in the dock, or via a gentle non-blocking prompt when the watched game window closes (*"Session complete: 9 new words from Dark Souls III — 90s visual review?"*).
   - **Multimodal Dual-Coding Card Flow:**
     1. **Visual Cloze Prompt:** Displays the **actual game screenshot** where the learner encountered the word, the sentence with target blanked (`"Had he not [ _____ ] his grace..."`), and optional `[🔊 Sentence Audio]`.
     2. **Progressive Recall:** User recalls in context -> optional `[Hint: v., past part., "give up"]` -> `[Reveal]` shows full sentence, TTS, meaning, and key clause pattern.
     3. **4-Grade FSRS Scheduling (`1: Again | 2: Hard | 3: Good | 4: Easy`):** Displays exact next-review intervals calculated by embedded FSRS (`rs-fsrs`/`py-fsrs`) and concludes with a compact session recap (words stabilized, current `i+1` vocabulary band estimate, and optional 1-click `.apkg`/Anki export).

---

## 4. Verification Summary & Cross-Module Seam Contracts

- **Anti-Cheat Guarantee (`E1`):** Zero DLL injection, zero DX/GL/Vulkan hooking, zero `ReadProcessMemory` / `/proc/<pid>/mem`, zero `WH_KEYBOARD_LL` / synthetic `SendInput`. All capture, overlay, and hotkeys route through documented OS compositor/portal APIs with honest boundaries for Exclusive Fullscreen, Riot Vanguard, Steam Deck Gaming Mode (Gamescope), and DRM/HDCP.
- **UX & Competitive Differentiation (`E2`):** Combines *LunaTranslator*'s window-bound watch + *ShareX*'s frozen-frame snip + *Yomitan*'s sub-100ms token clickability + *Game2Text*'s screenshot/audio card mining—while eliminating DLL hooks, clipboard races, browser-DOM confinement, immediate L1 spoiling, and external Anki-only review friction.
- **Downstream Interfaces:**
  - `os-compatibility`: Implements `WDA_EXCLUDEFROMCAPTURE` + `WS_EX_NOACTIVATE` + `WS_EX_TRANSPARENT` toggle (Windows), `wlr-layer-shell` anchor/input-region toggle (KDE Wayland), `XFixes` click-through (X11), `ScreenCast`+PipeWire & `GlobalShortcuts` (Wayland), and physical<->logical DPI scaling.
  - `ocr-and-selection`: Supplies debounced Mode A stream tokens (`token`, `char_start`, `char_end`, `ocr_conf`) + normalized ROI capture crops, and Mode B frozen-frame cropped interactive hitboxes.
  - `nlp-and-translation` & `learning-science`: Consumes `(clicked_token | dragged_span) + full_sentence` to drive progressive Stage 0/1 hints, Stage 2 `句式拆解` JSON, `i+1` / lore badges, and Stage 3/4 local SQLite FSRS-5 multimodal flashcards.
