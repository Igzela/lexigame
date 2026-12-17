//! Tier 1B (`Windows.Media.Ocr` on Windows), Tier 2 (`tesseract` CLI fallback),
//! deterministic `MockOcrEngine` / `FixtureOcrEngine`, and 3-tier `HybridOcrEngine`.

use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use image::{DynamicImage, ImageFormat};
use lexigame_types::{
    CaptureFrame, FontProfile, LexiGameError, OcrDimensions, OcrEngine, OcrEngineKind, OcrSnapshot,
    Result,
};
use parking_lot::Mutex;
use serde::Deserialize;

use crate::layout::{build_ocr_snapshot, LayoutConfig, RawWordDetection};
use crate::preprocess::{
    guard_frame, preprocess_rescue_variants, preprocess_track_a, PreprocessConfig,
    PreprocessTransform,
};
use crate::vlm::VlmOcrEngine;

/// Returns `true` when compiled for Windows 10/11 where `Windows.Media.Ocr` is available.
pub fn winrt_ocr_supported_on_os() -> bool {
    cfg!(target_os = "windows")
}

/// Checks whether the `tesseract` CLI executable is available on `PATH` (or at `custom_bin`).
pub fn tesseract_cli_available(custom_bin: Option<&Path>) -> bool {
    let bin = custom_bin
        .map(|p| p.as_os_str().to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("tesseract"));
    Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
pub mod winrt {
    //! Tier 1B Optional Windows 10/11 Fast Path (`Windows.Media.Ocr.OcrEngine`).

    use super::*;
    use crate::preprocess::resize_rgb_fir;
    use fast_image_resize::{FilterType, ResizeAlg};
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine as WinrtEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

    struct WinrtThreadGuard {
        should_uninitialize: bool,
    }

    impl WinrtThreadGuard {
        fn enter() -> Result<Self> {
            match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
                Ok(()) => Ok(Self {
                    should_uninitialize: true,
                }),
                Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(Self {
                    should_uninitialize: false,
                }),
                Err(err) => Err(LexiGameError::Ocr(format!(
                    "RoInitialize(RO_INIT_MULTITHREADED) failed: {err}"
                ))),
            }
        }
    }

    impl Drop for WinrtThreadGuard {
        fn drop(&mut self) {
            if self.should_uninitialize {
                unsafe { RoUninitialize() };
            }
        }
    }

    /// Windows 10/11 WinRT `Windows.Media.Ocr` engine adapter.
    pub struct WinrtOcrEngine {
        language_tag: String,
        preprocess: PreprocessConfig,
        layout: LayoutConfig,
    }

    impl WinrtOcrEngine {
        pub fn new_english() -> Result<Self> {
            Self::new("en-US")
        }

        pub fn new(language_tag: impl Into<String>) -> Result<Self> {
            let _winrt_guard = WinrtThreadGuard::enter()?;
            let tag = language_tag.into();
            // Validate language pack availability eagerly.
            let _ = create_winrt_engine(&tag)?;
            Ok(Self {
                language_tag: tag,
                preprocess: PreprocessConfig::default(),
                layout: LayoutConfig::default(),
            })
        }

        fn recognize_sync(
            &self,
            frame: &CaptureFrame,
            font_profile: FontProfile,
        ) -> Result<OcrSnapshot> {
            let started = Instant::now();
            guard_frame(frame)?;
            let _winrt_guard = WinrtThreadGuard::enter()?;

            let mut pp_cfg = self.preprocess.clone();
            pp_cfg.font_profile = font_profile;
            let pre = preprocess_track_a(frame, None, &pp_cfg)?;

            let engine = create_winrt_engine(&self.language_tag)?;
            let max_dim = WinrtEngine::MaxImageDimension().unwrap_or(4096).max(64);

            let (rgb_for_winrt, extra_scale) =
                if pre.rgb.width() > max_dim || pre.rgb.height() > max_dim {
                    let s = (max_dim as f32) / (pre.rgb.width().max(pre.rgb.height()) as f32);
                    let nw = ((pre.rgb.width() as f32) * s).round().max(1.0) as u32;
                    let nh = ((pre.rgb.height() as f32) * s).round().max(1.0) as u32;
                    let resized = resize_rgb_fir(
                        &pre.rgb,
                        nw,
                        nh,
                        ResizeAlg::Convolution(FilterType::Bilinear),
                    )?;
                    (resized, s)
                } else {
                    (pre.rgb.clone(), 1.0_f32)
                };

            let (w, h) = rgb_for_winrt.dimensions();
            let mut bgra = Vec::with_capacity((w as usize) * (h as usize) * 4);
            for px in rgb_for_winrt.as_raw().chunks_exact(3) {
                bgra.push(px[2]);
                bgra.push(px[1]);
                bgra.push(px[0]);
                bgra.push(255);
            }

            let writer = DataWriter::new().map_err(|e| {
                LexiGameError::Ocr(format!("WinRT DataWriter creation failed: {e}"))
            })?;
            writer
                .WriteBytes(&bgra)
                .map_err(|e| LexiGameError::Ocr(format!("WinRT WriteBytes failed: {e}")))?;
            let buffer = writer
                .DetachBuffer()
                .map_err(|e| LexiGameError::Ocr(format!("WinRT DetachBuffer failed: {e}")))?;
            let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
                &buffer,
                BitmapPixelFormat::Bgra8,
                w as i32,
                h as i32,
            )
            .map_err(|e| {
                LexiGameError::Ocr(format!("WinRT SoftwareBitmap creation failed: {e}"))
            })?;

            let result = engine
                .RecognizeAsync(&bitmap)
                .map_err(|e| LexiGameError::Ocr(format!("WinRT RecognizeAsync failed: {e}")))?
                .join()
                .map_err(|e| {
                    LexiGameError::Ocr(format!("WinRT RecognizeAsync join failed: {e}"))
                })?;

            let lines = result
                .Lines()
                .map_err(|e| LexiGameError::Ocr(format!("WinRT OcrResult.Lines failed: {e}")))?;

            let mut dets = Vec::new();
            let line_count = lines.Size().unwrap_or(0);
            for li in 0..line_count {
                let Ok(line) = lines.GetAt(li) else {
                    continue;
                };
                let Ok(words) = line.Words() else {
                    continue;
                };
                let word_count = words.Size().unwrap_or(0);
                for wi in 0..word_count {
                    let Ok(word) = words.GetAt(wi) else {
                        continue;
                    };
                    let Ok(text_h) = word.Text() else {
                        continue;
                    };
                    let raw_text = text_h.to_string_lossy();
                    if raw_text.trim().is_empty() {
                        continue;
                    }
                    let Ok(rect) = word.BoundingRect() else {
                        continue;
                    };
                    let pre_x = rect.X / extra_scale;
                    let pre_y = rect.Y / extra_scale;
                    let pre_w = rect.Width / extra_scale;
                    let pre_h = rect.Height / extra_scale;
                    let frame_bbox = pre
                        .transform
                        .map_box_to_frame_px(pre_x, pre_y, pre_w, pre_h);
                    dets.push(RawWordDetection {
                        raw_text,
                        // WinRT does not expose confidence scores; assign neutral baseline.
                        confidence: 0.85,
                        bbox_px: frame_bbox,
                    });
                }
            }

            let latency_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
            Ok(build_ocr_snapshot(
                frame.frame_id,
                frame.timestamp_ms,
                frame.source_mode,
                OcrEngineKind::WinrtOcr,
                latency_ms,
                OcrDimensions {
                    w: frame.width,
                    h: frame.height,
                },
                &dets,
                &self.layout,
            ))
        }
    }

    fn create_winrt_engine(language_tag: &str) -> Result<WinrtEngine> {
        let h_tag = HSTRING::from(language_tag);
        if let Ok(lang) = Language::CreateLanguage(&h_tag) {
            if let Ok(eng) = WinrtEngine::TryCreateFromLanguage(&lang) {
                return Ok(eng);
            }
        }
        WinrtEngine::TryCreateFromUserProfileLanguages().map_err(|e| {
            LexiGameError::Ocr(format!(
                "Windows.Media.Ocr unavailable for `{language_tag}` (install Windows English OCR optional feature): {e}"
            ))
        })
    }

    #[async_trait]
    impl OcrEngine for WinrtOcrEngine {
        fn kind(&self) -> OcrEngineKind {
            OcrEngineKind::WinrtOcr
        }

        async fn recognize(
            &self,
            frame: &CaptureFrame,
            font_profile: FontProfile,
        ) -> Result<OcrSnapshot> {
            let lang = self.language_tag.clone();
            let preprocess = self.preprocess.clone();
            let layout = self.layout.clone();
            let frame_owned = frame.clone();
            tokio::task::spawn_blocking(move || {
                let runner = WinrtOcrEngine {
                    language_tag: lang,
                    preprocess,
                    layout,
                };
                runner.recognize_sync(&frame_owned, font_profile)
            })
            .await
            .map_err(|e| LexiGameError::Ocr(format!("WinRT OCR task panicked: {e}")))?
        }

        fn warm_up(&self) -> Result<()> {
            let _winrt_guard = WinrtThreadGuard::enter()?;
            let _ = create_winrt_engine(&self.language_tag)?;
            Ok(())
        }
    }
}

