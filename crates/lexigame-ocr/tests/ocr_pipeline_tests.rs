use std::path::PathBuf;
use std::sync::Arc;

use image::{DynamicImage, Rgb, RgbImage};
use lexigame_ocr::{
    apply_lab_clahe, build_ocr_snapshot, compute_roi_stroke_signature, ctc_decode_with_word_boxes,
    decode_line_with_word_boxes, diagnose_frame, dynamic_image_to_capture_frame,
    extract_dbnet_boxes, extract_vlm_text_from_response, guard_frame, hit_test_word_voronoi,
    looks_like_pixel_art, max_rgb_luma_image, measure_luma_spread_p95_p05, parse_tesseract_tsv,
    parse_vlm_content_to_snapshot, preprocess_rescue_variants, preprocess_track_a,
    probe_onnx_runtime, select_rect_alt_drag, select_span, split_words_by_sobel_projection,
    AppliedScaleMode, CaptureFrame, CharacterDict, CommitReason, DbNetConfig, DedupDecision,
    FixtureOcrEngine, FontProfile, FrameGuardStatus, HybridOcrEngine, LayoutConfig, LexiGameError,
    MockOcrEngine, NormalizedRect, OcrDimensions, OcrEngine, OcrEngineKind, OnnxModelConfig,
    OnnxPpOcrEngine, PreprocessConfig, PreprocessTransform, RawWordDetection, ScreenRectPx,
    SelectionMode, SourceMode, SubtitleStreamBuffer, SubtitleWatchEngine, SvtrConfig,
    TextDeduplicator, VlmConfig, VlmOcrEngine, VlmProviderKind, WatchConfig, WatchPreset,
    WatchState,
};
use ndarray::{Array2, Array4};
use serde::Deserialize;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
}

#[derive(Debug, Deserialize)]
struct TestRoiPx {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

#[derive(Debug, Deserialize)]
struct TestBboxPx {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Debug, Deserialize)]
struct TestWord {
    reading_index: usize,
    line_index: usize,
    sentence_id: usize,
    raw_text: String,
    clean_text: String,
    char_start: usize,
    char_end: usize,
    bbox_px: TestBboxPx,
}

#[derive(Debug, Deserialize)]
struct TestSentence {
    sentence_id: usize,
    text: String,
    word_range: [usize; 2],
}

#[derive(Debug, Deserialize)]
struct TestManifest {
    text: String,
    source_mode: String,
    roi_px: TestRoiPx,
    sentences: Vec<TestSentence>,
    words: Vec<TestWord>,
}

fn load_fixture_frame_and_manifest(
    name: &str,
    frame_id: u64,
    ts_ms: u64,
) -> (CaptureFrame, TestManifest) {
    let dir = fixtures_dir();
    let img_path = dir.join(format!("{name}.png"));
    let json_path = dir.join(format!("{name}.json"));

    let img = image::open(&img_path).expect("fixture PNG should open");
    let manifest_str = std::fs::read_to_string(&json_path).expect("fixture JSON should read");
    let manifest: TestManifest =
        serde_json::from_str(&manifest_str).expect("fixture JSON should parse");

    let mode = match manifest.source_mode.as_str() {
        "screen_snip" => SourceMode::ScreenSnip,
        "cursor_snip" => SourceMode::CursorSnip,
        _ => SourceMode::SubtitleWatch,
    };

    let frame = dynamic_image_to_capture_frame(&img, frame_id, ts_ms, mode);
    (frame, manifest)
}

#[test]
fn drm_black_frame_guard_triggers_explicit_diagnostic_and_error() {
    let (drm_frame, _) = load_fixture_frame_and_manifest("drm_black_frame", 1, 100);
    let diag = diagnose_frame(&drm_frame);
    match diag {
        FrameGuardStatus::DrmOrEmptyFrame {
            mean_luma,
            stddev_luma,
            is_empty,
        } => {
            assert!(!is_empty);
            assert!(mean_luma < 5.0);
            assert!(stddev_luma < 1.0);
        }
        other => panic!("expected DrmOrEmptyFrame, got {other:?}"),
    }

    assert!(matches!(
        guard_frame(&drm_frame),
        Err(LexiGameError::DrmProtected)
    ));
    assert!(matches!(
        preprocess_track_a(&drm_frame, None, &PreprocessConfig::default()),
        Err(LexiGameError::DrmProtected)
    ));

    let empty_frame = CaptureFrame {
        frame_id: 2,
        timestamp_ms: 200,
        source_mode: SourceMode::SubtitleWatch,
        monitor_id: "test".to_owned(),
        dpi_scale: 1.0,
        screen_rect_px: ScreenRectPx::default(),
        width: 1280,
        height: 720,
        bgra_bytes: vec![],
    };
    assert!(matches!(
        diagnose_frame(&empty_frame),
        FrameGuardStatus::DrmOrEmptyFrame { is_empty: true, .. }
    ));
}

