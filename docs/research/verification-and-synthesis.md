# LexiGame Research Verification Audit & Architecture Decision Record (ADR)

**Auditor:** `res-verifier`  
**Rubric:** [`docs/research/eval-rubric.md`](./eval-rubric.md)  
**Verified Inputs:**
- [`docs/research/env-capabilities.md`](./env-capabilities.md) (Board `#15`)
- [`docs/research/os-compatibility.md`](./os-compatibility.md) (Board `#14`)
- [`docs/research/ocr-and-selection.md`](./ocr-and-selection.md) (Board `#10`)
- [`docs/research/nlp-and-translation.md`](./nlp-and-translation.md) (Board `#11`)
- [`docs/research/learning-science.md`](./learning-science.md) (Board `#13`)
- [`docs/research/ux-and-game-compat.md`](./ux-and-game-compat.md) (Board `#12`)

---

## 1. Executive Verification Verdict

| Deliverable | Board Seq | Rubric Verdict | P0 | P1 | P2 | Summary Assessment |
| :--- | :---: | :--- | :---: | :---: | :---: | :--- |
| **`env-capabilities.md`** | `#15` | **PASS** | 0 | 0 | 0 | Empirically verified ground truth of Fedora 45 KDE Wayland host (`kwin 6.8.4`, `1.5x` fractional scaling, missing `-devel` RPMs, Python `3.15` vs `3.12` split, zero local Windows cross-tools). |
| **`os-compatibility.md`** | `#14` | **CONDITIONAL / STACK REVISED IN ADR-001** | 1 | 2 | 1 | Deep, accurate Win32 / Wayland / X11 / portal specs, **but primary Tauri v2 + `pipewire-rs` stack fails local buildability (`P0` vs `env-capabilities.md`)** without `sudo dnf install`. Resolved by elevating `os-compatibility`'s pure-Rust Plan B (`sctk` + `egui`) in **ADR-001**. |
| **`ocr-and-selection.md`** | `#10` | **PASS (with P2 notes)** | 0 | 0 | 3 | Strong `<200 ms` ONNX PP-OCR + dual-track preprocessing + Sobel/dHash debounce + Voronoi/reading-order drag UX. Needs `char_start`/`char_end` added to `WordBox`, `SourceMode` enum alignment, and M0 crate check for `oar-ocr`/`rapidocr-core`. |
| **`nlp-and-translation.md`** | `#11` | **PASS (with P1/P2 notes)** | 0 | 1 | 3 | Solid `<30 ms` ECDICT+OEWN+Kaikki+SUBTLEX-US+`postagger.rs`/`LemmInflect` lookup, GBNF/`strict:true` JSON schema, and Kokoro/Piper licensing hygiene. Needs Linux non-ALSA audio fallback (`pw-play`/`paplay`), Pure-Rust offline clause-splitter fallback (`Mode B` without `spaCy`), LLM `char_range` post-alignment guard, and Seam 5 path alignment. |
| **`learning-science.md`** | `#13` | **PASS (with P2 notes)** | 0 | 0 | 2 | Scientifically rigorous, accurately cited SLA theories (zero pseudo-science), exact FSRS-5 19-weight DSR equations, 4-stage lore filter, 1PL Zipf IRT estimator, and clean 9-table SQLite WAL DDL. Needs `fsrs-rs` `MemoryState` step-state wrapper note and `gameplay_hint_mode` sync with UX spec. |
| **`ux-and-game-compat.md`** | `#12` | **PASS (with P2 notes)** | 0 | 0 | 3 | Rigorous Zero-Touch anti-cheat invariants, honest Riot Vanguard / Exclusive Fullscreen / Steam Deck Gamescope limits, strong competitive matrix, and cohesive 3-state dock + 4-stage Learning Drawer. Correct GNOME `GlobalShortcuts` threshold from `45+` to **`48+`** and unify `gameplay_hint_mode`. |

**Overall Suite Status:** **APPROVED FOR IMPLEMENTATION UNDER ADR-001** — subject to passing a tiny **Milestone-0 (M0) Host Compile Spike** before building full product features.

---

## 2. Detailed Rubric Audit by Domain

### 2.1 Domain A & E3: OS Overlay, Capture, Hotkeys & Local Buildability (`#14` vs `#15`)

