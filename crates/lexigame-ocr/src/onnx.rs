//! Tier 1 Primary Cross-Platform OCR: Native Rust PP-OCRv4/v5/v6 DBNet + SVTR CTC
//! directly on `ort 2.0.0-rc.15` (`load-dynamic`, `$LEXIGAME_ORT_LIB`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use image::RgbImage;
use lexigame_types::{
    CaptureFrame, FontProfile, LexiGameError, OcrDimensions, OcrEngine, OcrEngineKind, OcrSnapshot,
    Result, StoragePaths,
};
use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::TensorRef;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::dbnet::{extract_dbnet_boxes, prepare_dbnet_input, DbNetConfig};
use crate::layout::{build_ocr_snapshot, LayoutConfig, RawWordDetection};
use crate::preprocess::{
    gray_to_rgb, guard_frame, preprocess_rescue_variants, preprocess_track_a, PreprocessConfig,
    PreprocessTransform,
};
use crate::svtr::{
    decode_line_with_word_boxes, map_crop_word_to_image_bbox, prepare_svtr_batch_tensor,
    rectify_line_crop, CharacterDict, SvtrConfig,
};
use crate::watch::compute_roi_stroke_signature;

static ORT_ENV_CACHE: Mutex<Option<(PathBuf, Environment)>> = Mutex::new(None);

/// Configuration for native ONNX PP-OCR execution (`ort` `load-dynamic`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnnxModelConfig {
    pub engine_kind: OcrEngineKind,
    /// Optional explicit path to `libonnxruntime.so` / `onnxruntime.dll` (overrides `$LEXIGAME_ORT_LIB`).
    pub ort_lib_path: Option<PathBuf>,
    /// Directory containing `det.onnx`, `rec.onnx`, and character dictionary `.txt`.
    pub models_dir: PathBuf,
    pub det_model_path: Option<PathBuf>,
    pub rec_model_path: Option<PathBuf>,
    pub dict_path: Option<PathBuf>,
    /// Number of CPU intra-op threads (`2..=4` pinned off GPU render queue).
    pub intra_threads: usize,
    /// Minimum mean confidence below which Track B rescue retry runs automatically.
    pub rescue_retry_conf_threshold: f32,
    pub preprocess: PreprocessConfig,
    pub dbnet: DbNetConfig,
    pub svtr: SvtrConfig,
    pub layout: LayoutConfig,
}

impl Default for OnnxModelConfig {
    fn default() -> Self {
        let storage = StoragePaths::resolve_default();
        Self {
            engine_kind: OcrEngineKind::OnnxPpOcrV5,
            ort_lib_path: std::env::var_os("LEXIGAME_ORT_LIB")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            models_dir: storage.models_dir(),
            det_model_path: None,
            rec_model_path: None,
            dict_path: None,
            intra_threads: 2,
            rescue_retry_conf_threshold: 0.72,
            preprocess: PreprocessConfig::default(),
            dbnet: DbNetConfig::default(),
            svtr: SvtrConfig::default(),
            layout: LayoutConfig::default(),
        }
    }
}

/// Structured readiness diagnostic when `libonnxruntime` or ONNX weights are absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnnxRuntimeDiagnostic {
    pub ready: bool,
    pub ort_lib_path: Option<PathBuf>,
    pub det_model_path: Option<PathBuf>,
    pub rec_model_path: Option<PathBuf>,
    pub dict_path: Option<PathBuf>,
    pub missing_components: Vec<String>,
    pub remediation_hint: String,
}