#[test]
fn dark_rpg_subtitle_track_a_lanczos_padding_and_transform_roundtrip() {
    let (frame, manifest) = load_fixture_frame_and_manifest("dark_rpg_subtitle", 10, 500);
    let roi = ScreenRectPx::new(
        manifest.roi_px.x,
        manifest.roi_px.y,
        manifest.roi_px.w,
        manifest.roi_px.h,
    );

    let cfg = PreprocessConfig {
        font_profile: FontProfile::AntiAliased,
        estimated_text_height_px: Some(20), // < 24 px triggers Lanczos3 upscaling
        ..Default::default()
    };

    let pre = preprocess_track_a(&frame, Some(roi), &cfg).expect("preprocess should succeed");
    assert_eq!(pre.meta.scale_mode, AppliedScaleMode::Lanczos3);
    assert!(pre.transform.scale_x > 1.2);
    assert_eq!(pre.transform.pad_left, 20);
    assert_eq!(pre.transform.pad_top, 20);
    assert!(pre.rgb.width() > roi.w + 40);
    assert!(pre.rgb.height() > roi.h + 40);

    // Map a known word back through PreprocessTransform to verify round-trip accuracy.
    let w0 = &manifest.words[0];
    let pre_x =
        (w0.bbox_px.x - roi.x as f32) * pre.transform.scale_x + pre.transform.pad_left as f32;
    let pre_y =
        (w0.bbox_px.y - roi.y as f32) * pre.transform.scale_y + pre.transform.pad_top as f32;
    let pre_w = w0.bbox_px.w * pre.transform.scale_x;
    let pre_h = w0.bbox_px.h * pre.transform.scale_y;
    let (fx, fy, fw, fh) = pre
        .transform
        .map_box_to_frame_px(pre_x, pre_y, pre_w, pre_h);
    assert!((fx - w0.bbox_px.x).abs() < 0.5);
    assert!((fy - w0.bbox_px.y).abs() < 0.5);
    assert!((fw - w0.bbox_px.w).abs() < 0.5);
    assert!((fh - w0.bbox_px.h).abs() < 0.5);
}

#[test]
fn pixel_retro_dialogue_selects_integer_nearest_neighbor_and_preserves_crisp_edges() {
    let (frame, manifest) = load_fixture_frame_and_manifest("pixel_retro_dialogue", 11, 600);
    let roi = ScreenRectPx::new(
        manifest.roi_px.x,
        manifest.roi_px.y,
        manifest.roi_px.w,
        manifest.roi_px.h,
    );

    // Auto profile detects 2x nearest-neighbor pixel blocks on pixel_retro_dialogue.png.
    let cfg = PreprocessConfig {
        estimated_text_height_px: Some(14),
        ..Default::default()
    };
    let pre = preprocess_track_a(&frame, Some(roi), &cfg).expect("pixel preprocess should work");

    assert!(looks_like_pixel_art(
        &lexigame_ocr::bgra_frame_to_rgb(&frame, Some(roi))
            .unwrap()
            .0
    ));
    assert_eq!(pre.meta.scale_mode, AppliedScaleMode::IntegerNearest);
    assert_eq!(pre.meta.integer_scale_factor, 2);
    assert_eq!(pre.rgb.width(), roi.w * 2 + 40);
    assert_eq!(pre.rgb.height(), roi.h * 2 + 40);
}

#[test]
fn conditional_lab_clahe_and_track_b_rescue_paths() {
    // Low-contrast slate HUD crop: background [60, 65, 70], text [92, 97, 102] -> delta_L ~ 32 < 85.
    let mut low_rgb = RgbImage::from_pixel(160, 64, Rgb([60, 65, 70]));
    for y in 20..44 {
        for x in 20..140 {
            if (x / 6) % 2 == 0 {
                low_rgb.put_pixel(x, y, Rgb([92, 97, 102]));
            }
        }
    }
    let frame = dynamic_image_to_capture_frame(
        &DynamicImage::ImageRgb8(low_rgb.clone()),
        12,
        700,
        SourceMode::SubtitleWatch,
    );
    let pre = preprocess_track_a(&frame, None, &PreprocessConfig::default()).unwrap();
    assert!(pre.meta.delta_luma_p95_p05 < 85.0);
    assert!(pre.meta.clahe_applied);

    let spread_before = measure_luma_spread_p95_p05(&low_rgb);
    let clahe_out = apply_lab_clahe(&low_rgb, 2.0, (8, 8));
    let spread_after = measure_luma_spread_p95_p05(&clahe_out);
    assert!(
        spread_after > spread_before + 20.0,
        "expected CLAHE to expand luminance spread: before={spread_before}, after={spread_after}"
    );

    // Colored neon HUD tooltip rescue test (cyan/amber text on dark box).
    let (neon_frame, neon_manifest) = load_fixture_frame_and_manifest("neon_hud_tooltip", 13, 800);
    let roi = ScreenRectPx::new(
        neon_manifest.roi_px.x,
        neon_manifest.roi_px.y,
        neon_manifest.roi_px.w,
        neon_manifest.roi_px.h,
    );
    let (neon_rgb, _) = lexigame_ocr::bgra_frame_to_rgb(&neon_frame, Some(roi)).unwrap();
    let max_luma = max_rgb_luma_image(&neon_rgb);
    let max_val = *max_luma.as_raw().iter().max().unwrap_or(&0);
    assert!(max_val > 230);

    let rescue = preprocess_rescue_variants(&neon_rgb);
    assert!(rescue.inverted_for_tesseract);
    assert!(*rescue.white_top_hat.as_raw().iter().max().unwrap_or(&0) > 150);
}

