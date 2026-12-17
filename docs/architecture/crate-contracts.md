# LexiGame Workspace Architecture & Crate Contracts (M0 Verified)

**Milestone:** M0 Compile & Integration Gate  
**Architecture Reference:** [`docs/research/verification-and-synthesis.md`](../research/verification-and-synthesis.md) (ADR-001 & Seams 1–6)  
**Shared Contract Crate:** [`crates/lexigame-types`](../../crates/lexigame-types/src/lib.rs)

---

## 1. Workspace Crate Topology & Dependency Boundaries

| Crate | Kind / Binaries | Owns | Forbidden Dependencies |
| :--- | :--- | :--- | :--- |
| `lexigame-types` | `lib` | Seams 1–5 shared structs, enums, traits, `LexiGameError`, `StoragePaths`, `realign_char_ranges`, DPI/black-frame/char-span helpers | Any OS, SQLite, UI, or HTTP runtime libs |
| `lexigame-os` | `lib` | `PlatformOverlay` (`sctk` `zwlr_layer_shell_v1` / `xdg_toplevel` / `x11rb` / Win32), `CaptureBackend` (`ashpd` ScreenCast + `pw_screencast_bridge.py` / `x11rb` XShm / DXGI DDA + WGC), `HotkeyRouter` (`ashpd` GlobalShortcuts / X11 / `RegisterHotKey` / UDS IPC), `AudioSink` (`LinuxCliAudioSink` default; `rodio`+`cpal` behind `native-audio`) | `openssl-sys`, `alsa-sys` (unless `--features native-audio`), `bindgen`/`libclang`, `webkit2gtk`, `gtk3` |
| `lexigame-ocr` | `lib` | `OcrEngine` (PP-OCR DBNet+SVTR over `ort` `load-dynamic`, Windows `Windows.Media.Ocr` optional fast path, Tier 3 VLM via `reqwest`), dual-track preprocessing (`fast_image_resize` + `imageproc` + `image`), Sobel/dHash debounce, `strsim` dedup, Voronoi/XY-cut word-box extraction | `ort/download-binaries`, `bindgen`, `openssl-sys` |
| `lexigame-nlp` | `lib` | `<30 ms` offline lookup (`rusqlite` mmap `lexicon.db`, `aho-corasick` MWEs, `fst` inflection index, averaged-perceptron/lexicon POS tagger), Mode A strict-JSON LLM (`reqwest` `rustls-tls`) + Mode B offline rule-based clause chunker, `TranslatorProvider` & `TtsProvider` | `openssl-sys`, `rust-stemmers` as primary lemmatizer, `espeak-ng` static linking |
| `lexigame-sla` | `lib` | FSRS-5 scheduler (`fsrs`), 1PL Zipf IRT calibration (`theta_zipf`), 4-stage `lore_filter`, SQLite WAL `lexigame.db` persistence, WebP screenshot crop writer (`image` pure-Rust `image-webp`) | Silent FSRS mutation from passive encounters |
| `lexigame-ui` | `lib` | Pure-Rust `egui` + `tiny-skia` + `fontdb` + `ab_glyph` floating companion dock, `TokenFlow` reading-order selection, 4-tier Learning Drawer, post-session Cloze review | **Never** imports `smithay-client-toolkit`, `x11rb`, `ashpd`, `zbus`, or `windows`; adapts solely via `PlatformCapabilities` |
| `lexigame-ctl` | `bin` (`lexigame-ctl`) | Lightweight CLI sending `HotkeyAction` JSON over `$LEXIGAME_CTL_SOCKET` / `\\.\pipe\lexigame-ctl` | Heavy OCR/UI/DB deps |
| `lexigame-app` | `bin` (`lexigame`) | Main process wiring `lexigame-os` (`softbuffer` surface) + `lexigame-ui` + async capture/OCR/NLP/SLA workers; enables `lexigame-os/native-audio` on `cfg(windows)` | Unconditional `native-audio` on Linux |

---

## 2. Verified Dependency Versions & Build Hygiene

