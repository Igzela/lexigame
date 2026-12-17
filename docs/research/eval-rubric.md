# LexiGame Research Verification Rubric

**Owner:** `res-verifier`  
**Scope:** Verification gate for all Phase 1 research deliverables (`env-capabilities.md`, `os-compatibility.md`, `ocr-and-selection.md`, `learning-science.md`, `nlp-and-translation.md`, `ux-and-gamecompat.md`) prior to Phase 2 synthesis (`verification-and-synthesis.md`).

---

## 1. Verification Governance & Scoring Protocol

### 1.1 Evidence Standard
Every technical, scientific, or environmental claim in a research deliverable is audited against four rules:
1. **API & Package Reality:** Named Win32 APIs, Wayland protocols, D-Bus interfaces, Rust crates, Python/npm packages, and datasets must actually exist with the claimed capabilities and OS support.
2. **Ground-Truth Consistency:** Build/runtime assumptions must match actual probed capabilities in `docs/research/env-capabilities.md` (tool versions, system headers, network/registry reachability).
3. **Zero Hand-Waving on Hard Platform Constraints:** Known blockers (GNOME Mutter lacking `wlr-layer-shell`, exclusive fullscreen bypassing DWM, Wayland lacking global window positioning, NMT models unable to emit structured grammar trees) must be explicitly confronted with realistic mitigations or documented trade-offs.
4. **Scientific & Quantitative Honesty:** Peer-reviewed SLA theories, mathematical models (e.g., FSRS), and latency/RAM budgets must be accurate, cited truthfully, and realistic when running concurrently with a heavy 3D game.

### 1.2 Finding Severity Levels
| Severity | Definition | Gate Effect |
| :--- | :--- | :--- |
| **P0 — Blocker** | Technically infeasible on KDE Wayland or Windows 10/11; violates anti-cheat safety; relies on hallucinated APIs/packages/theories; or cannot build/run on the probed environment. | **REJECT** (must revise before synthesis) |
| **P1 — Major Gap** | Missing required fallback (e.g., GNOME Wayland, exclusive fullscreen); cross-module stack or schema incompatibility; missing latency/resource realism; wrong/incomplete algorithm spec (e.g., stemmer used as lemmatizer, wrong FSRS equations). | **CONDITIONAL / REWORK** (must resolve explicitly) |
| **P2 — Minor** | Edge-case UX ambiguity, naming mismatch across docs, or missing non-critical optimization. | **PASS WITH NOTES** (resolved in synthesis) |

### 1.3 Deliverable Verdict States
- **PASS:** 0 P0s, 0 P1s (P2 notes resolved during synthesis).
- **CONDITIONAL PASS:** 0 P0s, minor P1 alignment issues solvable cleanly in synthesis without re-researching fundamentals.
- **REJECT / REWORK REQUIRED:** Any P0, or multiple P1s that invalidate the proposed architecture or cross-module integration.

---

## 2. Domain Rubrics

### Domain A: Cross-Platform OS Overlay, Capture & Hotkeys (`os-compatibility.md` + `env-capabilities.md`)