#[test]
fn typewriter_sequence_sobel_dhash_debounce_and_text_dedup() {
    let (mut f1, m1) = load_fixture_frame_and_manifest("typewriter_seq_01", 101, 1000);
    let (mut f2, _m2) = load_fixture_frame_and_manifest("typewriter_seq_02", 102, 1180);
    let (mut f3, _m3) = load_fixture_frame_and_manifest("typewriter_seq_03", 103, 1360);

    let roi = ScreenRectPx::new(m1.roi_px.x, m1.roi_px.y, m1.roi_px.w, m1.roi_px.h);
    let sig1 = compute_roi_stroke_signature(&f1, Some(roi), 320, 35).unwrap();
    let sig2 = compute_roi_stroke_signature(&f2, Some(roi), 320, 35).unwrap();
    let sig3 = compute_roi_stroke_signature(&f3, Some(roi), 320, 35).unwrap();

    assert!(sig2.delta_edge(&sig1, 20.0) > 0.018);
    assert!(sig3.delta_edge(&sig2, 20.0) > 0.018);
    assert_eq!(sig3.delta_edge(&sig3, 20.0), 0.0);
    assert_eq!(sig3.dhash_hamming(&sig3), 0);

    let mut watcher = SubtitleWatchEngine::from_preset(WatchPreset::StandardRpg);
    assert_eq!(watcher.config().debounce_ms, 250);
    assert_eq!(watcher.config().max_wait_ms, 1100);

    let out1 = watcher.process_frame(&f1, Some(roi)).unwrap();
    assert_eq!(out1.state, WatchState::Unstable);
    assert!(!out1.should_run_ocr);

    let out2 = watcher.process_frame(&f2, Some(roi)).unwrap();
    assert_eq!(out2.state, WatchState::Unstable);
    assert!(!out2.should_run_ocr);

    let out3 = watcher.process_frame(&f3, Some(roi)).unwrap();
    assert_eq!(out3.state, WatchState::Unstable);
    assert!(!out3.should_run_ocr);

    // Stabilizing ticks after final typewriter frame: 1460 -> Stabilizing, 1720 (+260 ms >= 250) -> Commit!
    f3.timestamp_ms = 1460;
    let out4 = watcher.process_frame(&f3, Some(roi)).unwrap();
    assert_eq!(out4.state, WatchState::Stabilizing);
    assert!(!out4.should_run_ocr);

    f3.timestamp_ms = 1580;
    let out5 = watcher.process_frame(&f3, Some(roi)).unwrap();
    assert_eq!(out5.state, WatchState::Stabilizing);
    assert!(!out5.should_run_ocr);

    f3.timestamp_ms = 1720;
    let out6 = watcher.process_frame(&f3, Some(roi)).unwrap();
    assert_eq!(out6.state, WatchState::Commit);
    assert!(out6.should_run_ocr);
    assert_eq!(out6.commit_reason, Some(CommitReason::Debounced));

    // DRM black frame in watch loop never commits OCR.
    let (drm_frame, _) = load_fixture_frame_and_manifest("drm_black_frame", 104, 1800);
    let out_drm = watcher.process_frame(&drm_frame, None).unwrap();
    assert!(out_drm.drm_or_empty);
    assert!(!out_drm.should_run_ocr);

    // Post-OCR TextDeduplicator + SubtitleStreamBuffer collapses typewriter_seq_01..03 into 1 entry.
    let mut fixture_engine =
        FixtureOcrEngine::from_fixtures_dir(&fixtures_dir()).expect("fixtures dir should load");
    fixture_engine
        .bind_frame_id(101, "typewriter_seq_01")
        .unwrap();
    fixture_engine
        .bind_frame_id(102, "typewriter_seq_02")
        .unwrap();
    fixture_engine
        .bind_frame_id(103, "typewriter_seq_03")
        .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    f1.timestamp_ms = 1000;
    f2.timestamp_ms = 1180;
    f3.timestamp_ms = 1360;
    let s1 = rt
        .block_on(fixture_engine.recognize(&f1, FontProfile::Auto))
        .unwrap();
    let s2 = rt
        .block_on(fixture_engine.recognize(&f2, FontProfile::Auto))
        .unwrap();
    let s3 = rt
        .block_on(fixture_engine.recognize(&f3, FontProfile::Auto))
        .unwrap();

    let mut stream_buf = SubtitleStreamBuffer::new(50, Default::default());
    assert!(matches!(
        stream_buf.push(s1.clone()),
        DedupDecision::EmitNew(_)
    ));
    assert!(matches!(
        stream_buf.push(s2.clone()),
        DedupDecision::PrefixMergeInPlace(ref merged) if merged.is_stream_update && merged.replaces_snapshot_id == Some(s1.snapshot_id)
    ));
    assert!(matches!(
        stream_buf.push(s3.clone()),
        DedupDecision::PrefixMergeInPlace(ref merged) if merged.is_stream_update && merged.replaces_snapshot_id == Some(s2.snapshot_id)
    ));

    // Near-duplicate OCR flicker within 2.5s should suppress cleanly.
    let mut flicker = s3.clone();
    flicker.snapshot_id = uuid::Uuid::new_v4();
    flicker.timestamp_ms = 1600;
    flicker.sentences[0].text = "The ancient dragon awakens from its slumber".to_owned();
    assert!(matches!(
        stream_buf.push(flicker),
        DedupDecision::SuppressDuplicate { .. }
    ));

    assert_eq!(stream_buf.entries().len(), 1);
    assert_eq!(
        stream_buf.latest().unwrap().sentences[0].text,
        "The ancient dragon awakens from its slumber."
    );
}