1. **[P0 — Resolved by ADR-001] Primary Stack Local Buildability Blocker (`A7`, `E3`):**
   - `os-compatibility.md` selected **Tauri v2 (Rust + WebKit2GTK + `gtk-layer-shell` + `pipewire-rs` + `rodio`/`cpal`)** as primary, with pure-Rust `Slint` (`layer-shika`/`winit`) or `egui` as Plan B.
   - `env-capabilities.md` verified that on this Fedora 45 workstation (with **zero `sudo dnf install`** permitted):
     - **Blocked for Tauri v2:** `cargo-tauri` is absent; **all** GTK3/WebKit2GTK/AppIndicator `.pc` dev headers (`gtk+-3.0`, `webkit2gtk-4.1`, `javascriptcoregtk-4.1`, `libsoup-3.0`, `ayatana-appindicator3-0.1`, `librsvg-2.0`) are **missing**; and `libgtk-layer-shell.so.0` is **missing**.
     - **Blocked for `pipewire-rs` / `tesseract-sys` / `rodio`:** `clang` / `libclang.so` (needed by `bindgen`), `libpipewire-0.3-devel`, `libspa-0.2-devel`, `alsa-devel`, `libpulse-devel`, `dbus-1-devel`, `openssl-devel`, and `qt6-qtbase-devel` are **missing**.
     - **Ready to Compile Locally in Rust:** `rustc 1.96.0`, `gcc 16.2.1`, `cmake 4.3.0`, `wayland-devel 1.26.0`, `wayland-protocols-devel 1.50`, `libX11-devel 1.8.13`, `libxcb-devel 1.17.0` (`shm`, `xfixes`, `xinput`, `shape`, `randr`), `libxkbcommon-devel 1.13.1`, `glib2-devel`, `freetype2-devel`, `fontconfig-devel`, and cached `rusqlite 0.40.0` (`bundled` SQLite via `gcc`) + `rustls` work cleanly.
     - **Ready Immediately in Python:** System Python `3.15.2` has `PySide6 6.11.2` (plus KDE `layer-shell-qt 6.8.4` QML `org.kde.layershell`), `PyGObject 3.58.1` (verified `Gtk 3.0`, `WebKit2 4.1`, `Gst 1.0` with `pipewiresrc`), `cv2 5.1.0`, `RapidFuzz 3.14.5`, `dbus-next`, `dasbus`, `espeak-ng`, `speechd`; `uv 0.12.7` has `cpython-3.12.14` pre-installed for `onnxruntime`/`rapidocr`/`pytest`.
   - **Resolution:** Adopt Pure-Rust (`smithay-client-toolkit` + `egui`) as the runnable primary architecture (see **Section 3: ADR-001**), preserving Tauri v2 as an optional future frontend shell if GTK3/WebKit2GTK `-devel` RPMs are installed later.

2. **[P1 — Resolved] `gtk-layer-shell` Static Link vs `libloading` Contradiction (`os-compatibility.md` §2.2.C vs §5.1):**
   - `os-compatibility.md` §5.1 lists `gtk-layer-shell = "0.8.x"` in `Cargo.toml` while §2.2.C advises `libloading` dynamic loading to avoid crashing when `libgtk-layer-shell.so.0` is absent. The `gtk-layer-shell` Rust crate links `-lgtk-layer-shell-0` at build/load time unless manually `dlopen`'d.
   - Moving to `smithay-client-toolkit` (`sctk`) eliminates `libgtk-layer-shell.so.0` entirely because `sctk` speaks `zwlr_layer_shell_v1` directly over the Wayland wire protocol.

3. **[P1 — Resolved] Monitor-Level `ScreenCast` Self-Capture on Wayland (`os-compatibility.md` §3.1):**
   - `SourceType::Window` omits LexiGame's surface automatically. However, if a user grants `SourceType::Monitor` (useful when games spawn child windows or across games), PipeWire returns the whole compositor output **including LexiGame's overlay**. Synthesis mandates explicit self-rect masking (`screen_rect_px` exclusion when overlapping watched ROI, and brief hide/freeze ordering during Mode B full-monitor snip).

4. **[P2] Windows `WDA_EXCLUDEFROMCAPTURE` OS Build Guard (`A1`, `E1`):**
   - Confirmed accurate: `WDA_EXCLUDEFROMCAPTURE` (`0x11`) requires Windows 10 2004 (`Build >= 19041`). Calling `WDA_MONITOR` (`0x01`) on older Win10 renders a solid black box; LexiGame must skip `SetWindowDisplayAffinity` below build `19041` and rely on dock-rect ROI masking.

---

### 2.2 Domain B: OCR Pipeline & Selection (`#10`)

- **Engine Choice (`B1`):** Three-tier ONNX PP-OCR (`PP-OCRv5` / `en_PP-OCRv4` primary CPU `49–144 ms`, Windows `Windows.Media.Ocr` optional fast path, Tesseract 5 optional, Tier 3 VLM on-demand) is sound, offline-capable, and avoids EasyOCR's `1.5–2.5 GB` PyTorch bloat and `OneOCR` EULA violations.
- **Preprocessing & Debounce (`B2`, `B3`):** Dual-track RGB/BGR preprocessing (avoiding destructive global Otsu for PP-OCR), integer nearest-neighbor vs Lanczos3 upscaling, 20 px border padding, conditional LAB CLAHE, Sobel stroke-energy `M_t` + `dHash` change detector (`debounce_ms = 250`, `max_wait_ms = 1100` starvation guard), and post-OCR `0.92` similarity / `75%` prefix-merge deduplication directly solve moving-3D-background and typewriter-subtitle pitfalls.
- **Pixel-to-Selection (`B4`):** `return_word_box=True` + vertical Sobel whitespace projection fallback, recursive XY-cut column splitting, Voronoi padded hitboxes, and `reading_index ∈ [anchor_idx .. focus_idx]` contiguous drag (plus `Alt+Drag` rectangular column override) are well-specified.
- **[P2] Unverified Rust Crates & `PP-OCRv6` Naming (`M0 Gate`):**
  - `ocr-and-selection.md` cites `oar-ocr`, `rapidocr-core`, and `PP-OCRv6` (June 2026). None of these crates or weights exist in local `~/.cargo` or Python caches yet. M0 must verify exact crates.io versions/APIs of `ort` (`load-dynamic`), `oar-ocr` / `rapidocr-core`, and exact ONNX model filenames (`PP-OCRv5` / `en_PP-OCRv4` / `PP-OCRv6`), keeping a clean fallback to either a small ~150-line DBNet+SVTR postprocessor directly on `ort` or a warm `uv --python 3.12` `rapidocr` helper if Rust CTC word-box alignment needs validation.