/// Tier 2 Optional `tesseract` CLI fallback adapter (`std::process::Command`).
#[derive(Debug, Clone)]
pub struct TesseractCliEngine {
    binary_path: PathBuf,
    language: String,
    psm: u8,
    preprocess: PreprocessConfig,
    layout: LayoutConfig,
}

impl Default for TesseractCliEngine {
    fn default() -> Self {
        Self {
            binary_path: PathBuf::from("tesseract"),
            language: "eng".to_owned(),
            psm: 6,
            preprocess: PreprocessConfig::default(),
            layout: LayoutConfig::default(),
        }
    }
}

impl TesseractCliEngine {
    pub fn new(binary_path: impl Into<PathBuf>, language: impl Into<String>, psm: u8) -> Self {
        Self {
            binary_path: binary_path.into(),
            language: language.into(),
            psm,
            preprocess: PreprocessConfig::default(),
            layout: LayoutConfig::default(),
        }
    }

    pub fn is_available(&self) -> bool {
        tesseract_cli_available(Some(&self.binary_path))
    }

    fn recognize_sync(
        &self,
        frame: &CaptureFrame,
        font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        let started = Instant::now();
        guard_frame(frame)?;

        if !self.is_available() {
            return Err(LexiGameError::Ocr(format!(
                "`{}` binary not found on system PATH for Tesseract fallback",
                self.binary_path.display()
            )));
        }

        let mut pp_cfg = self.preprocess.clone();
        pp_cfg.font_profile = font_profile;
        let pre = preprocess_track_a(frame, None, &pp_cfg)?;
        let rescue = preprocess_rescue_variants(&pre.rgb);

        let mut png_bytes = Cursor::new(Vec::new());
        DynamicImage::ImageLuma8(rescue.tesseract_luma)
            .write_to(&mut png_bytes, ImageFormat::Png)
            .map_err(|e| LexiGameError::Ocr(format!("failed encoding PNG for tesseract: {e}")))?;

        let mut child = Command::new(&self.binary_path)
            .args([
                "stdin",
                "stdout",
                "--psm",
                &self.psm.to_string(),
                "-l",
                &self.language,
                "tsv",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| LexiGameError::Ocr(format!("failed spawning tesseract CLI: {e}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(png_bytes.get_ref())?;
        }

        let output = child.wait_with_output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(LexiGameError::Ocr(format!(
                "tesseract exited with {}: {stderr}",
                output.status
            )));
        }

        let tsv = String::from_utf8_lossy(&output.stdout);
        let dets = parse_tesseract_tsv(&tsv, &pre.transform)?;
        let latency_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;

        Ok(build_ocr_snapshot(
            frame.frame_id,
            frame.timestamp_ms,
            frame.source_mode,
            OcrEngineKind::Tesseract5,
            latency_ms,
            OcrDimensions {
                w: frame.width,
                h: frame.height,
            },
            &dets,
            &self.layout,
        ))
    }
}

#[async_trait]
impl OcrEngine for TesseractCliEngine {
    fn kind(&self) -> OcrEngineKind {
        OcrEngineKind::Tesseract5
    }

    async fn recognize(
        &self,
        frame: &CaptureFrame,
        font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        let cloned = self.clone();
        let frame_owned = frame.clone();
        tokio::task::spawn_blocking(move || cloned.recognize_sync(&frame_owned, font_profile))
            .await
            .map_err(|e| LexiGameError::Ocr(format!("Tesseract task panicked: {e}")))?
    }

    fn warm_up(&self) -> Result<()> {
        if self.is_available() {
            Ok(())
        } else {
            Err(LexiGameError::Ocr(format!(
                "`{}` binary unavailable",
                self.binary_path.display()
            )))
        }
    }
}

/// Parses Tesseract `tsv` output (`level == 5` word rows) and maps boxes back via `transform`.
pub fn parse_tesseract_tsv(
    tsv: &str,
    transform: &PreprocessTransform,
) -> Result<Vec<RawWordDetection>> {
    let mut lines = tsv.lines();
    let header = lines
        .next()
        .ok_or_else(|| LexiGameError::Ocr("empty Tesseract TSV output".to_owned()))?;
    if !header.starts_with("level\t") {
        return Err(LexiGameError::Ocr(format!(
            "unexpected Tesseract TSV header: `{header}`"
        )));
    }

    let mut dets = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let level: u8 = cols[0].trim().parse().unwrap_or(0);
        if level != 5 {
            continue;
        }
        let text = cols[11].trim();
        if text.is_empty() {
            continue;
        }
        let left: f32 = cols[6].trim().parse().unwrap_or(0.0);
        let top: f32 = cols[7].trim().parse().unwrap_or(0.0);
        let width: f32 = cols[8].trim().parse().unwrap_or(0.0);
        let height: f32 = cols[9].trim().parse().unwrap_or(0.0);
        let conf: f32 = cols[10].trim().parse().unwrap_or(-1.0);
        if width <= 0.0 || height <= 0.0 || conf < 0.0 {
            continue;
        }

        let bbox_px = transform.map_box_to_frame_px(left, top, width, height);
        dets.push(RawWordDetection {
            raw_text: text.to_owned(),
            confidence: (conf / 100.0).clamp(0.0, 1.0),
            bbox_px,
        });
    }

    Ok(dets)
}

/// Deterministic mock `OcrEngine` for offline unit & integration testing.
pub struct MockOcrEngine {
    kind: OcrEngineKind,
    by_frame_id: Mutex<HashMap<u64, Vec<RawWordDetection>>>,
    default_detections: Mutex<Vec<RawWordDetection>>,
    layout: LayoutConfig,
    call_count: AtomicUsize,
    warmed_up: AtomicBool,
}

impl MockOcrEngine {
    pub fn new(kind: OcrEngineKind) -> Self {
        Self {
            kind,
            by_frame_id: Mutex::new(HashMap::new()),
            default_detections: Mutex::new(Vec::new()),
            layout: LayoutConfig::default(),
            call_count: AtomicUsize::new(0),
            warmed_up: AtomicBool::new(false),
        }
    }