#[test]
fn subtitle_watch_max_wait_anti_starvation_guard_fires_at_1100ms() {
    let mut watcher = SubtitleWatchEngine::new(WatchConfig::default());
    let mut t = 1000_u64;
    let mut committed = false;

    for step in 0..7 {
        let mut rgb = RgbImage::from_pixel(320, 64, Rgb([15, 15, 20]));
        // Draw progressively wider bright bars so every tick produces > 0.018 delta_edge.
        let bar_end = (40 + step * 35).min(300);
        for y in 20..44 {
            for x in 20..bar_end {
                if x % 4 < 2 {
                    rgb.put_pixel(x, y, Rgb([240, 240, 240]));
                }
            }
        }
        let frame = dynamic_image_to_capture_frame(
            &DynamicImage::ImageRgb8(rgb),
            step as u64 + 1,
            t,
            SourceMode::SubtitleWatch,
        );
        let out = watcher.process_frame(&frame, None).unwrap();
        if t - 1000 >= 1100 {
            assert_eq!(out.state, WatchState::Commit);
            assert!(out.should_run_ocr);
            assert_eq!(
                out.commit_reason,
                Some(CommitReason::MaxWaitStarvationGuard)
            );
            committed = true;
            break;
        } else {
            assert!(!out.should_run_ocr);
        }
        t += 200; // 1000, 1200, 1400, 1600, 1800, 2000, 2200
    }
    assert!(committed);

    // Also test TextDeduplicator standalone confidence upgrade.
    let mut dedup = TextDeduplicator::with_default_config();
    let mut a = build_ocr_snapshot(
        1,
        100,
        SourceMode::SubtitleWatch,
        OcrEngineKind::OnnxPpOcrV5,
        10,
        OcrDimensions { w: 400, h: 100 },
        &[RawWordDetection {
            raw_text: "Hold!".to_owned(),
            confidence: 0.70,
            bbox_px: (10.0, 10.0, 50.0, 20.0),
        }],
        &LayoutConfig::default(),
    );
    assert!(matches!(
        dedup.evaluate(a.clone()),
        DedupDecision::EmitNew(_)
    ));
    a.snapshot_id = uuid::Uuid::new_v4();
    a.timestamp_ms = 500;
    a.mean_confidence = 0.95;
    assert!(matches!(
        dedup.evaluate(a),
        DedupDecision::UpgradeConfidenceInPlace(u) if u.is_stream_update
    ));
}

