# LexiGame Research Spec: OCR Pipeline, Subtitle-Watch Preprocessing & Pixel-to-Text Interactive Selection

> **Scope & Ownership**: Technical design and comparative evaluation for LexiGame's OCR, preprocessing, subtitle stability detection, and pixel-to-selection interaction layer across **Linux (Wayland/X11)** and **Windows 10/11**.  
> **Target Real-Time Budget**: **< 200 ms** end-to-end (frame capture handoff → preprocess → OCR → word-mapped UI update) on cropped dialogue/HUD regions of interest (ROIs).

---

## 1. Executive Architecture Decision

LexiGame requires high accuracy on hostile game typography—pixel/bitmap fonts, stylized serifs, glowing/outlined text, semi-transparent dialogue boxes over moving 3D scenes, and multi-column RPG tooltips—without shipping a multi-gigabyte runtime or stealing GPU VRAM from the game.

### Recommended 3-Tier Hybrid OCR Architecture

| Tier | Role | Engine & Models | Platforms | Target Latency (Cropped ROI) | Trigger Condition |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Tier 1 (Primary Cross-Platform)** | Universal offline scene/game OCR | **ONNX PP-OCR pipeline** (`PP-OCRv5` / `PP-OCRv6` mobile/tiny via **ONNX Runtime**) | Linux + Windows | **45 – 140 ms** (CPU) / **15 – 45 ms** (DirectML/OpenVINO/CUDA) | Default across all OSes; handles outlines, stylized fonts, translucent boxes |
| **Tier 1B (Windows Zero-Bloat Fast Path)** | Optional ultra-fast OS-native OCR | **`Windows.Media.Ocr` (`OcrEngine`)** via WinRT | Windows 10/11 | **15 – 50 ms** (warm) | Optional Windows fast mode for clean sans-serif subtitles when English pack is present; auto-falls back to Tier 1 on empty/low-match output |
| **Tier 2 (Optional Micro-Crop Verifier)** | Fast clean-print verification | **Tesseract 5 LSTM** (`tessdata_fast` `eng.traineddata`) | Linux + Windows | **40 – 120 ms** (single line/block crop) | Disabled by default; optional tie-breaker only on high-contrast clean text |
| **Tier 3 (On-Demand Escalation)** | Ornate, gothic, handwritten, diegetic lore | **Vision LLM (Cloud API or Local Edge VLM)** | Linux + Windows | **300 – 1,200 ms+** | **User-triggered only** ("Deep Read / AI Retry") or explicit snip when Tier 1 confidence `< 0.72` |

### End-to-End `< 200 ms` Watch-Mode Latency Budget (Tier 1 CPU Path)

For a typical `1280 × 180` subtitle strip (upscaled/padded to `~1280 × 220` or `max_side = 960`):

1. **Zero-copy ROI crop & downscaled change-check** (`5–10 Hz` poll): **1 – 3 ms**
2. **Preprocessing** (border padding + SIMD Lanczos/nearest upscale + conditional LAB CLAHE): **2 – 8 ms**
3. **ONNX Text Detection** (`PP-OCRv5_mobile_det` / `PP-OCRv6_tiny_det` / `en_PP-OCRv3_det`): **25 – 75 ms** (CPU, 2–4 intra-op threads)
4. **Rectification + ONNX Recognition + CTC Word-Box Mapping** (`return_word_box=True`, 1–3 lines): **20 – 55 ms** (CPU)
5. **Reading-order clustering + IPC emit to floating companion UI**: **1 – 3 ms**
- **Total Warm Budget (CPU)**: **~49 – 144 ms** (comfortably inside the `< 200 ms` target without touching game GPU VRAM).

---

## 2. OCR Engine Evaluation & Benchmarks

### 2.1 Comprehensive Comparison Matrix

*Note: Latency figures distinguish cropped subtitle/tooltip ROIs (~0.1–0.3 MP) from full-screen/document captures (~2 MP). Footprint numbers reflect verified package/model sizes; CPU inference timings vary by core count and `max_side` limits.*