/// Resolves candidate paths and checks whether ONNX Runtime dylib and PP-OCR weights exist on disk.
pub fn probe_onnx_runtime(config: &OnnxModelConfig) -> OnnxRuntimeDiagnostic {
    let mut missing = Vec::new();

    let ort_lib_path = resolve_ort_lib_path(config);
    if ort_lib_path.is_none() {
        missing.push("onnxruntime shared library (libonnxruntime.so / onnxruntime.dll)".to_owned());
    }

    let det_model_path = resolve_model_file(
        config.det_model_path.as_deref(),
        &config.models_dir,
        &[
            "det.onnx",
            "ppocr_v5_mobile_det.onnx",
            "ch_PP-OCRv5_mobile_det.onnx",
            "en_PP-OCRv3_det.onnx",
            "ch_PP-OCRv4_det.onnx",
        ],
    );
    if det_model_path.is_none() {
        missing.push(format!(
            "DBNet detector ONNX model inside `{}`",
            config.models_dir.display()
        ));
    }

    let rec_model_path = resolve_model_file(
        config.rec_model_path.as_deref(),
        &config.models_dir,
        &[
            "rec.onnx",
            "en_PP-OCRv5_mobile_rec.onnx",
            "en_PP-OCRv4_rec.onnx",
            "ppocr_v5_mobile_rec.onnx",
            "ch_PP-OCRv5_mobile_rec.onnx",
        ],
    );
    if rec_model_path.is_none() {
        missing.push(format!(
            "SVTR recognizer ONNX model inside `{}`",
            config.models_dir.display()
        ));
    }

    let dict_path = resolve_model_file(
        config.dict_path.as_deref(),
        &config.models_dir,
        &[
            "en_dict.txt",
            "ppocr_keys_v1.txt",
            "ppocr_keys_en.txt",
            "dict.txt",
        ],
    );
    if dict_path.is_none() {
        missing.push(format!(
            "PP-OCR character dictionary (`en_dict.txt` / `ppocr_keys_v1.txt`) inside `{}`",
            config.models_dir.display()
        ));
    }

    let ready = missing.is_empty();
    let remediation_hint = if ready {
        "ONNX Runtime dynamic library and PP-OCR weights located.".to_owned()
    } else {
        format!(
            "Set LEXIGAME_ORT_LIB to libonnxruntime.so/onnxruntime.dll (>=1.17.x) and run scripts/fetch_ocr_models.py into LEXIGAME_MODELS_DIR (`{}`). Missing: {}",
            config.models_dir.display(),
            missing.join("; ")
        )
    };

    OnnxRuntimeDiagnostic {
        ready,
        ort_lib_path,
        det_model_path,
        rec_model_path,
        dict_path,
        missing_components: missing,
        remediation_hint,
    }
}

fn resolve_ort_lib_path(config: &OnnxModelConfig) -> Option<PathBuf> {
    if let Some(p) = &config.ort_lib_path {
        return p.is_file().then(|| p.clone());
    }
    if let Some(env_p) = std::env::var_os("LEXIGAME_ORT_LIB").filter(|v| !v.is_empty()) {
        let pb = PathBuf::from(env_p);
        return pb.is_file().then_some(pb);
    }

    #[cfg(target_os = "windows")]
    let candidates = [
        config.models_dir.join("onnxruntime.dll"),
        PathBuf::from("onnxruntime.dll"),
    ];
    #[cfg(not(target_os = "windows"))]
    let candidates = [
        config.models_dir.join("libonnxruntime.so"),
        PathBuf::from("/usr/lib64/libonnxruntime.so"),
        PathBuf::from("/usr/lib/libonnxruntime.so"),
        PathBuf::from("/usr/local/lib/libonnxruntime.so"),
        PathBuf::from("libonnxruntime.so"),
    ];

    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            #[cfg(target_os = "windows")]
            let sibling = dir.join("onnxruntime.dll");
            #[cfg(not(target_os = "windows"))]
            let sibling = dir.join("libonnxruntime.so");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }

    None
}