#[test]
fn dbnet_probability_map_extraction_and_unclipping() {
    let mut prob = Array4::<f32>::zeros((1, 1, 128, 256));
    // Line 1: y in 20..36, x in 30..200 (prob 0.92)
    for y in 20..36 {
        for x in 30..200 {
            prob[[0, 0, y, x]] = 0.92;
        }
    }
    // Line 2: y in 70..88, x in 30..160 (prob 0.88)
    for y in 70..88 {
        for x in 30..160 {
            prob[[0, 0, y, x]] = 0.88;
        }
    }
    // Low-confidence noise blob (prob 0.25 < thresh 0.30) + tiny 1px speck.
    for y in 105..118 {
        for x in 40..90 {
            prob[[0, 0, y, x]] = 0.25;
        }
    }
    prob[[0, 0, 5, 5]] = 0.95;

    let boxes = extract_dbnet_boxes(prob.view().into_dyn(), 512, 256, &DbNetConfig::default());
    assert_eq!(
        boxes.len(),
        2,
        "expected 2 unclipped line boxes, got {boxes:?}"
    );

    // Scaled back to 512x256 (2x): inner core line 1 was x=60..400, y=40..72.
    // Unclipping should expand both width and height outward cleanly.
    let b0 = &boxes[0];
    let b1 = &boxes[1];
    assert!(b0.axis_bbox.1 < 40.0 && b0.axis_bbox.1 + b0.axis_bbox.3 > 72.0);
    assert!(b0.axis_bbox.0 < 60.0 && b0.axis_bbox.0 + b0.axis_bbox.2 > 400.0);
    assert!(b1.axis_bbox.1 > b0.axis_bbox.1);
    assert!(b0.score > 0.80);
}

#[test]
fn svtr_ctc_decoding_word_boxes_and_sobel_whitespace_projection() {
    let dict = CharacterDict::default_ascii_en();
    let num_classes = dict.len();
    let timesteps = 36_usize;
    let mut logits = Array2::<f32>::from_elem((timesteps, num_classes), -8.0_f32);

    // Blank default across all timesteps.
    for t in 0..timesteps {
        logits[[t, 0]] = 6.0;
    }

    // Encode "Parry grants" across specific timesteps.
    let seq: &[(usize, &str)] = &[
        (2, "P"),
        (3, "P"),
        (5, "a"),
        (7, "r"),
        (9, "r"), // needs blank between repeated 'r' -> t=8 is blank!
        (11, "y"),
        (14, " "),
        (17, "g"),
        (19, "r"),
        (21, "a"),
        (23, "n"),
        (25, "t"),
        (27, "s"),
    ];
    for &(t, ch) in seq {
        let idx = dict.index_of(ch).expect("ASCII char in dict");
        logits[[t, 0]] = -8.0;
        logits[[t, idx]] = 9.0;
    }

    let ctc = ctc_decode_with_word_boxes(logits.view(), &dict, 360.0);
    assert_eq!(ctc.text, "Parry grants");
    assert_eq!(ctc.words.len(), 2);
    assert_eq!(ctc.words[0].text, "Parry");
    assert_eq!(ctc.words[1].text, "grants");
    assert!(ctc.words[0].x_end_px < ctc.words[1].x_start_px);
    assert!(ctc.words[0].confidence > 0.95);

    // Test vertical Sobel whitespace projection word splitter on a 3-word synthetic line crop.
    let mut crop = RgbImage::from_pixel(300, 48, Rgb([10, 12, 16]));
    // Word 1: x in 15..85, Word 2: x in 115..195, Word 3: x in 225..285 (clear 30 px gaps).
    for &(x0, x1) in &[(15_u32, 85_u32), (115, 195), (225, 285)] {
        for x in (x0..x1).step_by(5) {
            for y in 12..36 {
                crop.put_pixel(x, y, Rgb([240, 240, 240]));
                crop.put_pixel(x + 1, y, Rgb([240, 240, 240]));
            }
        }
    }

    let split = split_words_by_sobel_projection(&crop, &["ancient", "dragon", "awakens"], 0.94);
    assert_eq!(split.len(), 3);
    assert!(split[0].x_end_px >= 82.0 && split[0].x_end_px <= 118.0);
    assert!(split[1].x_start_px >= 82.0 && split[1].x_end_px <= 228.0);
    assert!(split[2].x_start_px >= 192.0);
    assert!(split[0].x_end_px <= split[1].x_start_px);
    assert!(split[1].x_end_px <= split[2].x_start_px);

    // Verify decode_line_with_word_boxes triggers Sobel fallback when CTC lacks spaces in box map.
    let mut collapsed_logits = Array2::<f32>::from_elem((24, num_classes), -8.0_f32);
    for t in 0..24 {
        collapsed_logits[[t, 0]] = 6.0;
    }
    for (t, ch) in "one two".chars().enumerate() {
        let s = ch.to_string();
        if let Some(idx) = dict.index_of(&s) {
            // Put all chars tightly packed near x=0..10 px (total_w < 25% of crop_w) to force refinement.
            collapsed_logits[[t, 0]] = -8.0;
            collapsed_logits[[t, idx]] = 9.0;
        }
    }
    // Or squeeze into timesteps 0..3? Let's test `needs_projection_refinement` via packed logits:
    let mut packed_logits = Array2::<f32>::from_elem((100, num_classes), -8.0_f32);
    for t in 0..100 {
        packed_logits[[t, 0]] = 6.0;
    }
    for (t, ch) in "one two four".chars().enumerate() {
        let s = ch.to_string();
        if let Some(idx) = dict.index_of(&s) {
            packed_logits[[t, 0]] = -8.0;
            packed_logits[[t, idx]] = 9.0;
        }
    }
    let refined =
        decode_line_with_word_boxes(packed_logits.view(), &dict, &crop, &SvtrConfig::default());
    assert_eq!(refined.text, "one two four");
    assert!(refined.used_sobel_fallback);
    assert_eq!(refined.words.len(), 3);
}