| Criterion | **Windows WinRT OCR** (`Windows.Media.Ocr`) | **ONNX RapidOCR / PP-OCRv4–v6** | **Tesseract 5 (LSTM)** | **EasyOCR (PyTorch)** | **Vision LLM Fallback** (Cloud / Local VLM) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Linux Support** | None (Windows 10/11 only) | Full (x86_64 / ARM64) | Full (`libtesseract` + `leptonica`) | Full (requires PyTorch) | Full (HTTP API or local runtime) |
| **Windows Support** | Native OS API | Full (CPU / DirectML) | Full (C++ DLL / crate) | Full (heavy PyTorch wheel) | Full (HTTP API or local runtime) |
| **Cropped ROI Latency** | **15 – 50 ms** warm (cold init slower on first call) | **45 – 140 ms** CPU; **15 – 45 ms** DirectML/GPU | **80 – 250 ms** ROI; **800 – 1,200 ms** full page | **400 – 1,500+ ms** ROI; **2,000 – 5,000+ ms** page CPU | **300 – 800 ms** (Gemini Flash RTT); **150 – 1,200 ms** local GPU |
| **Offline Capability** | Yes (requires Windows English Language Pack installed) | **100% Offline** (bundled ONNX weights) | **100% Offline** | **100% Offline** | Cloud: No; Local VLM: Yes |
| **Model & Runtime Footprint** | **0 MB** bundled in installer | Models: **~6–31 MB** (`PP-OCRv6_tiny` ~6 MB; `v5` mobile ~16–20 MB; `en_v4_rec` ~8 MB + `v3_det` ~2.4 MB). Runtime: `ort` DLL/SO **~15–30 MB** (or `~60–90 MB` Python pip download / `~150–250 MB` unpacked) | `eng.traineddata`: **~4.0 MB** (`tessdata_fast`) or **~14.7 MB** (`tessdata_best`) + C++ libs **~10–30 MB** | Weights ~100–200 MB + **PyTorch/torchvision ~1.5–2.5 GB** unpacked | Cloud: **0 MB** local; Local: **1.5–3.5 GB VRAM** (`Florence-2` / `SmolVLM` / `Qwen2.5-VL-3B`) |
| **Word-Level Bounding Boxes** | **Native** (`OcrLine.Words` → `OcrWord.BoundingRect`, axis-aligned) | **Line polygons native**; word boxes via **`return_word_box=True`** (RapidOCR v2.1.0+ / `oar-ocr`) + projection refinement | **Native** (`ResultIterator` `RIL_WORD` + per-word confidence) | **Line boxes** (CRAFT merges closely spaced words; requires heuristics for words) | **Weak/Absent** for fast token clicks unless prompted for JSON boxes (high latency & drift) |
| **Confidence Scores** | **Not exposed** by WinRT API | Per-line confidence native; word sub-scores inferable from CTC probs | Per-word & per-character confidence (`MeanTextConf` / `Confidence(RIL_WORD)`) | Per-line confidence | Implicit logprobs only; no geometric per-word trust |
| **Pixel / Retro Fonts** | Fair (fails below ~14 px height; needs integer upscale) | **Good–Very Good** with 2×–3× nearest-neighbor upscale | **Poor** (broken strokes shatter LSTM segmentation) | Moderate (better than Tesseract, slow) | **Excellent** |
| **Serif / Stylized / Handwritten** | Poor–Fair (breaks on ornate blackletter, heavy italics, scripts) | **Very Good** (`PP-OCRv5` +13% multi-scenario / handwriting gain over `v4`; `PP-OCRv6` +4.6% det / +5.1% rec over `v5_server`) | **Poor** on ornate/handwritten | Good on mild stylization; poor on dense gothic | **Best-in-Class** (handles Skyrim/Elden Ring serif, Disco Elysium painterly text) |
| **Semi-Transparent / Low-Contrast HUDs** | Fair–Good on clean dark backing; degrades on noisy moving backgrounds | **Strongest local engine** (DBNet + SVTR trained on natural/complex scene backgrounds) | **Very Poor** without fragile per-game binary thresholding | Good (CRAFT handles scene backgrounds well) | **Best-in-Class** |

---

### 2.2 Engine-by-Engine Technical Assessment

#### A. Windows WinRT OCR (`Windows.Media.Ocr.OcrEngine`)
- **API & Bindings**:
  - Rust: `windows` crate (`windows::Media::Ocr::OcrEngine`, `SoftwareBitmap` in `Bgra8`).
  - Python: `winrt-Windows.Media.Ocr` / `winsdk`.
  - Outputs `OcrResult` → `Lines()` (`OcrLine`) → `Words()` (`OcrWord`), each providing `Text()` and axis-aligned `BoundingRect { X, Y, Width, Height }` in input bitmap pixels.
- **Strengths**: Zero bundle footprint, low memory, `< 50 ms` warm execution on cropped game overlays.
- **Critical Limitations**:
  1. **Windows-only** (zero value for Linux native / SteamOS / Wayland).
  2. **Language Pack Dependency**: `OcrEngine::TryCreateFromLanguage(Language("en-US"))` returns `None` if the user's Windows installation lacks the English OCR Optional Feature—apps must gracefully fall back.
  3. **No Confidence Scores & Axis-Aligned Rects Only**: Cannot report per-word uncertainty to trigger VLM escalation; rotated/tilted diegetic text produces inflated bounding boxes.
  4. **Hard Resolution Cap**: Inputs exceeding `OcrEngine::MaxImageDimension()` fail unless pre-downscaled.
  5. **Brittle on Game Typography**: Struggles with small pixel fonts (`< 12–14 px`), tight letter kerning, colored gradient HUDs, and ornate/italic serif fonts.
- **Why NOT `OneOCR` (`oneocr.dll` / `oneocr.onemodel`)**: While Windows 11's Snipping Tool uses a much stronger internal AI engine (`OneOCR`), Microsoft provides **no public API or redistributable license**. Extracting and bundling `oneocr.dll` in LexiGame's installer violates Microsoft copyright/EULA terms, so it must not be used in a distributable product.