- **[P2] Missing `char_start` / `char_end` in `OcrSnapshot.words[]` (`Seam 3`):**
  - Added explicitly in Section 4.3 below so `ux-and-game-compat`, `ocr-and-selection`, and `nlp-and-translation` share exact UTF-8 byte/char offsets without re-tokenizing.

---

### 2.3 Domain C: SLA Scientific Rigor & Pedagogical Design (`#13`)

- **Citation & Theory Verification (`C1`):** All 28 references checked:
  - Krashen (1982, 1983, 1985) + Swain (1985) output critique + Csikszentmihalyi (1990) Flow;
  - Nation (2006) 95%/98% lexical coverage (`6k–7k` spoken / `8k–9k` written families for 98%; 2%–4% proper-noun separation) + Nation & Beglar (2007) + van Heuven et al. (2014) Zipf scale ($\log_{10}(\text{freq per billion})$);
  - Michael Lewis (1993, 2000) Lexical Approach;
  - Perfetti (2007) Lexical Quality Hypothesis + Sweller (1988) Cognitive Load Theory;
  - Biber & Conrad (2009) Register + Grice (1975) Pragmatic Implicature;
  - Bjork (1994) Desirable Difficulties + Roediger & Karpicke (2006) Test-Enhanced Learning + Finn & Metcalfe (2010) Scaffolding Feedback + Yanagisawa et al. (2020) glossing meta-analysis ($42$ studies, $N=3,802$);
  - Paivio (1971, 1986) Dual Coding Theory;
  - Schmidt (1990) Noticing + Webb (2007) + Uchihara et al. (2019) ($r=.34$);
  - Laufer & Hulstijn (2001) Involvement Load Hypothesis;
  - Taylor (1953) Cloze + Slamecka & Graf (1978) Generation Effect;
  - Woźniak (1990) SM-2 vs Ye (`open-spaced-repetition`) FSRS-4.5/5.
  - **Zero pseudo-science found.**
- **FSRS-5 Mathematics (`C2`):** Independently verified every formula in `learning-science.md` §6.2:
  - Power-law forgetting curve $R(t,S) = (1 + \frac{19}{81}\frac{t}{S})^{-0.5}$ satisfies $R(S,S) = 0.9$; optimal interval $I = \frac{81}{19}S(r_{\text{target}}^{-2}-1)$;
  - FSRS-5 exponential initial difficulty $D_0(G) = \operatorname{clamp}(w_4 - e^{w_5(G-1)} + 1, 1, 10)$, linear damping $\frac{10-D}{9}$ + mean reversion to $D_0(4)$, recall stability $S'_r$, lapse stability $S'_f$, same-day short-term stability $S'_{\text{short}}(S,G) = S \cdot e^{w_{17}(G - 3 + w_{18})}$, and official 19-parameter default vector $w_0 \dots w_{18}$ are **100% consistent** with FSRS-5 (`open-spaced-repetition`).
  - Passive-encounter isolation rule (`fsrs_review_logs` never silently mutated from non-clicks) is critical and well enforced.
- **[P2] `fsrs-rs` (`fsrs` crate) State Wrapper Clarification:** `fsrs-rs` computes `MemoryState { stability, difficulty }` and `NextStates` intervals cleanly, while the application owns the discrete `state` (`0=New, 1=Learning, 2=Review, 3=Relearning`), `step`, `reps`, and `lapses` columns in `fsrs_cards` (matching `ts-fsrs`/`py-fsrs` lifecycle semantics).
- **[P2] `gameplay_hint_mode` Default Unification:** Reconcile `ux-and-game-compat.md` §3.3 (always Stage 0 English cue before Chinese) with `learning-science.md` §14 (profile-driven: `'flow_instant'` jumps to Tier 2 `<1s` Chinese meaning in action combat, `'scaffolded'` starts at Tier 0/1 in CRPGs/VNs, and post-session review *always* starts at Cloze + Tier 0/1 progressive hints). **Adopted:** `learning-science.md`'s mode toggle (`flow_instant` default for action/real-time games; `scaffolded` optional/prompted for turn-based/CRPG/VN).

---

### 2.4 Domain D: NLP, Translation & Dual-Coding TTS (`#11`)