#[test]
fn onnx_diagnostics_report_missing_runtime_and_models_gracefully() {
    let cfg = OnnxModelConfig {
        ort_lib_path: Some(PathBuf::from("/nonexistent/path/libonnxruntime.so")),
        models_dir: PathBuf::from("/nonexistent/models"),
        ..Default::default()
    };

    let diag = probe_onnx_runtime(&cfg);
    assert!(!diag.ready);
    assert!(!diag.missing_components.is_empty());
    assert!(diag.remediation_hint.contains("LEXIGAME_ORT_LIB"));

    let res = OnnxPpOcrEngine::from_config(cfg);
    assert!(matches!(res, Err(LexiGameError::Ocr(_))));
}

#[test]
fn xy_cut_multicolumn_dehyphenation_char_offsets_and_voronoi_selection() {
    // 1. Multi-column RPG stats (left) + lore (right) fed in scrambled order.
    let scrambled = vec![
        RawWordDetection {
            raw_text: "fire.".into(),
            confidence: 0.94,
            bbox_px: (490.0, 40.0, 50.0, 20.0),
        },
        RawWordDetection {
            raw_text: "+15".into(),
            confidence: 0.97,
            bbox_px: (110.0, 10.0, 40.0, 20.0),
        },
        RawWordDetection {
            raw_text: "Forged".into(),
            confidence: 0.95,
            bbox_px: (420.0, 10.0, 75.0, 20.0),
        },
        RawWordDetection {
            raw_text: "DEX".into(),
            confidence: 0.98,
            bbox_px: (40.0, 40.0, 50.0, 20.0),
        },
        RawWordDetection {
            raw_text: "ancient".into(),
            confidence: 0.95,
            bbox_px: (420.0, 40.0, 64.0, 20.0),
        },
        RawWordDetection {
            raw_text: "STR".into(),
            confidence: 0.99,
            bbox_px: (40.0, 10.0, 50.0, 20.0),
        },
        RawWordDetection {
            raw_text: "in".into(),
            confidence: 0.95,
            bbox_px: (502.0, 10.0, 24.0, 20.0),
        },
        RawWordDetection {
            raw_text: "+12".into(),
            confidence: 0.96,
            bbox_px: (110.0, 40.0, 40.0, 20.0),
        },
    ];

    let snap = build_ocr_snapshot(
        1,
        100,
        SourceMode::ScreenSnip,
        OcrEngineKind::OnnxPpOcrV5,
        12,
        OcrDimensions { w: 600, h: 100 },
        &scrambled,
        &LayoutConfig::default(),
    );

    let ordered_raw: Vec<&str> = snap.words.iter().map(|w| w.raw_text.as_str()).collect();
    assert_eq!(
        ordered_raw,
        vec!["STR", "+15", "DEX", "+12", "Forged", "in", "ancient", "fire."]
    );

    // Alt+Drag rectangular selection over right column only [x=0.65..0.95, y=0.0..0.8].
    let alt_req = select_rect_alt_drag(
        &snap,
        NormalizedRect::new(0.65, 0.0, 0.30, 0.80),
        "elden-ring",
    )
    .expect("Alt+Drag should select right column");
    assert_eq!(alt_req.selected_text, "Forged in ancient fire");
    assert_eq!(alt_req.selected_word_indices, vec![4, 5, 6, 7]);

    // 2. Soft-hyphenation de-hyphenation + UTF-8 char offset invariant.
    let hyphen_dets = vec![
        RawWordDetection {
            raw_text: "A".into(),
            confidence: 0.95,
            bbox_px: (20.0, 20.0, 20.0, 20.0),
        },
        RawWordDetection {
            raw_text: "for-".into(),
            confidence: 0.92,
            bbox_px: (50.0, 20.0, 45.0, 20.0),
        },
        RawWordDetection {
            raw_text: "midable,".into(),
            confidence: 0.93,
            bbox_px: (20.0, 46.0, 90.0, 20.0),
        },
        RawWordDetection {
            raw_text: "“ancient”".into(),
            confidence: 0.96,
            bbox_px: (120.0, 46.0, 80.0, 20.0),
        },
        RawWordDetection {
            raw_text: "foe!".into(),
            confidence: 0.97,
            bbox_px: (210.0, 46.0, 45.0, 20.0),
        },
    ];
    let h_snap = build_ocr_snapshot(
        2,
        200,
        SourceMode::SubtitleWatch,
        OcrEngineKind::OnnxPpOcrV5,
        8,
        OcrDimensions { w: 300, h: 100 },
        &hyphen_dets,
        &LayoutConfig::default(),
    );
    assert_eq!(h_snap.sentences.len(), 1);
    assert_eq!(h_snap.sentences[0].text, "A formidable, “ancient” foe!");
    assert!(h_snap.words[1].joined_from_hyphen);
    assert!(h_snap.words[2].joined_from_hyphen);
    assert_eq!(h_snap.words[1].clean_text, "formidable");
    assert_eq!(h_snap.words[2].clean_text, "formidable");
    for w in &h_snap.words {
        let s = &h_snap.sentences[w.sentence_id];
        assert_eq!(
            s.slice_char_span(w.char_start, w.char_end),
            Some(w.clean_text.as_str()),
            "char span mismatch for {:?}",
            w
        );
    }

    // 3. Verify neon_hud_tooltip layout alignment & Voronoi + select_span.
    let (neon_frame, neon_manifest) = load_fixture_frame_and_manifest("neon_hud_tooltip", 30, 300);
    let mut neon_dets: Vec<RawWordDetection> = neon_manifest
        .words
        .iter()
        .map(|w| RawWordDetection {
            raw_text: w.raw_text.clone(),
            confidence: 0.96,
            bbox_px: (w.bbox_px.x, w.bbox_px.y, w.bbox_px.w, w.bbox_px.h),
        })
        .collect();
    // Reverse order to prove XY-cut / line-sorting reconstructs exact reading order.
    neon_dets.reverse();

    let neon_snap = build_ocr_snapshot(
        neon_frame.frame_id,
        neon_frame.timestamp_ms,
        neon_frame.source_mode,
        OcrEngineKind::OnnxPpOcrV5,
        15,
        OcrDimensions {
            w: neon_frame.width,
            h: neon_frame.height,
        },
        &neon_dets,
        &LayoutConfig::default(),
    );

    assert_eq!(neon_snap.sentences.len(), neon_manifest.sentences.len());
    for (got, expected) in neon_snap
        .sentences
        .iter()
        .zip(neon_manifest.sentences.iter())
    {
        assert_eq!(got.sentence_id, expected.sentence_id);
        assert_eq!(got.text, expected.text);
        assert_eq!(got.word_range, expected.word_range);
    }
    assert_eq!(neon_snap.words.len(), neon_manifest.words.len());
    for (w, expected) in neon_snap.words.iter().zip(neon_manifest.words.iter()) {
        assert_eq!(w.reading_index, expected.reading_index);
        assert_eq!(w.line_index, expected.line_index);
        assert_eq!(w.sentence_id, expected.sentence_id);
        assert_eq!(w.clean_text, expected.clean_text);
        assert_eq!(w.char_start, expected.char_start);
        assert_eq!(w.char_end, expected.char_end);
        let s = &neon_snap.sentences[w.sentence_id];
        assert_eq!(
            s.slice_char_span(w.char_start, w.char_end),
            Some(w.clean_text.as_str())
        );
    }

    // Voronoi padded hit-test: tap 4 px above "Parry" (word 4, y=262).
    let hit = hit_test_word_voronoi(&neon_snap.words, 1280.0, 720.0, 360.0, 258.0, 5.0, 6.0);
    assert_eq!(hit, Some(4));

    // Tap right between "Parry" [346..403] and "grants" [408..476]: x=404 is closer to Parry!
    let hit_left = hit_test_word_voronoi(&neon_snap.words, 1280.0, 720.0, 404.0, 270.0, 5.0, 6.0);
    let hit_right = hit_test_word_voronoi(&neon_snap.words, 1280.0, 720.0, 407.0, 270.0, 5.0, 6.0);
    assert_eq!(hit_left, Some(4));
    assert_eq!(hit_right, Some(5));

    // Drag selection across words 10..4 (backwards) in dark_rpg_subtitle -> Phrase spanning lines 0..1.
    let (dark_frame, dark_manifest) = load_fixture_frame_and_manifest("dark_rpg_subtitle", 40, 400);
    let dark_dets: Vec<RawWordDetection> = dark_manifest
        .words
        .iter()
        .map(|w| RawWordDetection {
            raw_text: w.raw_text.clone(),
            confidence: 0.96,
            bbox_px: (w.bbox_px.x, w.bbox_px.y, w.bbox_px.w, w.bbox_px.h),
        })
        .collect();
    let dark_snap = build_ocr_snapshot(
        dark_frame.frame_id,
        dark_frame.timestamp_ms,
        dark_frame.source_mode,
        OcrEngineKind::OnnxPpOcrV5,
        10,
        OcrDimensions {
            w: dark_frame.width,
            h: dark_frame.height,
        },
        &dark_dets,
        &LayoutConfig::default(),
    );
    assert_eq!(dark_snap.sentences.len(), 2);
    assert_eq!(
        format!(
            "{} {}",
            dark_snap.sentences[0].text, dark_snap.sentences[1].text
        ),
        dark_manifest.text
    );

    let phrase_req = select_span(&dark_snap, 10, 7, "dark-souls").unwrap();
    assert_eq!(phrase_req.selection_mode, SelectionMode::Phrase);
    assert_eq!(phrase_req.selected_text, "aren't merely spoken; they're");
    assert_eq!(phrase_req.selected_word_indices, vec![7, 8, 9, 10]);

    let sent_req = select_span(&dark_snap, 14, 15, "dark-souls").unwrap();
    assert_eq!(sent_req.selection_mode, SelectionMode::Sentence);
    assert_eq!(sent_req.selected_text, "Don't falter");
}