#### B. ONNX RapidOCR / PaddleOCR (`PP-OCRv4`, `PP-OCRv5`, `PP-OCRv6`) — **RECOMMENDED PRIMARY**
- **Architecture**: Two-stage pipeline:
  1. **Detector (DBNet / Differentiable Binarization)**: Produces rotated/quadrilateral line polygons (`[[x1,y1], ...]`), resilient to semi-transparent game boxes, outlines, and varying font colors without destructive thresholding.
  2. **Recognizer (SVTR / CRNN with CTC decoding)**: Decodes cropped, perspective-rectified text lines. (Text-line angle classifier `ch_ppocr_mobile_v2.0_cls` at `~0.56 MB` is optional and usually **skipped** for horizontal game subtitles to save ~5–10 ms.)
- **Model Generation Trade-offs**:
  - **English-Compact (`en_PP-OCRv3_det` ~2.4 MB + `en_PP-OCRv4_rec` ~7.7–8.6 MB or `en_PP-OCRv5_mobile_rec` ~7.5 MB)**: Smallest Latin-focused footprint (**~10–11 MB** total weights), fastest CPU recognition because the CTC output dictionary is narrow (ASCII + punctuation, avoiding 6,000+ CJK softmax logits).
  - **Multilingual / Unified (`PP-OCRv5_mobile` ~16 MB rec + ~4.7 MB det; or `PP-OCRv6` `tiny` ~6 MB combined / `small` ~30–31 MB combined)**: `PP-OCRv5` gives ~13 percentage points multi-scenario accuracy gain (handwriting, stylized text); `PP-OCRv6` (PaddleOCR v3.7.0, June 2026, PPLCNetV4 backbone, 50 languages) boosts detection +4.6% and recognition +5.1% over `PP-OCRv5_server`. Note: wider unified dictionaries marginally increase CTC matrix width; for an English-learning app, **English/Latin mobile weights (`~10–16 MB`)** are optimal by default, with `PP-OCRv6_tiny`/`small` or `PP-OCRv5_mobile` selectable if mixed JP/CN+EN UI text is needed.
- **Concrete Libraries**:
  - **Rust Stack** (pairs cleanly with Tauri v2 / native Rust daemon):
    - **`ort`** (ONNX Runtime Rust wrapper; dynamic loading or bundled `libonnxruntime.so` / `onnxruntime.dll`, supports CPU, Windows `DirectML`, Linux `OpenVINO` / `CUDA`).
    - **`rapidocr-core`** or **`oar-ocr`** (`crates.io` crates implementing PaddleOCR DBNet + SVTR/CRNN over `ort`, with `oar-ocr` explicitly exposing `.return_word_box(true)`).
    - *(Alternative zero-C++-runtime Rust baseline: **`ocrs`** using pure-Rust `rten` inference with <20 MB models; lower footprint than `ort`, though trained primarily on printed/HierText layouts and weaker than PP-OCRv5/v6 on heavily stylized/outlined game HUDs.)*
  - **Python Stack** (if Python/PySide6 sidecar or app):
    - Unified **`rapidocr`** PyPI package (replaces deprecated `rapidocr_onnxruntime` / `rapidocr_openvino` split packages; v3.9+ supports `PP-OCRv5` & `PP-OCRv6` ONNX models and `return_word_box=True`). Total pip footprint with `onnxruntime` CPU + `opencv-python-headless` + `pyclipper` + `shapely` is ~60–90 MB compressed (~150–250 MB unpacked).
- **Hardware Acceleration Caution on Gaming PCs**:
  - Running ONNX Runtime on **CPU (2–4 pinned threads)** is preferred for continuous Subtitle Watch so LexiGame does **not** contend with the game's 3D render queue or trigger GPU driver frame-pacing stutters.
  - On Windows/Linux machines with weak CPUs or large full-screen snips, `DirectML` (Windows) or `OpenVINO` iGPU (Linux Intel/AMD) can be offered as an opt-in accelerator toggle, keeping `parallel_execution = false` as required by DirectML.

#### C. Tesseract 5 (LSTM + Leptonica)
- **Concrete Libraries**: Rust **`leptess`** or **`tesseract-rs`**; Python **`tesserocr`** (Cython C-API, avoids subprocess spawn overhead of `pytesseract`!).
- **Footprint**: Very small (`tessdata_fast/eng.traineddata` ~4.0 MB; `tessdata_best/eng.traineddata` ~14.7 MB; `libtesseract` + `libleptonica` ~10–30 MB).
- **Why Unsuitable as Primary Game OCR**:
  - Designed for clean, flat-background scanned documents. Light text on dark semi-transparent game boxes, thick drop shadows, gradients, and decorative HUD borders shatter Tesseract's connected-component/line segmentation unless the user hand-tunes binarization filters per game (the core UX friction of legacy tools like Game2Text).
  - Requires `PSM` tuning (`PSM_SINGLE_BLOCK` vs `PSM_SPARSE_TEXT` 11) and explicit polarity inversion.
- **Narrow Viable Niche**: Optional low-overhead verifier for clean white-on-black document tooltips when ONNX models aren't downloaded yet.

