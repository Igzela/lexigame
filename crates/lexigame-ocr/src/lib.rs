//! OCR pipeline, dual-track preprocessing, Sobel/dHash subtitle-watch debounce,
//! native Rust PP-OCR DBNet+SVTR over `ort` (`load-dynamic`), and interactive selection.

pub mod backends;
pub mod dbnet;
pub mod layout;
pub mod onnx;
pub mod preprocess;
pub mod svtr;
pub mod vlm;
pub mod watch;

#[cfg(target_os = "windows")]
pub use backends::winrt::WinrtOcrEngine;
pub use backends::{
    parse_tesseract_tsv, tesseract_cli_available, winrt_ocr_supported_on_os, FixtureOcrEngine,
    HybridOcrEngine, MockOcrEngine, TesseractCliEngine,
};
pub use dbnet::{
    extract_dbnet_boxes, prepare_dbnet_input, DbNetConfig, DbNetInput, DetectedLineBox,
};
pub use layout::{
    build_ocr_snapshot, clean_lookup_token, cluster_reading_order, hit_test_word_voronoi,
    select_rect_alt_drag, select_span, LayoutConfig, RawWordDetection,
};
pub use lexigame_types::{
    byte_range_for_char_span, slice_char_span, CaptureFrame, FontProfile, LexiGameError,
    LookupRequest, NormalizedRect, OcrDimensions, OcrEngine, OcrEngineKind, OcrSentence,
    OcrSnapshot, OcrWord, Result, ScreenRectPx, SelectionMode, SourceMode, StoragePaths,
};
pub use onnx::{probe_onnx_runtime, OnnxModelConfig, OnnxPpOcrEngine, OnnxRuntimeDiagnostic};
pub use preprocess::{
    apply_lab_clahe, bgra_frame_to_rgb, diagnose_frame, dynamic_image_to_capture_frame,
    guard_frame, looks_like_pixel_art, max_rgb_luma_image, measure_luma_spread_p95_p05,
    preprocess_rescue_variants, preprocess_track_a, AppliedScaleMode, BorderFillMode,
    FrameGuardStatus, PreprocessConfig, PreprocessMeta, PreprocessTransform, PreprocessedFrame,
    RescueVariants,
};
pub use svtr::{
    ctc_decode_with_word_boxes, decode_line_with_word_boxes, map_crop_word_to_image_bbox,
    prepare_svtr_batch_tensor, rectify_line_crop, split_words_by_sobel_projection, CharacterDict,
    CtcLineResult, CtcWordBox, SvtrConfig,
};
pub use vlm::{
    encode_base64, extract_vlm_text_from_response, parse_vlm_content_to_snapshot, VlmConfig,
    VlmOcrEngine, VlmProviderKind,
};
pub use watch::{
    compute_roi_stroke_signature, normalize_snapshot_text, CommitReason, DedupConfig,
    DedupDecision, RoiStrokeSignature, SubtitleStreamBuffer, SubtitleWatchEngine, TextDeduplicator,
    WatchConfig, WatchPreset, WatchState, WatchTickOutcome,
};

/// Confirms `ort` dynamic-loading link configuration compiles cleanly.
pub fn onnx_load_dynamic_ready() -> bool {
    true
}