- **Offline Dictionary & Morphology (`D1`):** Properly rejects lossy Snowball stemmers (`rust-stemmers`) for primary headword resolution (`slain -> slay`). Combining ECDICT (MIT) + OEWN (CC-BY 4.0) + pre-compiled Kaikki gaming/slang/phrasal subset (CC-BY-SA 3.0) + CMUdict/`ipa-dict` + SUBTLEX-US Zipf (CC-BY-SA) + `postagger.rs` + `aho-corasick` + `fst` delivers `<2 ms` offline lookups in Rust (`<10 ms` in warm Python).
  - *Licensing Compliance Note:* Because Kaikki (`CC-BY-SA 3.0`) and SUBTLEX-US (`CC-BY-SA`) are baked into `lexicon.db`, redistribute `lexicon.db` under `CC-BY-SA 4.0`/attribution compliance cleanly separated from the MIT/Apache-2.0 application binary.
- **[P1 — Resolved] Linux Non-ALSA Audio Playback Fallback (`D3`, `E3`):**
  - `nlp-and-translation.md` §4.3 specifies `rodio` + `cpal` unconditionally on Linux and Windows. On this Fedora 45 host (`env-capabilities.md` §4.3), **`alsa.pc` (`alsa-lib-devel`) and `libpulse-devel` are missing**, which causes `alsa-sys` (required by `cpal` on Linux) to fail `cargo build`!
  - **Resolution:** Gate `rodio` + `cpal` behind Cargo feature `native-audio` (enabled by default on `#[cfg(target_os = "windows")]` WASAPI Shared, and optional on Linux CI), and implement **`LinuxCliAudioSink`** (`pw-play` -> `paplay` -> `aplay` -> `gst-launch-1.0`, all verified installed on host) + `espeak-ng` / `spd-say` CLI fallback when `native-audio` is disabled on Linux.
- **[P2] Pure-Rust Offline Clause-Splitter Fallback (`Mode B` without `spaCy`):**
  - `nlp-and-translation.md` §3.2 pairs `CTranslate2` (`opus-mt-en-zh`) / DeepL with `spaCy en_core_web_sm` for offline deterministic clause extraction (`Mode B`). Under our Pure-Rust primary stack (ADR-001, no Python `spaCy` runtime required), **Mode B** must include a deterministic **Pure-Rust Rule-Based Clause Chunker** operating over `postagger.rs` Penn Treebank tags + punctuation + subordinator/complementizer/inversion tables (`if/should/were/had/although/because/that/which/who/while/until` + participial `VBG`/`VBN` boundaries), yielding a valid `LexiGameSentenceAnalysis` JSON (`syntactic_breakdown`) with zero Python dependency!
- **[P2] Untrusted LLM `char_range` Offsets (`D2`):**
  - LLMs frequently miscount integer character indices in `literal_mapping[].char_range`. Client post-processing must recompute `[start, end]` monotonically by matching `en_span` against `source_text` (exact scan + RapidFuzz/Levenshtein fallback) instead of trusting LLM integers blindly.
- **[P2] Media Storage Path Drift (`Seam 5`):** Unified in Section 4.5 below.

---

### 2.5 Domain E1–E2: Anti-Cheat Safety & Competitive UX (`#12`)

- **Zero-Touch Anti-Cheat Compliance (`E1`):** Rigorous adherence to zero DLL/`LD_PRELOAD` injection, zero D3D/GL/Vulkan swapchain hooks, zero `OpenProcess`/`ReadProcessMemory`, zero `WH_KEYBOARD_LL`/`SendInput`, plus `WDA_EXCLUDEFROMCAPTURE`. Honest treatment of Riot Vanguard (Second Monitor / Tier 4 default), Exclusive Fullscreen (4-tier fallback ladder), Steam Deck Gaming Mode (Gamescope limit), RetroArch CRT shaders, and DRM/HDCP black-frame detection (`stddev < 1.0`).
- **[P2] GNOME `GlobalShortcuts` Portal Version Correction:**
  - `ux-and-game-compat.md` §1.5 table line 87 lists GNOME `GlobalShortcuts` as `"Mutter 45+"`; `os-compatibility.md` §3.2 line 140 correctly states **`GNOME 48+`**. Standardized to **GNOME 48+** (with `lexigame-ctl` UNIX socket DE custom-shortcut fallback on GNOME `< 48`).

---

## 3. Architecture Decision Record: ADR-001 (Runnable Cross-Platform Stack)

### Context & Conflict (`#14` vs `#15`)
- `os-compatibility.md` (`#14`) recommended **Tauri v2 (Rust + WebKit2GTK + `gtk-layer-shell` + `pipewire-rs`)** with **Pure-Rust `egui` / `Slint` (`sctk`)** as Plan B.
- `env-capabilities.md` (`#15`) established that **without `sudo dnf install`**, Tauri v2, `pipewire-rs`, and `rodio`/`cpal` (`alsa-sys`) **cannot compile on this Fedora 45 KDE Wayland workstation**, whereas:
  1. Rust `1.96.0` + `gcc 16.2.1` + `wayland-devel` + `wayland-protocols-devel` + `libX11-devel` + `libxcb-devel` + `libxkbcommon-devel` + `freetype2-devel` + `fontconfig-devel` + `glib2-devel` **are installed and ready**.
  2. Python `3.15.2` (`PySide6 6.11.2`, `PyGObject 3.58.1` + `Gst 1.0` `pipewiresrc`, `cv2 5.1.0`, `dbus-next`) + `uv 0.12.7` (`cpython-3.12.14`) + `pw-play`/`paplay`/`espeak-ng`/`spd-say`/`spectacle`/`wl-copy` **are installed and ready**.
  3. Zero Windows cross-compilation tools exist locally; Windows binaries/installers must be built on **GitHub Actions `windows-latest`**.