#### D. EasyOCR (PyTorch CRAFT + CRNN)
- **Why Rejected**:
  - **Bundle Bloat**: Pulling `torch` + `torchvision` + `scipy` + `scikit-image` inflates distribution size to **1.5–2.5 GB**.
  - **CPU Latency**: CRAFT + CRNN in eager PyTorch CPU mode takes **~0.4–1.5s on cropped ROIs** and **2–5s on full frames**, breaking the `<200ms` real-time loop by an order of magnitude.
  - **GPU Conflict**: Using PyTorch CUDA while a modern 3D game runs allocates hundreds of MB of VRAM/caching allocator memory, degrading game FPS.

#### E. Vision LLM Fallback (Tier 3)
- **Purpose**: Solve the "impossible 5%"—medieval blackletter headers, cursive handwritten letters/journals, heavily warped world-space signs, and stylized title cards where every traditional OCR fails.
- **Options & Trade-offs**:
  1. **Cloud VLM (User-Configured Key)**: e.g., Gemini Flash / GPT-4o-mini / Qwen-VL API. **0 MB** local VRAM/disk impact on the game, **~300–800 ms** network RTT, highest accuracy on cursive/diegetic typography, and can return OCR + syntactic breakdown in one round-trip. Requires internet & user privacy opt-in (only sends cropped snip on explicit request or confidence trigger).
  2. **Local Edge VLM (Offline Fallback)**:
     - **`Florence-2` (0.23B)**: ~80–250 ms on mid-range GPU, ~1.5–2.5 GB VRAM. Fast dense OCR, weaker instruction-following than VLMs.
     - **`SmolVLM` (256M / 500M)**: ~150–400 ms, **< 1–2 GB VRAM**; viable on systems with spare VRAM.
     - **`Qwen2.5-VL-3B` (Int4/AWQ via `llama.cpp` / Ollama)**: ~400–1,200 ms, ~2.5–3.5 GB VRAM. Highest local cursive/handwriting accuracy, but **must never stay resident in VRAM** while playing VRAM-heavy 3D titles (on-demand load or only for ≥12 GB VRAM GPUs / CPU-offloaded manual snip).

---

## 3. Image Preprocessing Pipeline

### 3.1 Critical Principle: Engine-Aware Dual-Track Preprocessing

A common mistake in game OCR tools is running aggressive binary thresholding (Otsu / adaptive threshold) before *all* OCR engines:
- **DBNet + SVTR (PP-OCR)** are trained on natural/rendered RGB images. Binary thresholding destroys sub-pixel anti-aliasing, erases colored font gradients, and fuses thin serifs with drop shadows—**reducing accuracy**.
- **Tesseract & WinRT** on low-contrast UIs *do* benefit from clean contrast stretching and polarity normalization.

Therefore, LexiGame uses a **Non-Destructive Default Track** for ONNX PP-OCR, and a **Rescue / Contrast-Isolation Track** only on retry or Tesseract fallback.

### 3.2 Preprocessing Stages (Target Total: `2 – 8 ms`)

```text
Raw BGRA Frame -> [1] ROI Crop -> [2] Scale Normalization (Pixel-Art vs AA)
  -> [3] Border Pad (20px) -> [4] Conditional Contrast (LAB CLAHE)
  -> [Track A: RGB/BGR -> ONNX PP-OCR]
  -> (If low conf / retry) [Track B: Color/Top-Hat Isolation or Inversion -> Retry OCR]
```

1. **ROI-First Cropping**:
   - Immediately crop to the user's `Subtitle ROI` or `Snip Rect` before any color conversion or scaling. Cuts pixel volume by **75–95%** compared to 1080p/4K captures.
2. **Resolution & Typography Normalization (`fast_image_resize` SIMD in Rust / `cv2.resize` in Python)**:
   - OCR recognizers expect glyph cap heights around **`24 – 40 px`** (PP-OCR `rec_image_shape` height is typically `48 px` with padding, `32 px` legacy).
   - **Standard HD/4K Anti-Aliased Fonts**: If estimated ROI text height `< 28 px` (e.g., 720p/1080p tiny UI) or ROI height `< 120 px`, upscale `1.5× – 2.0×` using **Lanczos3** or **Bilinear** (`fast_image_resize`, `< 1–3 ms`). Cap max dimension at **`960 px`** (watch mode) or **`1600 px`** (full-screen snip) so DBNet inference stays bounded under 80 ms.
   - **Pixel-Art / Retro Mode (`font_profile = "pixel"`)**: Use strict **Integer Nearest-Neighbor scaling (`2×` or `3×`)**. Bilinear/Lanczos blurs 5×7 pixel glyphs (`e` vs `c`, `i` vs `l`) into unreadable smudges; integer nearest-neighbor preserves crisp stair-step glyph geometry.
3. **Adaptive Border Padding (`16 – 24 px`)**:
   - Tightly dragged subtitle boxes often place the first/last character `2 px` from the crop edge, causing DBNet probability maps to truncate edge letters (`"The"` → `"he"`).
   - Pad all 4 sides by `20 px` using edge-replicated or median-border fill (`< 0.2 ms`). Subtract pad offset `(−20, −20)` when mapping bounding boxes back to screen coordinates!