#[test]
fn tesseract_tsv_parser_vlm_payload_and_hybrid_fallback() {
    let tsv = "\
level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
1\t1\t0\t0\t0\t0\t0\t0\t400\t120\t-1\t
5\t1\t1\t1\t1\t1\t40\t30\t80\t40\t93.5\tSlain
5\t1\t1\t1\t1\t2\t130\t30\t70\t40\t88.0\tknight.
";
    let transform = PreprocessTransform {
        crop_origin_x: 100,
        crop_origin_y: 500,
        source_roi_w: 200,
        source_roi_h: 60,
        full_frame_w: 1280,
        full_frame_h: 720,
        scale_x: 2.0,
        scale_y: 2.0,
        pad_left: 20,
        pad_top: 20,
        processed_w: 440,
        processed_h: 160,
    };
    let parsed = parse_tesseract_tsv(tsv, &transform).unwrap();
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].raw_text, "Slain");
    assert!((parsed[0].bbox_px.0 - 110.0).abs() < 0.1);
    assert!((parsed[0].bbox_px.1 - 505.0).abs() < 0.1);
    assert!((parsed[0].bbox_px.2 - 40.0).abs() < 0.1);
    assert!((parsed[0].confidence - 0.935).abs() < 0.01);

    // VLM payload & response parsing offline verification.
    let vlm = VlmOcrEngine::new(VlmConfig::default()).unwrap();
    let (dark_frame, _) = load_fixture_frame_and_manifest("dark_rpg_subtitle", 50, 500);
    let b64 = VlmOcrEngine::encode_frame_png_base64(&dark_frame).unwrap();
    assert!(!b64.is_empty());
    let req_json = vlm.build_request_payload(&b64);
    assert_eq!(req_json["model"], "qwen2.5-vl:3b");

    let openai_resp = r#"{"choices":[{"message":{"content":"```json\n{\"lines\":[\"Thou art tarnished.\",\"Seek grace.\"]}\n```"}}]}"#;
    let extracted =
        extract_vlm_text_from_response(openai_resp, VlmProviderKind::OpenAiCompatible).unwrap();
    let vlm_snap =
        parse_vlm_content_to_snapshot(&extracted, &dark_frame, 420, &LayoutConfig::default());
    assert_eq!(vlm_snap.engine, OcrEngineKind::VlmFallback);
    assert_eq!(vlm_snap.sentences.len(), 2);
    assert_eq!(vlm_snap.sentences[0].text, "Thou art tarnished.");
    assert_eq!(vlm_snap.sentences[1].text, "Seek grace.");

    // HybridOcrEngine fallback from low-confidence primary to Tier 2 verifier.
    let weak_primary = Arc::new(
        MockOcrEngine::new(OcrEngineKind::OnnxPpOcrV5).with_default_detections(vec![
            RawWordDetection {
                raw_text: "???".into(),
                confidence: 0.40,
                bbox_px: (20.0, 20.0, 40.0, 20.0),
            },
        ]),
    );
    let strong_fallback = Arc::new(
        MockOcrEngine::new(OcrEngineKind::Tesseract5).with_default_detections(vec![
            RawWordDetection {
                raw_text: "Victory!".into(),
                confidence: 0.95,
                bbox_px: (20.0, 20.0, 80.0, 20.0),
            },
        ]),
    );
    let hybrid = HybridOcrEngine::new(None, Some(weak_primary), Some(strong_fallback), None);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    hybrid.warm_up().unwrap();
    let hybrid_snap = rt
        .block_on(hybrid.recognize(&dark_frame, FontProfile::Auto))
        .unwrap();
    assert_eq!(hybrid_snap.engine, OcrEngineKind::Tesseract5);
    assert_eq!(hybrid_snap.sentences[0].text, "Victory!");
}