fn resolve_model_file(
    explicit: Option<&Path>,
    models_dir: &Path,
    default_names: &[&str],
) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return p.is_file().then(|| p.to_path_buf());
    }
    for name in default_names {
        let cand = models_dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// Dynamically loads ONNX Runtime (`ort::init_from`) once per process and returns the shared `Environment`.
pub fn init_ort_environment(ort_lib_path: &Path) -> Result<Environment> {
    let mut guard = ORT_ENV_CACHE.lock();
    if let Some((cached_path, env)) = guard.as_ref() {
        if cached_path == ort_lib_path {
            return Ok(env.clone());
        }
        return Ok(env.clone());
    }

    if !ort_lib_path.is_file() {
        return Err(LexiGameError::Ocr(format!(
            "ONNX Runtime shared library not found at `{}` (override with LEXIGAME_ORT_LIB)",
            ort_lib_path.display()
        )));
    }

    let builder = ort::init_from(ort_lib_path).map_err(|e| {
        LexiGameError::Ocr(format!(
            "failed to dynamically load ONNX Runtime from `{}` via ort load-dynamic (requires ORT >= 1.17.x): {e}",
            ort_lib_path.display()
        ))
    })?;

    let env = builder
        .with_name("lexigame-ocr")
        .with_telemetry(false)
        .build()
        .map_err(|e| LexiGameError::Ocr(format!("failed to initialize ORT environment: {e}")))?;

    *guard = Some((ort_lib_path.to_path_buf(), env.clone()));
    Ok(env)
}

struct OnnxInner {
    det_session: Mutex<Session>,
    rec_session: Mutex<Session>,
    dict: CharacterDict,
    config: OnnxModelConfig,
}

/// Tier 1 Cross-Platform Native PP-OCRv4/v5/v6 Engine powered by `ort 2.0.0-rc.15` (`load-dynamic`).
pub struct OnnxPpOcrEngine {
    inner: Arc<OnnxInner>,
}

impl OnnxPpOcrEngine {
    /// Initializes DBNet + SVTR ONNX sessions using `ort::init_from($LEXIGAME_ORT_LIB)`.
    /// Returns an actionable `LexiGameError::Ocr` if the shared library or model weights are absent.
    pub fn from_config(config: OnnxModelConfig) -> Result<Self> {
        let diag = probe_onnx_runtime(&config);
        if !diag.ready {
            return Err(LexiGameError::Ocr(diag.remediation_hint));
        }

        let ort_path = diag.ort_lib_path.ok_or_else(|| {
            LexiGameError::Ocr("LEXIGAME_ORT_LIB / libonnxruntime missing".to_owned())
        })?;
        let det_path = diag
            .det_model_path
            .ok_or_else(|| LexiGameError::Ocr("DBNet det.onnx missing".to_owned()))?;
        let rec_path = diag
            .rec_model_path
            .ok_or_else(|| LexiGameError::Ocr("SVTR rec.onnx missing".to_owned()))?;
        let dict_path = diag
            .dict_path
            .ok_or_else(|| LexiGameError::Ocr("OCR character dict missing".to_owned()))?;

        let env = init_ort_environment(&ort_path)?;
        let threads = config.intra_threads.clamp(1, 8);

        let det_session = build_onnx_session(&env, threads, &det_path, "DBNet")?;
        let rec_session = build_onnx_session(&env, threads, &rec_path, "SVTR")?;

        let dict = CharacterDict::from_file(&dict_path, true)?;

        Ok(Self {
            inner: Arc::new(OnnxInner {
                det_session: Mutex::new(det_session),
                rec_session: Mutex::new(rec_session),
                dict,
                config,
            }),
        })
    }

    pub fn try_default() -> Result<Self> {
        Self::from_config(OnnxModelConfig::default())
    }
}

fn build_onnx_session(
    env: &Environment,
    threads: usize,
    model_path: &Path,
    label: &str,
) -> Result<Session> {
    let session = Session::builder(env)
        .map_err(|e| LexiGameError::Ocr(format!("failed creating {label} SessionBuilder: {e}")))?
        .with_intra_threads(threads)
        .map_err(|e| LexiGameError::Ocr(format!("failed setting {label} intra_threads: {e}")))?
        .with_inter_threads(1)
        .map_err(|e| LexiGameError::Ocr(format!("failed setting {label} inter_threads: {e}")))?
        .with_parallel_execution(false)
        .map_err(|e| LexiGameError::Ocr(format!("failed setting {label} parallel_execution: {e}")))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| LexiGameError::Ocr(format!("failed setting {label} optimization_level: {e}")))?
        .commit_from_file(model_path)
        .map_err(|e| {
            LexiGameError::Ocr(format!(
                "failed to load {label} ONNX session `{}`: {e}",
                model_path.display()
            ))
        })?;
    Ok(session)
}