4. **Conditional Contrast Normalization (LAB `L*` CLAHE)**:
   - Measure global luminance spread `ΔL = P95(L) - P05(L)` on a 1/4th subsampled grayscale view (`< 0.3 ms`).
   - Only when low contrast (`ΔL < 85`, e.g., gray text on slate HUD) or extreme glare occurs, convert ROI to CIE LAB and apply **CLAHE** (`clipLimit = 2.0`, `tileGrid = 8×8`) to `L*` only (`< 2 ms` on cropped ROI).
5. **Rescue Pass for Hostile Backgrounds / Colored HUD Text (Retry Track)**:
   - Triggered automatically if Tier 1 returns empty text despite high edge change, or mean line confidence `< 0.72`:
   - **Bright Subtitles with Dark Outline over Bright Sky/Snow**: Apply morphological **Top-Hat** filter (kernel `~7×7`) or high-luminance + stroke-width mask to suppress bright low-frequency background clouds while keeping sharp glyph strokes.
   - **Dark Ink on Bright Parchment (Lore Books/Scrolls)**: Morphological **Black-Hat** or gentle unsharp mask (`amount = 1.2`, `sigma = 1.0`).
   - **Colored Quest / Buff Text** (e.g., gold `#FFD700`, cyan, crimson): Compute max-channel / saturation-weighted luminance `max(R, G, B)` instead of standard Rec.709 grayscale (`0.299R + 0.587G + 0.114B`, which darkens pure blue/red HUD text!).
   - **Polarity Inversion (Tesseract Track Only)**: If median border luminance `< 110` (light text on dark box), invert `(255 - L)` before passing to Tesseract.

---

## 4. Smart Subtitle-Watch Pipeline

### 4.1 Why Naive Pixel-Diff Fails in Games

In real-time games, subtitle boxes are frequently **semi-transparent (`alpha = 0.4 – 0.75`)** or **borderless floating text** over animated 3D scenes. Camera rotation, rain particles, torchlight, or water shaders change 30–60% of raw RGB pixel values every frame even while the subtitle text is completely static. Naive pixel MSE/SAD triggers nonstop redundant OCR runs, burning CPU and flooding the UI.

### 4.2 Two-Stage Edge-Stabilized Change Detector (`5–10 Hz`, `< 3 ms / tick`)

Run on a downscaled copy of the ROI (width normalized to `≤ 320 px` using box/bilinear filter):

1. **High-Pass / Sobel Stroke Energy Mask (`E_t`)**:
   - Convert to max-luminance grayscale `Y_t = max(R, G, B)` (preserving colored HUD text).
   - Compute fast 3×3 **Sobel gradient magnitude** `G_t = |Gx| + |Gy|` (`< 0.8 ms` on `320×60`).
   - Apply soft noise floor `M_t = (G_t > T_grad)` (e.g., `T_grad = 35`) to create a sparse binary/weighted **stroke-edge map**. Slow camera gradients behind a translucent box have low local spatial frequency and drop below `T_grad`, whereas crisp font edges spike cleanly!
2. **Dual Change Metrics**:
   - **Metric A — Gradient Difference Ratio (`Δ_edge`)**:  
     $$\Delta_{\text{edge}} = \frac{\sum |M_t - M_{t-1}|}{\max(\sum M_t,\ \sum M_{t-1},\ \text{min\_pixels})}$$  
     Sensitive to typewriter character additions (`+2` characters shifts `Δ_edge` above `0.015`), insensitive to smooth background brightness shifts.
   - **Metric B — Perceptual dHash Hamming Distance (`H_dist`)**:  
     Compute 64-bit **dHash** (`img_hash` / `image_hasher` in Rust; `imagehash` / OpenCV DCT in Python) on `M_t` (or lightly blurred `Y_t`). `H_dist >= 4` catches abrupt box swaps, cutscene cuts, or dialogue dismissal in constant time.
   - **Empty-Box Detector (`ρ_stroke`)**:  
     Fraction of active stroke pixels `sum(M_t) / area`. If `ρ_stroke < 0.004`, the dialogue box is empty/faded out.

### 4.3 Typewriter Stability Debounce State Machine

Many RPGs and visual novels reveal subtitles character-by-character ("typewriter effect") or fade in over 150–300 ms. Running OCR mid-reveal produces half-words (`"You sha"`).

```text
                   Δ_edge > T_change OR H_dist >= 4
      +---------------------------------------------------------+
      v                                                         |
  [ IDLE ] ----(Δ_edge > T_change)----> [ CHANGING ] <----------+
     ^                                      |   ^
     |                             (Δ_edge <= T_stable for 1 tick)
     |                                      v   | (Δ_edge > T_stable)
     |                               [ STABILIZING ]
     |                                      |
     |                    +-----------------+-----------------+
     |         (stable >= debounce_ms)              (elapsed >= max_wait_ms
     |                    |                          while CHANGING)
     |                    v                                   |
     +------------- [ OCR_TRIGGER ] <-------------------------+
                          |
                          v
                 [ TEXT_DEDUP & EMIT ]
```