Verified against `Cargo.lock` and `cargo tree --workspace --target x86_64-unknown-linux-gnu --offline`:
- **Zero `openssl-sys`**, **zero `alsa-sys`**, **zero `bindgen` / `clang-sys`**, **zero `aws-lc-sys`**, **zero `ravif` / `dav1d`**, **zero `gtk` / `webkit` / `pipewire-sys`** in the Linux default build graph.
- **Audio Feature Gate (`native-audio`):** Declared on `lexigame-os` (`native-audio = ["dep:rodio", "dep:cpal"]`, default **off** on Linux so hosts lacking `alsa-lib-devel` build cleanly) and forwarded on `lexigame-app` (`native-audio = ["lexigame-os/native-audio"]`). Automatically activated on Windows via `[target.'cfg(windows)'.dependencies] lexigame-os = { workspace = true, features = ["native-audio"] }` in `crates/lexigame-app/Cargo.toml`.

### Locked Crate Versions (`Cargo.lock`)

| Subsystem | Crate | Locked Version | Verified Feature / Hygiene Notes |
| :--- | :--- | :--- | :--- |
| **Wayland / X11 / Portals** | `smithay-client-toolkit` | `0.21.1` | `default-features = false, features = ["calloop", "xkbcommon"]` (`wayland-client 0.31.15`, `wayland-protocols-wlr 0.3.12`) |
| | `x11rb` | `0.14.0` | `allow-unsafe-code`, `dl-libxcb`, `shm`, `xfixes`, `xinput`, `randr`, `shape`, `render` (`softbuffer 0.4.8` uses `0.13.2` internally) |
| | `ashpd` | `0.14.3` | `default-features = false, features = ["tokio", "screencast", "global_shortcuts", "screenshot", "wayland"]` (`zbus 6.6.0` on `tokio`) |
| **UI & Rendering** | `egui` | `0.38.0` | `default_fonts`, `serde` (pure Rust, zero `winit`/`glow`) |
| | `softbuffer` | `0.4.8` | `default-features = false, features = ["x11", "x11-dlopen", "wayland", "wayland-dlopen"]` (omits `kms`/`drm`; uses GDI on Windows) |
| | `tiny-skia` | `0.12.0` | `default-features = false, features = ["std", "simd"]` |
| | `fontdb` / `ab_glyph` | `0.24.0` / `0.2.33` | Pure-Rust `fontconfig-parser` system font discovery + TTF/OTF rasterization |
| **OCR & Vision** | `ort` / `ort-sys` | `2.0.0-rc.15` | `default-features = false, features = ["load-dynamic", "ndarray", "tracing"]` (loads `libonnxruntime.so` / `onnxruntime.dll` at runtime) |
| | `image` | `0.25.10` | `default-features = false, features = ["png", "jpeg", "webp", "rayon"]` (pure-Rust `image-webp 0.2.5`) |
| | `imageproc` | `0.27.0` | `default-features = false, features = ["rayon", "fft"]` |
| | `fast_image_resize` | `6.2.0` | `image`, `rayon` (SIMD Lanczos3 / Nearest resize) |
| | `ndarray` / `strsim` | `0.17.2` / `0.11.1` | Shared with `ort` and `fsrs`; Levenshtein/Jaro-Winkler OCR dedup |
| **NLP & HTTP** | `rusqlite` / `libsqlite3-sys` | `0.40.2` / `0.38.2` | `bundled`, `serde_json` (compiles bundled SQLite3 via `gcc`, zero `bindgen`) |
| | `aho-corasick` / `fst` | `1.1.5` / `0.4.7` | Longest-match MWE automaton & O(1) inflection FST |
| | `reqwest` | `0.12.28` | `default-features = false, features = ["rustls-tls", "json", "blocking"]` (`rustls 0.23.49` + `ring 0.17.14`, avoiding `0.13.x`'s `aws-lc-rs`) |
| **SLA & FSRS** | `fsrs` | `7.0.0` | FSRS-5/6 DSR scheduling & optimizer (`ndarray 0.17.2`) |
| **Core / Async / CLI** | `tokio` / `serde` / `serde_json` | `1.54.2` / `1.0.230` / `1.0.157` | `ashpd 0.14.3` requires `tokio ^1.54.1` |
| | `uuid` / `sha2` / `thiserror` | `1.29.3` / `0.10.9` / `2.0.21` | `sha2 0.10` matches `ort` |
| | `clap` / `tracing` / `dirs` | `4.6.10` / `0.1.45` / `6.0.0` | `parking_lot 0.12.5`, `async-trait 0.1.92` |
| **Windows-Only (`cfg(windows)`)** | `windows` | `0.101.0` | Strictly under `[target.'cfg(windows)'.dependencies]`: Win32 DXGI/D3D11/GDI/HiDpi/Messaging/LibraryLoader/WinRT + WinRT `Media_Core`, `Media_Ocr`, `Media_SpeechSynthesis`, `Graphics_Capture`, `Graphics_Imaging` |
| | `rodio` / `cpal` | `0.23.0` / `0.18.2` | Gated under `native-audio` (`rodio` `playback` + `wav` + `vorbis`, WASAPI Shared on Windows) |

---

## 3. Task 4 Crate Evaluation & Verified API Notes

### 3.1 `oar-ocr` / `rapidocr-core` vs. Native Rust DBNet + SVTR over `ort`
- **Inspected on crates.io:**
  - `oar-ocr` (`0.11.2`, `oar-ocr-core 0.11.2`): defaults to `download-binaries` + `simd`, pulls `ort =2.0.0-rc.15`, `clipper2-rust ^1.0.3` (C++), `tokenizers ^0.23`, `nalgebra ^0.35`, `zip ^9.5`, and exposes no `load-dynamic` feature on `oar-ocr` itself.
  - `rapidocr-core` (`0.3.1`, ~5.9k downloads): pins `ort =2.0.0-rc.15` (referencing `ort/load-dynamic`) alongside older `imageproc ^0.25` and `toml ^0.8`, conflicting with `imageproc 0.27`.
- **Decision for `lexigame-ocr`:** Implement the focused **native Rust PP-OCR DBNet + SVTR CTC pipeline directly on `ort 2.0.0-rc.15` (`load-dynamic`) + `image 0.25` + `imageproc 0.27` + `fast_image_resize 6.2`**. This avoids C++ `clipper2-rust`/`tokenizers` build risk, eliminates duplicate `imageproc` versions, preserves full control over `return_word_box` CTC peak grouping + vertical Sobel whitespace projection fallback, and keeps cold/warm session loading under `LEXIGAME_ORT_LIB`.
- **Verified `ort 2.0.0-rc.15` API:**
  - Feature `load-dynamic` activates `preload-dylibs` + `ort-sys/disable-linking` and exports `ort::init_from(path)` (in addition to `ort::init()`).
  - Requires runtime ONNX Runtime shared library `>= 1.17.x` (matching `MINOR_VERSION = ort_sys::ORT_API_VERSION = 17` under default `api-17`).

### 3.2 `postagger` vs. Native Averaged-Perceptron / Lexicon POS Tagger
- **Inspected on crates.io:**
  - `postagger` (`0.0.3`, ~4.3k downloads): minimal runtime wrapper around `serde`/`serde_json` + optional `jni ^0.21.1` requiring external downloaded JSON weight blobs and offering no built-in lexicon/inflection integration.
  - `pos-tagger` (`0.2.0`) and `english-pos-tagger` (`0.2.0`): small regex/lexicon crates (<1.5k downloads).
- **Decision for `lexigame-nlp`:** Implement a clean **pure-Rust Averaged Perceptron + Lexicon POS tagger** (~150 lines) backed directly by `lexicon.db`'s `entries.pos_dist` and `inflections.coarse_pos` plus compact Penn Treebank suffix/context feature weights, paired with the deterministic **Mode B Rule-Based Clause Chunker** over PTB tags + subordinators/inversion triggers.

### 3.3 Key Verified Crate API Signatures (for Wave 2B Implementers)
- **`fsrs 7.0.0`:**
  - `FSRS::new(Some(&params))` or `FSRS::default()`
  - `fsrs.next_states(previous_state: Option<MemoryState>, desired_retention: f32, elapsed_days: u32) -> Result<NextStates>`
  - `MemoryState { stability: f32, difficulty: f32 }`; `NextStates.{again, hard, good, easy}` contain `ItemState { memory: MemoryState, interval: f32 }`.
  - Optimizer: `fsrs::compute_parameters(ComputeParametersInput { ... })` when `>= 200` `fsrs_review_logs` accumulate.
  - Note: `lexigame-sla` owns discrete `CardState` (`0..3`), `step`, `reps`, `lapses`, and `due_at` in `lexigame.db` (`fsrs_cards`).
- **`ashpd 0.14.3`:**
  - `Screencast::new().await?` -> `create_session` -> `select_sources(..., SelectSourcesOptions::default().set_sources(SourceType::MONITOR | SourceType::WINDOW).set_cursor_mode(CursorMode::METADATA).set_persist_mode(PersistMode::ExplicitlyRevoked))` -> `start` -> `open_pipe_wire_remote` (`OwnedFd`) + `stream.pipe_wire_node_id()`.
  - Hand off the PipeWire FD (with `FD_CLOEXEC` cleared) + `node_id` to `/usr/bin/python3 helpers/pw_screencast_bridge.py` emitting binary frames (`u32 width, u32 height, u64 timestamp_ms, bytes BGRA8`).
  - `GlobalShortcuts::new().await?` using `APP_ID = "io.lexigame.LexiGame"`.
- **`smithay-client-toolkit 0.21.1`:**
  - `LayerShell::bind(&globals, &qh)` -> `create_layer_surface(&qh, surface, Layer::Overlay, Some("lexigame"), None)`; set `KeyboardInteractivity::None` (`OnDemand` only for `OverlayMode::TextInputActive`), `set_exclusive_zone(-1)`, empty `Region` for click-through, and fall back to `xdg_toplevel` on GNOME Mutter when `zwlr_layer_shell_v1` is absent.
- **`egui 0.38.0` + `softbuffer 0.4.8` + `tiny-skia 0.12.0`:**
  - `egui::Context::run(raw_input, ui_fn)` returns `FullOutput` (`textures_delta`, `shapes`, `pixels_per_point`). `lexigame-ui` tessellates `shapes` into `ClippedPrimitive` meshes and rasterizes via `tiny-skia` into an RGBA/ARGB pixel buffer presented by `lexigame-os` via `softbuffer::Surface::buffer_mut()`.

---

## 4. Frozen Runtime Identity, Binary Names & Env Vars

- **Binaries:** `lexigame` (from `crates/lexigame-app`) and `lexigame-ctl` (from `crates/lexigame-ctl`).
- **Wayland `app_id` / `StartupWMClass`:** `io.lexigame.LexiGame` (`lexigame_types::APP_ID`).
- **Environment Overrides:**
  - `LEXIGAME_DATA_DIR`: Overrides Seam 5 root (`$XDG_DATA_HOME/lexigame` on Linux; `%LOCALAPPDATA%\LexiGame` on Windows).
  - `LEXIGAME_LEXICON_DB`: Overrides read-only `lexicon.db` path.
  - `LEXIGAME_MODELS_DIR`: Overrides ONNX model directory (`<root>/models`).
  - `LEXIGAME_ORT_LIB`: Overrides `libonnxruntime.so` / `onnxruntime.dll` path for `ort::init_from`.
  - `LEXIGAME_PW_BRIDGE`: Overrides path to `helpers/pw_screencast_bridge.py`.
  - `LEXIGAME_CTL_SOCKET`: Overrides `lexigame-ctl` UDS/named-pipe endpoint (`$XDG_RUNTIME_DIR/lexigame-ctl.sock` / `\\.\pipe\lexigame-ctl`).