| Check ID | Criterion | Pass Requirements | Automatic Fail / Flag Conditions |
| :--- | :--- | :--- | :--- |
| **A1** | **Windows 10/11 Floating Companion Mechanics** | Specifies exact Win32 extended styles (`WS_EX_TOPMOST`, `WS_EX_NOACTIVATE`, `WS_EX_TOOLWINDOW`, `WS_EX_TRANSPARENT` + `WS_EX_LAYERED` toggle for click-through vs interactive selection). Explains focus-stealing behavior during clicks/drags and **Per-Monitor V2 DPI** (`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`) scaling between physical capture pixels and logical DIPs. | Claiming a generic transparent window works without addressing `WS_EX_NOACTIVATE` interaction traps or DPI coordinate mismatch. |
| **A2** | **Fullscreen vs Borderless Reality** | Explicitly distinguishes **Borderless Windowed / Flip-model Fullscreen** (overlay renders above game) from **Legacy Exclusive Fullscreen** (compositor bypass; external HWND cannot appear on top without forbidden DX hooking). Defines concrete fallbacks (borderless guide, second monitor, global capture-to-companion/audio). | Claiming external overlays render over *all* exclusive fullscreen games without hooking. (**P0**) |
| **A3** | **Windows Capture & Hotkeys** | Evaluates `Windows.Graphics.Capture` (WGC) vs DXGI Desktop Duplication (`IDXGIOutputDuplication`), addressing cursor hiding, SDR/HDR or BGRA format, Win11 capture border control, and `RegisterHotKey` vs `WH_KEYBOARD_LL` (anti-cheat sensitivity). | Recommending `WH_KEYBOARD_LL` or `SetWindowsHookEx` DLL mode indiscriminately without anti-cheat risk analysis. (**P1/P0**) |
| **A4** | **Linux Wayland Windowing Matrix** | Correctly separates **wlroots** (`zwlr_layer_shell_v1`), **KDE KWin** (Plasma 5.27+/6 `wlr-layer-shell` support, keyboard interactivity modes, KWin window rules/XWayland behavior), and **GNOME Mutter** (**does NOT implement `wlr-layer-shell`**). Addresses lack of global `(x, y)` positioning for standard `xdg_toplevel` windows on Wayland. | Claiming `wlr-layer-shell` works on GNOME Mutter, or assuming X11 `move(x, y)` / global cursor coordinates work universally on Wayland. (**P0**) |
| **A5** | **Linux Capture & Global Hotkeys** | Evaluates `org.freedesktop.portal.ScreenCast` + **PipeWire** (including session `restore_token` persistence so users aren't prompted every capture) vs KDE `ScreenShot2` D-Bus restrictions vs `grim` (wlroots-only) vs X11 `XShmGetImage`. Evaluates `org.freedesktop.portal.GlobalShortcuts` + DE custom shortcut IPC fallback vs X11 `XGrabKey` (and XWayland limitations). | Proposing `grim` or `XGetImage`/`XGrabKey` as the solution for KDE Wayland or GNOME Wayland. (**P0**) |
| **A6** | **Linux X11 Fallback** | Covers `_NET_WM_STATE_ABOVE`, `_NET_WM_WINDOW_TYPE_UTILITY`/`DOCK`, `override_redirect` caveats, `XFixes` shape/input passthrough, `XShmGetImage`, and `XGrabKey` NumLock/CapsLock mask handling. | Omitting X11 fallback or ignoring XFixes input pass-through. (**P1**) |
| **A7** | **Single Recommended App/GUI Stack** | Compares Tauri v2, Electron, PySide6/Qt6, and Rust (`egui`/`slint`) on concrete criteria (Wayland layer-shell/transparency/click-through reality, Windows `WS_EX_NOACTIVATE`, WebKitGTK transparency/Wayland bugs, binary size, IPC overhead) and selects **one unambiguous winner** verified against `env-capabilities.md`. | Fence-sitting ("use Tauri or PySide6") or recommending a stack whose Wayland/Windows window flags or local build dependencies fail in practice. (**P0/P1**) |

---

### Domain B: OCR Pipeline, Preprocessing & Selection UX (`ocr-and-selection.md`)

| Check ID | Criterion | Pass Requirements | Automatic Fail / Flag Conditions |
| :--- | :--- | :--- | :--- |
| **B1** | **OCR Engine Trade-off & Cross-Platform Parity** | Compares WinRT OCR (`Windows.Media.Ocr`), ONNX `PP-OCRv4`/`PP-OCRv5` (via `rapidocr` or Rust `ort`), Tesseract 5, EasyOCR, and VLM fallback across latency (`<200ms` local target), accuracy on stylized/outlined game fonts, offline capability, bundle size, and **Linux + Windows parity**. | Relying on WinRT OCR without an equal-class Linux engine, or claiming a heavy VLM/EasyOCR CPU path meets `<200ms` real-time subtitle watch. (**P0/P1**) |
| **B2** | **Game-UI Image Preprocessing** | Addresses real game rendering pitfalls: white outlined/drop-shadow text over bright backgrounds, semi-transparent HUD boxes, low-res pixel fonts (integer/bicubic upscaling), luminance/contrast normalization, and color/stroke isolation (not breaking hollow/outlined glyphs). | Recommending naive global binary thresholding (e.g., raw Otsu) as sufficient for game HUDs. (**P1**) |
| **B3** | **Subtitle-Watch Debounce & Idle Cost** | Specifies ROI-scoped frame sampling, change detection (downscaled pixel diff / perceptual hash / SSIM), and **typewriter/fade-in stabilization debounce** (waiting until text frames stabilize before running OCR), with low idle CPU/GPU overhead alongside a game. | Running full-screen OCR on every frame unconditionally or ignoring typewriter/fade animation duplicates. (**P1**) |
| **B4** | **Interactive Word & Sentence Selection from Pixels** | Clearly explains how OCR word/line bounding boxes map into interactive selection across **both** modes: (1) clickable/drag-selectable tokens in the companion stream window and (2) manual screen snip / region capture. Handles coordinate conversion (capture pixels <-> logical screen/widget coords), contractions/punctuation offsets, multi-line reading order, and drag-selecting arbitrary clauses across line wraps. | Hand-waving "render transparent clickable boxes over the game" without solving Wayland positioning, focus stealing, or multi-line span selection. (**P0/P1**) |

---

### Domain C: SLA Scientific Rigor & Pedagogical Architecture (`learning-science.md`)

| Check ID | Criterion | Pass Requirements | Automatic Fail / Flag Conditions |
| :--- | :--- | :--- | :--- |
| **C1** | **Genuine Theories & Accurate Attribution** | Accurately grounds and cites: Krashen (`i+1` Input Hypothesis, acknowledging operationalization needs), Nation (95%–98% lexical coverage, BNC/COCA/Oxford bands), Michael Lewis (Lexical Approach: chunks/collocations/phrasal verbs), FSRS v4.5/v5 (Jarrett Ye), Bjork & Bjork (Desirable Difficulties / retrieval & progressive hints), Paivio (Dual Coding: verbal + visual + audio), Schmidt (Noticing Hypothesis), and Laufer & Hulstijn (Involvement Load Hypothesis). | Pseudo-science (learning styles, brain-hemisphere myths), fabricated citations, or misattributed concepts. (**P0**) |
| **C2** | **Accurate FSRS Specification** | Correctly describes FSRS's **DSR** memory model ($D$ Difficulty, $S$ Stability, $R$ Retrievability) and power-law forgetting curve (distinguishing it from SM-2's ease-factor schedule), and specifies concrete maintained implementations (`rs-fsrs`, `py-fsrs`, `ts-fsrs`) and exact state fields (`stability`, `difficulty`, `elapsed_days`, `scheduled_days`, `reps`, `lapses`, `state`, `last_review`). | Writing broken/invented FSRS formulas or confusing SM-2 equations for FSRS. (**P1**) |
| **C3** | **Proper-Noun / Game-Lore Filtering** | Provides concrete mechanics to separate real English vocabulary/collocations from invented fantasy proper nouns and lore terms (*Malenia*, *Novigrad*, *Mithril*, character/place names) using capitalization heuristics, POS/NER, dictionary/frequency absence, and user 1-click "Ignore Lore/Name" feedback. | Treating all unknown OOV words equally as `i+1` learning targets. (**P1**) |
| **C4** | **Adaptive `i+1` Calibration & Non-Flow-Breaking Loop** | Defines a mathematically coherent user vocabulary level estimator (e.g., frequency-band/Zipf mastery curve updated from explicit lookups + passive non-lookup encounters, accounting for cold-start and skip ambiguity). Translates every theory into concrete UI/DB mechanics with <3s in-game interaction and post-session contextual Cloze review anchored to game screenshots + TTS. | Abstract essay without concrete database fields, estimator rules, or review-loop flow. (**P1**) |