- **Default Tuned Parameters** (user-selectable presets: *Instant VN*, *Standard RPG*, *Fast Action*):
  - Poll interval: **`100 ms`** (`10 Hz`) during active gameplay (`200 ms` when idle).
  - `T_change`: `Δ_edge > 0.018` or `H_dist >= 4`.
  - `T_stable`: `Δ_edge <= 0.006` and `H_dist <= 1`.
  - **`debounce_ms`**: **`250 ms`** (2–3 consecutive stable polls at 10 Hz; `120 ms` for instant-popup VNs, `350 ms` for slow typewriter RPGs).
  - **Starvation Guard (`max_wait_ms = 1,100 ms`)**: If a multi-sentence monologue types continuously for >1.1 s (or background rain keeps `Δ_edge` noisy), trigger an interim OCR read at `1,100 ms` so the player is never blocked waiting for a long speech to finish!
  - **Empty-ROI Short-Circuit**: If `ρ_stroke < 0.004` continuously for 2 ticks, transition to `IDLE` *without* calling OCR, while keeping the **last recognized line pinned** in the Companion Stream.

### 4.4 Post-OCR Text-Level Deduplication & Sticky Retention

1. **Fuzzy Deduplication & Streaming Prefix Merge**:
   - Because translucent backgrounds can occasionally trigger an extra OCR pass on identical text, normalize `S_t` and compare against `S_{t-1}` (captured within `< 2.5 s`):
   - **Exact / Near-Duplicate (`normalized_levenshtein_sim(S_t, S_{t-1}) >= 0.92`)**: Suppress duplicate event; if `mean_conf(S_t) > mean_conf(S_{t-1})`, silently upgrade the stored text & word boxes in place.
   - **Typewriter Extension (`S_t` shares ≥75% character prefix with `S_{t-1}` within `2.0 s`, and `len(S_t) > len(S_{t-1})`)**: Update the **current active stream entry in place** rather than creating a noisy broken history log (`"The ancient"` → `"The ancient dragon awakens."`).
2. **Sticky Subtitle Retention**:
   - Timed combat/cutscene subtitles vanish off-screen in 2–4 seconds—before a learner can finish clicking a word. Retaining the most recent 1–2 pinned entries plus a scrollable session buffer (`last 50 lines`) with their **cropped game thumbnails** ensures zero rush and preserves Dual Coding screenshot context even after the cutscene advances.

---

## 5. Interactive Word & Sentence Selection UX from Pixels

### 5.1 Solving the Line-Box vs. Word-Box Gap

Accurate single-word clicking and arbitrary cross-line phrase selection require **per-word bounding boxes**, not just full-line boxes:

- **WinRT & Tesseract**: Return word bounding boxes natively (`OcrLine.Words` / `RIL_WORD`).
- **ONNX PP-OCR / RapidOCR**: Natively detects text **lines**, not words. LexiGame solves this in two layered steps:
  1. **CTC Word-Box Decoding (`return_word_box=True`)**: Enable RapidOCR's `CalRecBoxes` / `oar-ocr`'s `.return_word_box(true)`. RapidOCR v2.1.0+ groups English/numeric CTC peak timestamps along the rectified crop width directly into **word-level bounding boxes** (rather than character-only boxes).
  2. **Whitespace Projection Alignment Fallback**: When a custom/quantized ONNX recognizer lacks CTC word-box mapping or merges tightly kerned game words (`"ofthe"` split by recognizer dictionary/post-process, or `word_results` returns misaligned spans):
     - Project vertical column energy `C[x] = ∑_y max(0, sobel_x_y)` across the rectified line crop.
     - Find `K - 1` deepest local minima valleys matching the `K` whitespace-separated tokens in the recognized line string, constrained to monotonically ordered proportional character widths.
     - Map resulting sub-segments back through the inverse perspective transform of the line polygon to original ROI pixel coordinates.

### 5.2 Reading-Order Reconstruction & Tokenization

Raw OCR detections arrive in arbitrary detector scan order. Before rendering:

1. **Column Clustering (Recursive XY-Cut / Gutters)**:
   - For multi-column game menus (e.g., RPG stats left column + lore flavor right column), project bounding boxes onto the X-axis. Any vertical whitespace gutter wider than `1.5 × median_line_height` spanning ≥60% of cluster height splits the region recursively left-to-right before vertical sorting.
2. **Line Grouping & De-Hyphenation**:
   - Group words into visual lines when vertical overlap `IoU_y >= 0.45` (or `|y_center_a - y_center_b| < 0.5 × min(h_a, h_b)`), then sort ascending by `x_left`.
   - Join soft-hyphenated line wraps (`"for-\nmidable"` → `"formidable"` display token while keeping both physical pixel bboxes linked!).
3. **Linguistic Token Normalization vs. Display**:
   - Separate `raw_token` (`"slain,"`) from `clean_lookup_token` (`"slain"`) and preserve contraction integrity (`"don't"`, `"you've"`, `"well-known"`).
   - Assign sequential **`reading_index: 0..N-1`** and group into **`sentence_id`** spans using terminal punctuation (`.`, `!`, `?`, `…`) + vertical paragraph spacing (`gap_y > 1.4 × median_line_height`).