    pub fn with_frame_detections(self, frame_id: u64, detections: Vec<RawWordDetection>) -> Self {
        self.by_frame_id.lock().insert(frame_id, detections);
        self
    }

    pub fn with_default_detections(self, detections: Vec<RawWordDetection>) -> Self {
        *self.default_detections.lock() = detections;
        self
    }

    pub fn set_frame_detections(&self, frame_id: u64, detections: Vec<RawWordDetection>) {
        self.by_frame_id.lock().insert(frame_id, detections);
    }

    pub fn call_count(&self) -> usize {
        self.call_count.load(Ordering::SeqCst)
    }

    pub fn is_warmed_up(&self) -> bool {
        self.warmed_up.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl OcrEngine for MockOcrEngine {
    fn kind(&self) -> OcrEngineKind {
        self.kind
    }

    async fn recognize(
        &self,
        frame: &CaptureFrame,
        _font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        guard_frame(frame)?;
        self.call_count.fetch_add(1, Ordering::SeqCst);

        let dets = {
            let map = self.by_frame_id.lock();
            if let Some(found) = map.get(&frame.frame_id) {
                found.clone()
            } else {
                self.default_detections.lock().clone()
            }
        };

        Ok(build_ocr_snapshot(
            frame.frame_id,
            frame.timestamp_ms,
            frame.source_mode,
            self.kind,
            4,
            OcrDimensions {
                w: frame.width,
                h: frame.height,
            },
            &dets,
            &self.layout,
        ))
    }

    fn warm_up(&self) -> Result<()> {
        self.warmed_up.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct FixtureManifestWord {
    raw_text: String,
    bbox_px: FixtureBboxPx,
}

#[derive(Debug, Deserialize)]
struct FixtureBboxPx {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Debug, Deserialize)]
struct FixtureManifest {
    fixture_id: String,
    image_dimensions: FixtureDims,
    words: Vec<FixtureManifestWord>,
}

#[derive(Debug, Deserialize)]
struct FixtureDims {
    w: u32,
    h: u32,
}

/// Offline test harness adapter loading synthetic ground-truth manifests from `tests/fixtures/`.
pub struct FixtureOcrEngine {
    fixtures: HashMap<u64, Vec<RawWordDetection>>,
    by_name: HashMap<String, (u32, u32, Vec<RawWordDetection>)>,
    layout: LayoutConfig,
}

impl FixtureOcrEngine {
    pub fn from_fixtures_dir(dir: &Path) -> Result<Self> {
        let mut by_name = HashMap::new();
        let entries = std::fs::read_dir(dir)?;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let content = std::fs::read_to_string(&path)?;
            let Ok(manifest) = serde_json::from_str::<FixtureManifest>(&content) else {
                continue;
            };
            let dets: Vec<RawWordDetection> = manifest
                .words
                .iter()
                .map(|w| RawWordDetection {
                    raw_text: w.raw_text.clone(),
                    confidence: 0.96,
                    bbox_px: (w.bbox_px.x, w.bbox_px.y, w.bbox_px.w, w.bbox_px.h),
                })
                .collect();
            by_name.insert(
                manifest.fixture_id,
                (
                    manifest.image_dimensions.w,
                    manifest.image_dimensions.h,
                    dets,
                ),
            );
        }

        Ok(Self {
            fixtures: HashMap::new(),
            by_name,
            layout: LayoutConfig::default(),
        })
    }

    pub fn bind_frame_id(&mut self, frame_id: u64, fixture_id: &str) -> Result<()> {
        let (_, _, dets) = self
            .by_name
            .get(fixture_id)
            .ok_or_else(|| LexiGameError::Config(format!("unknown fixture_id `{fixture_id}`")))?;
        self.fixtures.insert(frame_id, dets.clone());
        Ok(())
    }
}

#[async_trait]
impl OcrEngine for FixtureOcrEngine {
    fn kind(&self) -> OcrEngineKind {
        OcrEngineKind::OnnxPpOcrV5
    }

    async fn recognize(
        &self,
        frame: &CaptureFrame,
        _font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        guard_frame(frame)?;
        let dets = self.fixtures.get(&frame.frame_id).cloned().ok_or_else(|| {
            LexiGameError::Ocr(format!(
                "no fixture ground-truth registered for frame_id={}",
                frame.frame_id
            ))
        })?;

        Ok(build_ocr_snapshot(
            frame.frame_id,
            frame.timestamp_ms,
            frame.source_mode,
            OcrEngineKind::OnnxPpOcrV5,
            5,
            OcrDimensions {
                w: frame.width,
                h: frame.height,
            },
            &dets,
            &self.layout,
        ))
    }

    fn warm_up(&self) -> Result<()> {
        Ok(())
    }
}

/// 3-Tier Hybrid `OcrEngine` orchestrator (`WinRT` fast path -> `ONNX PP-OCR` -> `Tesseract` -> on-demand `VLM`).
pub struct HybridOcrEngine {
    winrt_fast_path: Option<Arc<dyn OcrEngine>>,
    primary_onnx: Option<Arc<dyn OcrEngine>>,
    tesseract_fallback: Option<Arc<dyn OcrEngine>>,
    vlm_fallback: Option<Arc<VlmOcrEngine>>,
    min_accept_confidence: f32,
}

impl HybridOcrEngine {
    pub fn new(
        winrt_fast_path: Option<Arc<dyn OcrEngine>>,
        primary_onnx: Option<Arc<dyn OcrEngine>>,
        tesseract_fallback: Option<Arc<dyn OcrEngine>>,
        vlm_fallback: Option<Arc<VlmOcrEngine>>,
    ) -> Self {
        Self {
            winrt_fast_path,
            primary_onnx,
            tesseract_fallback,
            vlm_fallback,
            min_accept_confidence: 0.72,
        }
    }

    pub fn with_min_accept_confidence(mut self, thresh: f32) -> Self {
        self.min_accept_confidence = thresh;
        self
    }

    /// Explicit user-triggered Tier 3 VLM escalation ("Deep Read / AI Retry").
    pub async fn recognize_deep_read(
        &self,
        frame: &CaptureFrame,
        font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        let vlm = self.vlm_fallback.as_ref().ok_or_else(|| {
            LexiGameError::Config("Tier 3 VLM fallback is not configured".to_owned())
        })?;
        vlm.recognize(frame, font_profile).await
    }
}

#[async_trait]
impl OcrEngine for HybridOcrEngine {
    fn kind(&self) -> OcrEngineKind {
        if let Some(p) = &self.primary_onnx {
            p.kind()
        } else if let Some(w) = &self.winrt_fast_path {
            w.kind()
        } else if let Some(t) = &self.tesseract_fallback {
            t.kind()
        } else {
            OcrEngineKind::VlmFallback
        }
    }

    async fn recognize(
        &self,
        frame: &CaptureFrame,
        font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        guard_frame(frame)?;

        // Tier 1B optional fast path (clean sans-serif subtitles on Windows).
        if font_profile != FontProfile::Pixel {
            if let Some(winrt) = &self.winrt_fast_path {
                if let Ok(snap) = winrt.recognize(frame, font_profile).await {
                    if !snap.words.is_empty() && snap.mean_confidence >= self.min_accept_confidence
                    {
                        return Ok(snap);
                    }
                }
            }
        }

        // Tier 1 primary ONNX PP-OCR.
        let mut best: Option<OcrSnapshot> = None;
        if let Some(primary) = &self.primary_onnx {
            match primary.recognize(frame, font_profile).await {
                Ok(snap) => {
                    if !snap.words.is_empty() && snap.mean_confidence >= self.min_accept_confidence
                    {
                        return Ok(snap);
                    }
                    best = Some(snap);
                }
                Err(LexiGameError::DrmProtected) => return Err(LexiGameError::DrmProtected),
                Err(_) => {}
            }
        }

        // Tier 2 optional Tesseract fallback when primary unavailable or empty/low-confidence.
        if let Some(tess) = &self.tesseract_fallback {
            if let Ok(snap) = tess.recognize(frame, font_profile).await {
                let take_tess = match &best {
                    None => !snap.words.is_empty(),
                    Some(prev) => {
                        prev.words.is_empty()
                            || (!snap.words.is_empty()
                                && snap.mean_confidence > prev.mean_confidence + 0.05)
                    }
                };
                if take_tess {
                    best = Some(snap);
                }
            }
        }

        best.ok_or_else(|| {
            LexiGameError::Ocr(
                "no local OCR tier succeeded (check ONNX runtime/models or Tesseract availability)"
                    .to_owned(),
            )
        })
    }

    fn warm_up(&self) -> Result<()> {
        if let Some(primary) = &self.primary_onnx {
            primary.warm_up()?;
        } else if let Some(winrt) = &self.winrt_fast_path {
            winrt.warm_up()?;
        } else if let Some(tess) = &self.tesseract_fallback {
            tess.warm_up()?;
        }
        Ok(())
    }
}