impl OnnxInner {
    fn warm_up_sync(&self) -> Result<()> {
        let dummy_det = ndarray::Array4::<f32>::zeros((1, 3, 64, 64));
        {
            let mut det = self.det_session.lock();
            let input_ref = TensorRef::from_array_view(&dummy_det)
                .map_err(|e| LexiGameError::Ocr(format!("warm_up det tensor failed: {e}")))?;
            det.run(ort::inputs![input_ref])
                .map_err(|e| LexiGameError::Ocr(format!("warm_up det run failed: {e}")))?;
        }

        let rec_h = self.config.svtr.rec_image_height as usize;
        let dummy_rec = ndarray::Array4::<f32>::zeros((1, 3, rec_h, 320));
        {
            let mut rec = self.rec_session.lock();
            let input_ref = TensorRef::from_array_view(&dummy_rec)
                .map_err(|e| LexiGameError::Ocr(format!("warm_up rec tensor failed: {e}")))?;
            rec.run(ort::inputs![input_ref])
                .map_err(|e| LexiGameError::Ocr(format!("warm_up rec run failed: {e}")))?;
        }

        Ok(())
    }

    fn recognize_sync(
        &self,
        frame: &CaptureFrame,
        font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        let started = Instant::now();
        guard_frame(frame)?;

        let mut pp_cfg = self.config.preprocess.clone();
        pp_cfg.font_profile = font_profile;

        let pre = preprocess_track_a(frame, None, &pp_cfg)?;
        let mut word_dets = self.run_det_and_rec(&pre.rgb, &pre.transform)?;

        let mean_conf = if word_dets.is_empty() {
            0.0
        } else {
            word_dets.iter().map(|d| d.confidence).sum::<f32>() / (word_dets.len() as f32)
        };

        // Automatic Track B rescue retry when Track A returns low confidence or empty on active strokes.
        let should_retry_rescue = mean_conf < self.config.rescue_retry_conf_threshold
            && (word_dets.is_empty()
                || compute_roi_stroke_signature(frame, None, 320, 35)
                    .map(|s| s.rho_stroke > 0.004)
                    .unwrap_or(false));

        if should_retry_rescue {
            let rescue = preprocess_rescue_variants(&pre.rgb);
            if let Ok(rescue_dets) = self.run_det_and_rec(&rescue.rescue_rgb, &pre.transform) {
                let rescue_conf = if rescue_dets.is_empty() {
                    0.0
                } else {
                    rescue_dets.iter().map(|d| d.confidence).sum::<f32>()
                        / (rescue_dets.len() as f32)
                };
                if (word_dets.is_empty() && !rescue_dets.is_empty())
                    || rescue_conf > mean_conf + 0.05
                {
                    word_dets = rescue_dets;
                }
            } else if let Ok(wth_dets) =
                self.run_det_and_rec(&gray_to_rgb(&rescue.white_top_hat), &pre.transform)
            {
                if word_dets.is_empty() && !wth_dets.is_empty() {
                    word_dets = wth_dets;
                }
            }
        }

        let latency_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
        Ok(build_ocr_snapshot(
            frame.frame_id,
            frame.timestamp_ms,
            frame.source_mode,
            self.config.engine_kind,
            latency_ms,
            OcrDimensions {
                w: frame.width,
                h: frame.height,
            },
            &word_dets,
            &self.config.layout,
        ))
    }