---

### Domain D: NLP, Dictionary, Translation & TTS (`nlp-and-translation.md`)

| Check ID | Criterion | Pass Requirements | Automatic Fail / Flag Conditions |
| :--- | :--- | :--- | :--- |
| **D1** | **Offline Dictionary & Morphology (`<30ms`)** | Verifies real open datasets/crates/packages (e.g., ECDICT, WordNet/OMW, `wordfreq`, `lemminflect` / lookup-backed lemmatizer — **NOT** raw Snowball/Porter stemmers alone), covers IPA, Chinese definitions, POS tags, irregular inflections (`slain -> slay`), POS disambiguation (`cast` verb/noun), multi-word phrasal verbs, and a **game slang/mechanics lexicon** (`proc`, `aggro`, `nerf`, `cooldown`, `hitbox`). Proves `<30ms` lookup via local SQLite/FST/in-memory index. | Using a lossy stemmer for lemma lookup (`better -> better`, `slain -> slain`), or invoking a cold heavy NLP pipeline per word click (`>100ms`). (**P1**) |
| **D2** | **Hybrid Translation & Clause Breakdown (`句式拆解`)** | Supports offline local models (`llama.cpp` / Ollama quantized LLMs; explicitly clarifies that Marian/Argos/CTranslate2 NMT models only translate and cannot emit rich syntactic breakdowns) AND configurable online LLMs (OpenAI-compatible / Gemini / DeepL). Defines a **strict JSON schema** (idiomatic ZH, literal gloss, clause/pattern breakdown, collocations, `i+1` notes) plus OCR-typo robustness and JSON parse/timeout fallbacks. | Claiming Argos Translate or DeepL outputs structured syntactic clause breakdowns (`句式拆解`) without an LLM/parser layer, or leaving schema vague. (**P1**) |
| **D3** | **Cross-Platform TTS** | Specifies concrete offline + optional online TTS engines and audio output backends for both Linux (Piper/Kokoro/eSpeak-NG over PipeWire/PulseAudio) and Windows (WinRT `SpeechSynthesizer`/SAPI/Piper/Edge-TTS), including audio caching for FSRS flashcards. | Ignoring Linux Wayland/PipeWire audio or proposing Windows-only TTS. (**P1**) |