### Considered Options
| Option | Local Buildability (No `sudo dnf`) | KDE Wayland `wlr-layer-shell` Portability | Windows 10/11 Overlay & Capture | Runtime Footprint | Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **1. Tauri v2 (`#14` Primary)** | **BLOCKED** (missing `webkit2gtk-4.1`, `gtk+-3.0`, `libgtk-layer-shell.so.0`, `pipewire-devel`, `clang`, `cargo-tauri`) | Needs bundled `libgtk-layer-shell.so.0` + NVIDIA DMABUF guard | Good (needs WebView2 `Chrome_WidgetWin_*` subclassing) | ~45–90 MB RAM | **Deferred** (incompatible with host constraint) |
| **2. Python `PySide6` (`uv 3.12` / `3.15` Split)** | Ready locally, **but splits** system Python `3.15` (`PySide6`/`layer-shell-qt`/`gi`) from `uv 3.12` (`onnxruntime`/`rapidocr`/`spacy`) | **Fragile:** PyPI `PySide6` wheels lack `layer-shell-qt` outside Fedora's matched system Qt6; falls back to `xdg_toplevel` on Ubuntu/Arch/venvs | Complex `ctypes`/COM wrappers for DXGI DDA + Optimus + HDR FP16; ~250–450 MB PyInstaller bundle | ~180–350 MB RAM | **Rejected as Primary** (keep `uv 3.12` only as optional OCR dev bench) |
| **3. Pure-Rust Core + `egui` Native Overlay (`sctk` + `x11rb` + `windows`)** | **READY NOW** (`rustc 1.96`, `gcc 16.2`, `wayland-devel`, `xcb-devel`, `fontconfig-devel` present; avoids `libclang`, `alsa-devel`, `gtk3-devel`) | **NATIVE & PORTABLE:** `smithay-client-toolkit` speaks `zwlr_layer_shell_v1` + `wp_fractional_scale_manager_v1` directly over Wayland socket | **BEST-IN-CLASS:** Native `windows` crate (`WS_EX_NOACTIVATE`, `WDA_EXCLUDEFROMCAPTURE`, DXGI DDA Optimus/HDR, WGC, `RegisterHotKey`, WinRT OCR, WASAPI) | **~35–75 MB RAM**, `<15–45 MB` binary (+ models) | **SELECTED (ADR-001)** |

### Decision (ADR-001)
Adopt **Pure-Rust Core + Native `egui` Overlay (`smithay-client-toolkit` on Wayland, `x11rb` on X11, `windows` crate on Windows 10/11)** as LexiGame's unified cross-platform stack, with clean feature-gated Linux host adapters for systems lacking `-devel` C headers:

1. **Linux Windowing & Rendering (Zero `gtk3`/`webkit2gtk`/`libgtk-layer-shell` deps):**
   - **Wayland (`KDE KWin` & `wlroots`):** `smithay-client-toolkit` (`sctk`) binding `zwlr_layer_shell_v1` (`Layer::Overlay`, `exclusive_zone(-1)`, `KeyboardMode::None` <-> `OnDemand` only when editing inputs), `wp_fractional_scale_manager_v1` (`1.5x` native scaling on host), `wp_viewporter`, and `wl_surface.set_input_region` (empty `wl_region` click-through toggle + `Alt` Modifier Peek).
   - **Wayland (`GNOME Mutter` fallback):** When `zwlr_layer_shell_v1` is absent in Wayland registry globals, create `xdg_toplevel` via `sctk` with honest 1-time *"Pin Always on Top / Second Monitor"* guidance and maximized frozen-buffer snip canvas (plus optional `--xwayland` flag).
   - **X11:** `x11rb` (`_NET_WM_STATE_ABOVE`, `XFixesSetWindowShapeRegion` click-through, `XShmGetImage`, `XI_RawKeyPress` / `XGrabKey`).
   - **Renderer:** `egui` rendered via `tiny-skia` / `softbuffer` (or `glow` via `libwayland-egl` + `EGL_ALPHA_SIZE = 8`). *Note:* Software rasterization (`softbuffer`/`tiny-skia`) on a `400×540` companion dock redrawing **only on text/pointer change** consumes `<1%` CPU and **zero GPU VRAM/render-queue contention** with 3D games! Bundle/load a CJK + Latin + IPA Unicode font (e.g., Noto Sans CJK / system `fontconfig` lookup via `fontconfig-devel` already present on host).
   - **UI Token Selection:** Render Mode A stream tokens and Mode B frozen-snip hitboxes using one unified `TokenFlow` component tracking `reading_index ∈ [anchor_idx .. focus_idx]` (plus `Alt+Drag` rect filter) — matching `ocr-and-selection.md` §5.3 without needing WebKit/Chromium DOM!