### 5.3 Dual Interactive Surfaces in the Floating Companion Window

#### Surface A: Live Flowing Companion Stream (Primary During Active Play)
- **Why not always overlay on the game?** Clicking directly on top of a running game risks intercepting movement/camera clicks or fighting borderless/exclusive fullscreen focus.
- **Interaction Design**:
  - OCR outputs stream into the compact, non-activating floating side dock (`WS_EX_NOACTIVATE` on Windows; click-focus-safe layer/panel on Linux—see `os-compatibility.md`) as **clean, high-contrast interactive text tokens** (`<span data-idx="12" data-sent="3">`).
  - **Single Word Click (or Hover + Modifier)**: Opens `< 30 ms` offline dictionary/morphology card (`slain → slay`, IPA, POS, frequency band, contextual Chinese gloss).
  - **Arbitrary Cross-Line Drag Selection**: Standard text selection swipe across any span—even mid-clause across wrapped lines (`"had he not\nbroken the oath"`)—captures exact `selected_text` + full `sentence_id` context + `crop_image_ref` and dispatches to the Sentence-Pattern Breakdown drawer.
  - **Sentence Quick-Action**: Double-click (or click subtle `[Sentence]` pill at line end) selects the entire `sentence_id` span in one gesture.

#### Surface B: Interactive Frozen-Snip Canvas (On-Demand Screen Region Capture)
- **Trigger**: Global hotkey (e.g., `Alt+S` / `Ctrl+Shift+X`) for inventory tooltips, skill trees, quest logs, books, or world labels.
- **Flow**:
  1. Freeze/snapshot screen region (`res-os-overlay`) → user drags rubber-band box → OCR runs once (`~50–130 ms`).
  2. Floating companion drawer displays the **captured game crop** overlaid with an interactive **transparent vector/DOM hitbox layer** aligned via normalized coordinates `(x_norm, y_norm, w_norm, h_norm) * displayed_canvas_size`.
- **Ergonomic Pixel Selection Mechanics (PDF.js / Live Text Model)**:
  1. **Padded Voronoi Hit-Testing**: Tiny 10–12px RPG tooltip text is hard to click accurately. Expand each word hitbox by `±5 px` horizontally and `±6 px` vertically, resolving overlaps via midpoint Voronoi split between adjacent words. Any tap within 12 px snaps cleanly to the nearest word token!
  2. **Reading-Order Contiguous Drag (Solves 2D Rectangle Bug)**:
     - A naive 2D rubber-band rectangle breaks on multi-line clauses (dragging from the right end of Line 1 to the left start of Line 2 leaves out the middle words of Line 1 and start of Line 2!).
     - Instead:
       - `pointerdown`: Hit-test nearest word → set `anchor_idx`.
       - `pointermove` (`distance > 4 px`): Hit-test nearest word → set `focus_idx` → highlight **every `WordToken` with `reading_index ∈ [min(anchor_idx, focus_idx) .. max(anchor_idx, focus_idx)]`**!
       - `pointerup`: If `distance <= 4 px` → **Single Word Lookup**; else → **Phrase/Clause Breakdown**.
     - **Escape Hatch (`Alt + Drag` Rectangular Filter)**: Holding `Alt` switches drag mode to geometric intersection (`word.bbox ∩ drag_rect != ∅`) for multi-column stat tables or inventory attribute lists where the user wants only one vertical column.
  3. **In-Canvas "AI Deep Read" Retry Button**: If local OCR mangled an ornate gothic book title, one click sends the exact cropped snip buffer to Tier 3 Vision LLM and re-populates the interactive tokens.

---

## 6. Cross-Module Data Contracts & Interfaces

Designed for clean integration with **OS Capture (`os-compatibility.md`)**, **NLP & Translation (`nlp-and-translation.md`)**, **SLA/FSRS (`learning-science.md`)**, and **Companion UI (`ux-and-game-compat.md`)**.

### 6.1 Input from OS Capture Layer
```json
{
  "frame_id": "u64",
  "timestamp_ms": "u64",
  "source_mode": "subtitle_watch | manual_snip",
  "monitor_id": "string",
  "dpi_scale": 1.5,
  "screen_rect_px": { "x": 320, "y": 820, "w": 1280, "h": 180 },
  "pixel_format": "BGRA8",
  "width": 1280,
  "height": 180,
  "buffer_ref": "shared_mem_or_bytes"
}
```