---

### Domain E: Anti-Cheat Safety, Competitive UX & Environment Buildability (`ux-and-gamecompat.md` + `env-capabilities.md`)

| Check ID | Criterion | Pass Requirements | Automatic Fail / Flag Conditions |
| :--- | :--- | :--- | :--- |
| **E1** | **Anti-Cheat Safety ("Any Game")** | Explicitly evaluates EAC, BattlEye, Riot Vanguard, VAC, Proton/Wine/Steam Deck, and emulators. Guarantees zero DLL injection, zero DX/GL/Vulkan hooking (`LD_PRELOAD`/proxy DLLs), zero process memory reading, and addresses safe OS hotkey APIs (avoiding risky global `WH_KEYBOARD_LL` / raw `/dev/input` / synthetic input patterns). Honest about DRM/HDCP or kernel-level capture restrictions and exclusive fullscreen limits. | Proposing any process attach, memory read, shader/DX hook, or claiming 100% bypass of kernel-protected exclusive fullscreen. (**P0**) |
| **E2** | **Competitive Analysis & End-to-End UX Blueprint** | Benchmarks LunaTranslator, Yomitan, Game2Text, ShareX, and Anki/FSRS workflows. Designs a cohesive floating companion dock (auto-hide, opacity, font scaling, click-through lock toggle) supporting both **Live Subtitle Watch** (clickable words + cross-line drag-select) and **Instant Screen Snip**, leading to progressive hints -> clause breakdown -> 1-click FSRS card (screenshot + TTS) -> post-session mini-review. | Missing either mode, ignoring click-through vs interactive toggle ergonomics, or creating flow-breaking modal overlays over active gameplay. (**P1**) |
| **E3** | **Local Environment Ground Truth (`env-capabilities.md`)** | Contains **only directly observed** command outputs (no assumptions) for KDE/Wayland/KWin/portal/PipeWire versions, Rust/Node/Python/C++ toolchains, GUI/OCR/audio/SQLite dev headers (`pkg-config`), **package registry/network reachability** (crates.io, PyPI, npm, or local caches), headless test tools, and clear Linux-to-Windows cross-packaging/CI implications. | Fabricated/assumed package availability, unverified tool versions, or silent modification of global system state. (**P0**) |

---

## 3. Cross-Module Interface Consistency Matrix (Synthesis Gate)

Before approving the combined research suite for implementation, `res-verifier` must verify compatibility across all six seams:

| Interface Seam | Upstream -> Downstream | Required Alignment Check |
| :--- | :--- | :--- |
| **1. Stack & Runtime Unification** | `os-compatibility` + `env-capabilities` <-> `ocr-and-selection` + `nlp-and-translation` | Do all components run cleanly inside one unified runtime topology (e.g., single Rust binary, Tauri v2 + Rust core, PySide6 + native extensions, or IPC sidecar) buildable on the probed host and packageable for Windows 10/11 + Linux? |
| **2. Pixel & Coordinate Contract** | `os-compatibility` (Capture + DPI) <-> `ocr-and-selection` (ROI + Boxes) <-> `ux-and-gamecompat` (Snip + Stream) | Are pixel formats (`BGRA8`/`RGBA8`), monitor DPI scale factors, logical-to-physical mappings, and crop bounding boxes unambiguously defined across modules? |
| **3. Selection -> NLP Token Contract** | `ocr-and-selection` <-> `nlp-and-translation` | Does a clicked token pass surrounding sentence/line context + character offsets + OCR confidence so POS disambiguation, phrasal-verb matching, and lore filtering work accurately? |
| **4. NLP JSON <-> SLA Mechanics** | `nlp-and-translation` <-> `learning-science` | Do LLM JSON fields (clauses, collocations, register, hints, lemma, Zipf/frequency) and lore filters map 1:1 to `i+1` estimation, progressive hint tiers, and Cloze card generation? |
| **5. Persistence & Media Assets** | `learning-science` (SQLite/FSRS) <-> `ocr-and-selection` (Screenshot Crop) <-> `nlp-and-translation` (TTS Audio) | Are screenshot crop paths/blobs, TTS audio cache keys, encounter logs, and FSRS card schemas unified under one local storage layout? |
| **6. Performance & OS Parity Budget** | All modules | Does total CPU/RAM/VRAM budget stay light beside a modern 3D game, meet `<30ms` dict lookup and `<200ms` local OCR latency targets, and explicitly map feature parity across **Win 10/11**, **KDE Wayland**, **GNOME Wayland**, and **Linux X11**? |