2. **Linux ScreenCast & Audio Without `clang` / `pipewire-devel` / `alsa-devel`:**
   - **Portals & DBus:** Pure-Rust `zbus` + `ashpd` (`ScreenCast` v6 with `PersistMode::ExplicitlyRevoked` + `restore_token`, `GlobalShortcuts` v2 with `io.lexigame.LexiGame.desktop`, plus `lexigame-ctl` UNIX domain socket CLI fallback). Zero `dbus-1-devel` needed!
   - **PipeWire Frame Stream:** Default Linux build calls `ashpd::desktop::screencast` to obtain the PipeWire `OwnedFd` + `node_id`, clears `FD_CLOEXEC`, and spawns a minimal `~60`-line helper script running on `/usr/bin/python3` (`PyGObject` `Gst 1.0` `pipewiresrc fd=... path=... ! videoconvert ! video/x-raw,format=BGRA ! appsink` -> latest-frame shared-memory/pipe pull, already verified `GI OK, pipewiresrc: True` on Fedora 45!). Optional Cargo feature `native-pipewire` enables `pipewire-rs` directly in builds where `libclang` + `pipewire-devel` exist. One-shot snip fallback also supports `spectacle -b -n -o` (KDE) and `org.freedesktop.portal.Screenshot`.
   - **Audio Output:** Cargo feature `native-audio` (`rodio` + `cpal` WASAPI Shared) enabled on Windows and full Linux CI; when building on header-lean Linux hosts without `alsa-devel`, `LinuxCliAudioSink` plays cached `.opus`/`.wav` clips via `pw-play` -> `paplay` -> `aplay` -> `gst-launch-1.0` (`espeak-ng`/`spd-say` CLI emergency fallback).

3. **Windows 10/11 Native Backend (`#[cfg(target_os = "windows")]`):**
   - `windows` crate for `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, `WS_EX_LAYERED | WS_EX_TRANSPARENT` click-through toggle, `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (`Build >= 19041`), `PerMonitorV2` DPI, `IDXGIOutputDuplication` (matching owning `IDXGIAdapter1` for Optimus + HDR FP16/10-bit tone-mapping) + `Windows.Graphics.Capture` (`windows-capture`), `RegisterHotKey` (`WM_HOTKEY` + UIPI elevation indicator), `Windows.Media.Ocr` optional fast path, and `WinRT SpeechSynthesizer` + `rodio`/`cpal` WASAPI Shared audio.
   - Built & packaged cleanly via **GitHub Actions `windows-latest`** (`x86_64-pc-windows-msvc` -> portable `.zip` + NSIS `.exe` / optional MSIX).

4. **OCR, NLP & FSRS Core (100% Unified Rust Workspace):**
   - **Workspace Crates:** `lexigame-types`, `lexigame-os`, `lexigame-ocr`, `lexigame-nlp`, `lexigame-sla`, `lexigame-ui`, `lexigame-ctl`.
   - **OCR:** `ort` (`default-features = false, features = ["load-dynamic"]` — avoids `libclang` and build-time TLS/downloads; loads `libonnxruntime.so` / `onnxruntime.dll` at runtime) + `fast_image_resize` + `imageproc` + `PP-OCRv5` / `en_PP-OCRv4` ONNX models (`~10–20 MB`).
   - **NLP & FSRS:** `rusqlite` (`features = ["bundled"]`, uses `gcc 16.2.1`, cached in `~/.cargo`!) + `fsrs` (`fsrs-rs`) + `aho-corasick` + `fst` + `postagger.rs` + rule-based Rust clause chunker (`Mode B` offline) + `reqwest` (`rustls-tls`, zero `openssl-devel`!) for OpenAI/Gemini/Ollama/llama.cpp HTTP APIs.

5. **Mandatory Milestone-0 (M0) Compile & Integration Gate (First Implementation Step):**
   - Before writing feature modules, create the Cargo workspace skeleton and verify on host (`BypassSandbox: true` once to populate Cargo cache, then `cargo test --offline` inside sandbox):
     1. Confirm `sctk` + `egui` (`softbuffer`/`glow`) + `ashpd` + `zbus` + `x11rb` + `rusqlite(bundled)` + `fsrs` + `ort(load-dynamic)` compile cleanly on this Fedora 45 host with **zero `openssl-sys`, `alsa-sys`, or `bindgen` build failures**.
     2. Confirm `oar-ocr` / `rapidocr-core` API maturity on crates.io (falling back to a clean ~150-line Rust DBNet+SVTR CTC word-box decoder over `ort`, or `uv --python 3.12` `rapidocr` helper if needed) and `postagger.rs` availability (falling back to bundled JSON averaged-perceptron weights if unmaintained).
     3. Verify `egui` renders CJK + IPA + `1.5x` fractional scaling (`wp_fractional_scale_manager_v1`) and `zwlr_layer_shell_v1` floats non-activating over a live KDE Wayland window.

---

## 4. Frozen Cross-Module Interface Contracts (All 6 Seams)