    fn run_det_and_rec(
        &self,
        rgb: &RgbImage,
        transform: &PreprocessTransform,
    ) -> Result<Vec<RawWordDetection>> {
        let db_in = prepare_dbnet_input(rgb, &self.config.dbnet)?;

        let line_boxes = {
            let mut det = self.det_session.lock();
            let input_ref = TensorRef::from_array_view(&db_in.tensor)
                .map_err(|e| LexiGameError::Ocr(format!("DBNet input tensor failed: {e}")))?;
            let outputs = det
                .run(ort::inputs![input_ref])
                .map_err(|e| LexiGameError::Ocr(format!("DBNet inference failed: {e}")))?;
            let prob_view = outputs[0]
                .try_extract_array::<f32>()
                .map_err(|e| LexiGameError::Ocr(format!("DBNet output extract failed: {e}")))?;
            extract_dbnet_boxes(prob_view, db_in.src_w, db_in.src_h, &self.config.dbnet)
        };

        if line_boxes.is_empty() {
            return Ok(Vec::new());
        }

        let mut crops = Vec::with_capacity(line_boxes.len());
        for lb in &line_boxes {
            crops.push(rectify_line_crop(
                rgb,
                &lb.quad,
                self.config.svtr.rec_image_height,
                self.config.svtr.min_crop_width,
                self.config.svtr.max_crop_width,
            ));
        }

        let batch_tensor = prepare_svtr_batch_tensor(&crops, &self.config.svtr);
        let logits_batch = {
            let mut rec = self.rec_session.lock();
            let input_ref = TensorRef::from_array_view(&batch_tensor)
                .map_err(|e| LexiGameError::Ocr(format!("SVTR input tensor failed: {e}")))?;
            let outputs = rec
                .run(ort::inputs![input_ref])
                .map_err(|e| LexiGameError::Ocr(format!("SVTR inference failed: {e}")))?;
            let arr = outputs[0]
                .try_extract_array::<f32>()
                .map_err(|e| LexiGameError::Ocr(format!("SVTR output extract failed: {e}")))?;
            arr.to_owned()
        };

        let shape = logits_batch.shape();
        if shape.len() != 3 || shape[0] != line_boxes.len() {
            return Err(LexiGameError::Ocr(format!(
                "unexpected SVTR output tensor shape {:?} for {} line crops",
                shape,
                line_boxes.len()
            )));
        }

        let mut word_detections = Vec::new();
        for (idx, lb) in line_boxes.iter().enumerate() {
            let slice_2d = logits_batch
                .index_axis(ndarray::Axis(0), idx)
                .into_dimensionality::<ndarray::Ix2>()
                .map_err(|e| LexiGameError::Ocr(format!("SVTR 2D slice error: {e}")))?;
            let crop = &crops[idx];
            let line_res =
                decode_line_with_word_boxes(slice_2d, &self.dict, crop, &self.config.svtr);
            let crop_w = crop.width() as f32;

            for cw in line_res.words {
                let (px, py, pw, ph) =
                    map_crop_word_to_image_bbox(&lb.quad, cw.x_start_px, cw.x_end_px, crop_w);
                let frame_bbox = transform.map_box_to_frame_px(px, py, pw, ph);
                word_detections.push(RawWordDetection {
                    raw_text: cw.text,
                    confidence: cw.confidence.min(lb.score),
                    bbox_px: frame_bbox,
                });
            }
        }

        Ok(word_detections)
    }
}

#[async_trait]
impl OcrEngine for OnnxPpOcrEngine {
    fn kind(&self) -> OcrEngineKind {
        self.inner.config.engine_kind
    }

    async fn recognize(
        &self,
        frame: &CaptureFrame,
        font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        let inner = Arc::clone(&self.inner);
        let frame_owned = frame.clone();
        tokio::task::spawn_blocking(move || inner.recognize_sync(&frame_owned, font_profile))
            .await
            .map_err(|e| LexiGameError::Ocr(format!("ONNX OCR worker task panicked: {e}")))?
    }

    fn warm_up(&self) -> Result<()> {
        self.inner.warm_up_sync()
    }
}