### 6.2 Output from OCR Pipeline → Companion UI
```json
{
  "snapshot_id": "uuid",
  "frame_id": "u64",
  "timestamp_ms": "u64",
  "engine": "onnx_ppocr_v5 | onnx_ppocr_v6 | winrt_ocr | tesseract5 | vlm_fallback",
  "latency_ms": 68,
  "is_stream_update": true,
  "replaces_snapshot_id": "uuid | null",
  "mean_confidence": 0.94,
  "low_confidence_flag": false,
  "image_dimensions": { "w": 1280, "h": 180 },
  "crop_artifact_id": "cache://crops/snap_123.webp",
  "sentences": [
    {
      "sentence_id": 0,
      "text": "Had he not broken the oath, the citadel would still stand.",
      "word_range": [0, 10]
    }
  ],
  "words": [
    {
      "reading_index": 0,
      "line_index": 0,
      "sentence_id": 0,
      "raw_text": "Had",
      "clean_text": "Had",
      "confidence": 0.97,
      "bbox_norm": { "x": 0.041, "y": 0.18, "w": 0.032, "h": 0.24 },
      "joined_from_hyphen": false
    }
  ]
}
```
*Note: Normalized coordinates (`[0.0, 1.0]`) decouple OCR inference resolution (e.g., 2× integer-upscaled pixel crops) from DPI-scaled UI rendering in the Companion Window.*

### 6.3 Selection Payload → NLP / Translation & FSRS Deck
```json
{
  "snapshot_id": "uuid",
  "selection_mode": "word | phrase | sentence",
  "selected_text": "broken the oath",
  "selected_word_indices": [3, 4, 5],
  "enclosing_sentence": "Had he not broken the oath, the citadel would still stand.",
  "crop_image_ref": "cache://crops/snap_123.webp",
  "line_bbox_norm": { "x": 0.03, "y": 0.15, "w": 0.92, "h": 0.65 },
  "trigger_vlm_refine": false
}
```

---

## 7. Concrete Stack Mapping (Aligned to Both Candidate App Architectures)

Because OS/GUI stack selection is finalized in `os-compatibility.md`, below are the verified library mappings for the two leading cross-platform architectures:

| Pipeline Component | **Rust Core / Tauri v2 Stack (Recommended)** | **Python / PySide6 Stack (Alternative)** |
| :--- | :--- | :--- |
| **ONNX PP-OCR Inference** | `ort` + `oar-ocr` (native `.return_word_box(true)`) or `rapidocr-core` (`DirectML` opt-in on Win) | `rapidocr` (unified PyPI package, `return_word_box=True`) + `onnxruntime` |
| **Windows Fast-Path OCR** | `windows` crate (`windows::Media::Ocr::OcrEngine`) | `winrt-Windows.Media.Ocr` / `winsdk` |
| **Tesseract Optional Fallback** | `leptess` or `tesseract-rs` (`tessdata_fast`) | `tesserocr` (C-API, no subprocess overhead) |
| **Image Resize & Padding** | `fast_image_resize` (SIMD AVX2/SSE4/NEON) + `image` | `opencv-python-headless` (`cv2.resize`, `copyMakeBorder`) |
| **Contrast / Sobel / CLAHE** | `imageproc` (Sobel, contrast) + custom SIMD/OpenCV FFI if CLAHE needed | `opencv-python-headless` (`cv2.cvtColor` LAB, `cv2.createCLAHE`, `cv2.Sobel`) |
| **Perceptual Hash / Diff** | `img_hash` or `image_hasher` (dHash) + custom `M_t` stroke diff | `imagehash` / OpenCV DCT or custom vectorized NumPy `M_t` diff |
| **Fuzzy Text Deduplication** | `strsim` (Jaro-Winkler / normalized Levenshtein) | `rapidfuzz` (C++ SIMD Jaro-Winkler / ratio) |
| **Companion Selection UI** | Tauri WebView HTML/CSS/TS DOM spans + SVG/Canvas Voronoi overlay | Qt6 `QGraphicsView` / `QWebEngineView` or PySide6 custom `QPainter` hitbox layer |

---

## 8. Key Engineering Risks & Verification Targets

1. **CTC Word-Box Merging on Stylized Kerning**: Tightly tracked game fonts can cause `return_word_box=True` to fuse two words (`"ofthe"`) or misplace box widths across wide capitals (`W`/`M`).  
   - *Mitigation*: Run the vertical whitespace projection alignment pass whenever token count in `clean_text` mismatches CTC word-box count, and assert `sum(word_widths) ≈ line_width`.
2. **Translucent Subtitle False Triggers**: Animated particles/water behind low-alpha boxes can trigger continuous resets in `CHANGING` state.  
   - *Mitigation*: Enforce `T_grad` noise-flooring on Sobel energy + `max_wait_ms = 1,100 ms` starvation cap + post-OCR `0.92` similarity dedup so UI never flickers or duplicates.
3. **Cold-Start Spike (`> 500 ms` on first frame)**: Loading ONNX Runtime graphs on the first subtitle frame creates a UX hitch.  
   - *Mitigation*: Pre-warm ONNX `Det` + `Rec` sessions asynchronously at app launch with a `320×48` dummy tensor before enabling Subtitle Watch.
4. **Benchmark Validation Suite (To Be Built)**: Test against a curated 6-category game screenshot fixture set (`clean_sans`, `pixel_art_1x`, `translucent_3d_bg`, `colored_outline_hud`, `ornate_serif`, `multi_column_tooltip`) measuring P50/P95 latency, CER/WER, word-click hit accuracy, and memory overhead on both Linux and Windows.