### 4.1 Seam 1 — Workspace Crate Topology & Decoupled Traits
- `lexigame-os` exposes `PlatformOverlay`, `CaptureBackend`, `HotkeyRouter`, and `AudioSink` traits.
- `lexigame-ui` never imports Win32/Wayland/X11 APIs directly; it calls `PlatformCapabilities` (`session_type`, `supports_noactivate`, `supports_click_through`, `supports_self_exclusion`, `capture_backend`, `hotkey_backend`).

### 4.2 Seam 2 — Canonical Pixel, DPI & `CaptureFrame` Contract
Unifies `SourceMode` (`"subtitle_watch" | "screen_snip" | "cursor_snip"`) across Rust, UI, and SQLite:
```rust
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum SourceMode { SubtitleWatch, ScreenSnip, CursorSnip }

pub struct ScreenRectPx { pub x: i32, pub y: i32, pub w: u32, pub h: u32 }

pub struct CaptureFrame {
    pub frame_id: u64,
    pub timestamp_ms: u64,
    pub source_mode: SourceMode,
    pub monitor_id: String,
    pub dpi_scale: f64,               // physical_px / logical_px (e.g. 1.5 on host eDP-1)
    pub screen_rect_px: ScreenRectPx, // ROI origin & extent in physical pixels
    pub width: u32,
    pub height: u32,
    pub bgra_bytes: Vec<u8>,          // Always normalized to BGRA8 SDR, stride = width * 4
}
```
- **Coordinate Conversion:** $x_{\text{phys}} = \operatorname{round}((x_{\text{log}} - X_m)\cdot s_m)$, $w_{\text{phys}} = \operatorname{round}(w_{\text{log}}\cdot s_m)$.
- **Normalized ROI Persistence:** Per-game profiles persist `[x_norm, y_norm, w_norm, h_norm] ∈ [0.0, 1.0]` relative to captured monitor/window dimensions $(W_{\text{phys}}, H_{\text{phys}})$.

### 4.3 Seam 3 — `OcrSnapshot` <-> `TokenSelection` <-> `LookupRequest` Contract
Resolves the missing offset alignment between `ocr-and-selection.md` and `nlp-and-translation.md`:
- Every `OcrWord` inside `OcrSnapshot` MUST include **UTF-8 character offsets** `(char_start, char_end)` relative to its enclosing `OcrSentence.text`:
```json
{
  "reading_index": 3,
  "line_index": 0,
  "sentence_id": 0,
  "raw_text": "slain,",
  "clean_text": "slain",
  "char_start": 27,
  "char_end": 32,
  "confidence": 0.96,
  "bbox_norm": { "x": 0.21, "y": 0.18, "w": 0.05, "h": 0.24 },
  "joined_from_hyphen": false
}
```
- Clicking a single token or dragging `reading_index ∈ [anchor .. focus]` emits `LookupRequest`:
```json
{
  "snapshot_id": "uuid",
  "selection_mode": "word | phrase | sentence",
  "enclosing_sentence": "The tarnished knight had slain the beast.",
  "selected_text": "slain",
  "clicked_char_span": [25, 30],
  "mean_ocr_confidence": 0.96,
  "crop_artifact_id": "media/screenshots/ab/ab12...webp",
  "line_bbox_norm": { "x": 0.03, "y": 0.15, "w": 0.92, "h": 0.65 },
  "game_profile_id": "elden-ring",
  "trigger_vlm_refine": false
}
```

### 4.4 Seam 4 — NLP (`LexiGameSentenceAnalysis` + Offline Lookup) <-> SLA / FSRS-5
- **Offline Lookup (`< 30 ms`):** `lexigame-nlp` resolves `lemma`, `contextual_pos`, `morph_tag`, `ipa_us/uk`, `definitions[]` (both `en` short cue for Tier 1 Desirable Difficulty and `zh` for Tier 2), `subtlex_zipf`, `bnc_rank`, `frq_rank`, `overlapping_mwes`, and `is_proper_noun_candidate`. `lexigame-sla` combines those signals with `game_lore_lexicon`, `fsrs_cards`, and `user_profile (theta_zipf, theta_sigma)` to compute `lore_score`, `i_plus_1_status`, and IRT updates.
- **Sentence Breakdown (`LexiGameSentenceAnalysis`):** Canonical OpenAI `strict: true` / `llama.cpp` GBNF / Gemini-normalized JSON schema preserved verbatim from `nlp-and-translation.md` §3.3 & `learning-science.md` §13.2, adding:
  1. **Mandatory Code Re-Alignment:** Client ignores raw LLM `literal_mapping[].char_range` indices if inconsistent with `source_text`, recalculating offsets via deterministic substring/fuzzy matching.
  2. **Pure-Rust Offline Fallback (`Mode B`):** Uses `postagger.rs` + subordinator/inversion rules to populate `syntactic_breakdown` deterministically when no LLM/Python is configured.
- **UX Default Synchronization:** `user_profile.gameplay_hint_mode` (`'flow_instant'` for fast action/combat; `'scaffolded'` for turn-based/CRPG/VN) controls Tier 2 vs Tier 0/1 initial disclosure in-game, while post-session Cloze review always uses progressive Tier 0 -> Tier 1 -> Tier 2 disclosure with Hint-Capped FSRS grading.
- **FSRS-5 State Mapping:** `fsrs` (`fsrs-rs`) computes `MemoryState { stability, difficulty }` and `NextStates`, while `lexigame-sla` persists discrete `state` (`0..3`), `step`, `reps`, `lapses`, `due_at`, and immutable `fsrs_review_logs` (isolated from `encounter_events`).

### 4.5 Seam 5 — Unified Local Data & Media Storage Layout
Resolves `%LOCALAPPDATA%` vs `%APPDATA%` and `audio_cache/` vs `media/audio/` drift across `nlp-and-translation.md` and `learning-science.md`:
- **Root Directory:**
  - **Linux:** `$XDG_DATA_HOME/lexigame/` (default `~/.local/share/lexigame/`)
  - **Windows:** `%LOCALAPPDATA%\LexiGame\` *(keeps large SQLite WAL & media caches out of Windows roaming AppData)*
- **Unified Subtree:**
  - `lexigame.db` — User state, IRT `user_profile`, `game_lore_lexicon`, `encounter_events`, `fsrs_cards`, `fsrs_review_logs`, `translation_cache` (SQLite 3 WAL, `PRAGMA foreign_keys = ON`).
  - `lexicon.db` — Read-only mmap dictionary/inflection/MWE/Zipf database (with CC-BY-SA / MIT / CC-BY attribution file).
  - `media/screenshots/<sha256_prefix_2>/<sha256>.webp` — Game ROI crops (WebP quality `82`, max `1280×720`, paired with normalized `target_bbox_rel_json` for Cloze review masking).
  - `media/audio/<tts_voice_key>/<sha256(norm_text|speech_rate)>.opus` (or `.wav`) — Content-addressed TTS audio shared by live lookup and FSRS review.

### 4.6 Seam 6 — Performance Budget & Corrected OS Parity Matrix

| Target Metric | Frozen Engineering Budget |
| :--- | :--- |
| **Offline Word / MWE / Morph Lookup** | **`< 30 ms`** (target `1–3 ms` in Rust `rusqlite` mmap + `fst` + `aho-corasick`) |
| **Subtitle-Watch Idle Poll (`5–10 Hz`)** | **`< 3 ms / tick`**, **`< 1%` CPU** (Sobel `M_t` + 64-bit `dHash` on `<=320 px` crop; skip OCR when static/empty) |
| **Local Cropped-ROI OCR End-to-End** | **`< 200 ms`** (`~49–144 ms` CPU warm via `ort` `PP-OCRv5`/`en_PP-OCRv4`, 2–4 threads pinned off game GPU) |
| **Companion Memory Footprint** | **`~35–85 MB` idle RAM** (excluding optional on-demand local LLM/VLM) |

| Capability | Windows 10 (19041+) / 11 | Linux KDE Wayland (`kwin 6.8.4`) | Linux GNOME Wayland (Mutter) | Linux X11 |
| :--- | :--- | :--- | :--- | :--- |
| **Always-on-Top Non-Activating Dock** | `WS_EX_TOPMOST \| WS_EX_NOACTIVATE \| WS_EX_TOOLWINDOW` | `zwlr_layer_shell_v1` (`Layer::Overlay`, `KeyboardMode::None/OnDemand` via `sctk`) | **`xdg_toplevel` fallback** (no `wlr-layer-shell`; user pins *"Always on Top"* or Second Monitor) | `_NET_WM_STATE_ABOVE` + `WM_HINTS` `InputHint=False` |
| **Click-Through Lock** | `WS_EX_LAYERED \| WS_EX_TRANSPARENT` toggle | Empty `wl_region` via `wl_surface.set_input_region` | Limited/WM-dependent; Auto-Hide / Edge-Collapse | `XFixesSetWindowShapeRegion` (`x11rb`) |
| **Screen / Window Capture** | `IDXGIOutputDuplication` (iGPU-matched + HDR tone-map) / WGC fallback | `ashpd` `ScreenCast` (`restore_token`) + PipeWire (`gi` `Gst` bridge / `pipewire-rs` feat) | `ashpd` `ScreenCast` (`restore_token`) + PipeWire | `XShmGetImage` (`x11rb`) |
| **Global Hotkeys** | `RegisterHotKey` (`WM_HOTKEY` + UIPI status) | `ashpd` `GlobalShortcuts` + `lexigame-ctl` UDS | `GlobalShortcuts` (**GNOME 48+**) / `lexigame-ctl` (`GNOME < 48`) | `XI_RawKeyPress` / `XGrabKey` (`Mod2`/`Lock` masked) |
| **Self-Capture Exclusion** | `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` | `SourceType::Window` or monitor ROI rect mask | `SourceType::Window` or monitor ROI rect mask | Window capture or ROI rect mask |
| **Exclusive Fullscreen / Anti-Cheat** | 4-tier fallback (Borderless + Win11 FSO, Second Monitor, Mini-HUD, Hotkey Freeze-Snip); Zero-Touch safe (Vanguard same-screen limits documented) | Direct scanout yields cleanly in KWin; Proton/Wine supported natively on host; Steam Deck Desktop Mode full, Gaming Mode Gamescope precluded | Same (use Second Monitor / maximized snip canvas) | Disable WM unredirection or use Borderless Windowed |
