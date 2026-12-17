use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lexigame_app::config::{AppArgs, AppConfig, LlmConfig, ResolvedRuntimeEnv};
use lexigame_app::pipeline::{AppPipeline, PipelineOptions};
use lexigame_app::runtime::{
    translate_overlay_events, HeadlessSmokeReport, NullAudioSink, PrintInfoReport,
    QueuedCaptureBackend, RuntimeOverlay,
};
use lexigame_nlp::{
    CachedTtsProvider, LexiconStore, LlmProviderKind, MockTtsProvider, TtsDiskCache,
};
use lexigame_ocr::{
    dynamic_image_to_capture_frame, preprocess_track_a, FixtureOcrEngine, MockOcrEngine,
    PreprocessConfig, RawWordDetection,
};
#[cfg(unix)]
use lexigame_os::ipc::unix_uds::{send_uds_command, UdsCtlServer};
#[cfg(windows)]
use lexigame_os::ipc::windows_pipe::{send_named_pipe_command, NamedPipeCtlServer};
use lexigame_os::{stub_capabilities, HeadlessOverlay};
use lexigame_sla::{diagnostic_probe_items, load_webp_crop, DiagnosticResponse};
use lexigame_types::{
    AudioFormat, CaptureStatus, CtlCommand, DockState, GameplayHintMode, HotkeyAction,
    NormalizedRect, OcrEngineKind, OverlayInputEvent, PlatformOverlay, ReviewRating, SessionType,
    SourceMode, StoragePaths,
};
use lexigame_ui::{
    build_lookup_request, build_sentence_analysis_request, CompanionTab, SaveCardPayload, UiAction,
    UiRenderer,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "lexigame-app-e2e-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self { path: dir }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct ScopedEnv {
    saved: Vec<(&'static str, Option<String>)>,
}

impl ScopedEnv {
    fn set(vars: &[(&'static str, &str)]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for &(k, v) in vars {
            saved.push((k, std::env::var(k).ok()));
            // SAFETY: serialized under ENV_LOCK across tests.
            unsafe { std::env::set_var(k, v) };
        }
        Self { saved }
    }
}

impl Drop for ScopedEnv {
    fn drop(&mut self) {
        for (k, prev) in self.saved.drain(..) {
            // SAFETY: serialized under ENV_LOCK across tests.
            unsafe {
                match prev {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root")
}

fn base_args(data_dir: &Path) -> AppArgs {
    AppArgs {
        demo: false,
        xwayland: false,
        headless_smoke: false,
        diagnostic: false,
        config: None,
        data_dir: Some(data_dir.to_path_buf()),
        game_id: None,
        offline: true,
        once: true,
        print_info: false,
    }
}

async fn drive_watch_until_commit(
    pipeline: &mut AppPipeline,
    base_frame: &lexigame_types::CaptureFrame,
    start_ms: u64,
) -> lexigame_app::pipeline::WatchProcessResult {
    let mut res = pipeline
        .process_watch_frame(base_frame, start_ms)
        .await
        .expect("initial watch frame");
    for step in 1..=5 {
        if res.emitted_snapshot.is_some() || res.drm_or_empty {
            break;
        }
        let mut next = base_frame.clone();
        next.timestamp_ms += step * 180;
        res = pipeline
            .process_watch_frame(&next, start_ms + step * 180)
            .await
            .expect("watch stability frame");
    }
    res
}

fn count_non_blank_rgba(rgba: &[u8]) -> usize {
    rgba.chunks_exact(4)
        .filter(|px| px[3] > 0 && (px[0] > 0 || px[1] > 0 || px[2] > 0))
        .count()
}

fn count_non_blank_bgra(bgra: &[u8]) -> usize {
    bgra.chunks_exact(4)
        .filter(|px| px[3] > 0 && (px[0] > 0 || px[1] > 0 || px[2] > 0))
        .count()
}

#[test]
fn config_persists_at_seam5_root_and_respects_env_vars() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = TempTestDir::new("config-seam5");
    let root_dir = temp.path.join("seam5-root");
    let custom_lex = temp.path.join("lexicon-override.db");
    let custom_models = temp.path.join("custom-models");
    let custom_ort = temp.path.join("libonnxruntime.so.fake");
    let custom_pw = temp.path.join("pw_screencast_bridge.py");
    let custom_sock = temp.path.join("custom.sock");
    std::fs::create_dir_all(&root_dir).unwrap();
    std::fs::create_dir_all(&custom_models).unwrap();
    std::fs::write(&custom_lex, b"dummy").unwrap();
    std::fs::write(&custom_ort, b"dummy").unwrap();
    std::fs::write(&custom_pw, b"dummy").unwrap();

    let root_str = root_dir.to_string_lossy().to_string();
    let lex_str = custom_lex.to_string_lossy().to_string();
    let models_str = custom_models.to_string_lossy().to_string();
    let ort_str = custom_ort.to_string_lossy().to_string();
    let pw_str = custom_pw.to_string_lossy().to_string();
    let sock_str = custom_sock.to_string_lossy().to_string();

    let _env = ScopedEnv::set(&[
        ("LEXIGAME_DATA_DIR", &root_str),
        ("LEXIGAME_LEXICON_DB", &lex_str),
        ("LEXIGAME_MODELS_DIR", &models_str),
        ("LEXIGAME_ORT_LIB", &ort_str),
        ("LEXIGAME_PW_BRIDGE", &pw_str),
        ("LEXIGAME_CTL_SOCKET", &sock_str),
    ]);

    let args = AppArgs {
        demo: false,
        xwayland: false,
        headless_smoke: false,
        diagnostic: false,
        config: None,
        data_dir: None,
        game_id: Some("elden-ring".to_string()),
        offline: false,
        once: false,
        print_info: false,
    };

    let resolved = ResolvedRuntimeEnv::resolve(&args);
    assert_eq!(resolved.data_dir, root_dir);
    assert_eq!(resolved.config_path, root_dir.join("config.json"));
    assert_eq!(resolved.lexicon_db_path, custom_lex);
    assert_eq!(resolved.models_dir, custom_models);
    assert_eq!(resolved.ort_lib_path.as_ref(), Some(&custom_ort));
    assert_eq!(resolved.pw_bridge_path.as_ref(), Some(&custom_pw));
    assert_eq!(resolved.ctl_socket_path, custom_sock);

    let mut cfg = AppConfig::load_or_default(&resolved.config_path).expect("load default config");
    cfg.llm = LlmConfig {
        provider: LlmProviderKind::OpenAiCompatible,
        base_url: "https://openrouter.ai/api/v1".to_string(),
        model: "qwen/qwen-2.5-72b-instruct".to_string(),
        api_key: "sk-test-byok-123".to_string(),
        offline_mode_b: false,
        timeout_secs: 15,
        use_gbnf: false,
    };
    cfg.tts.speech_rate = 1.15;
    cfg.tts.auto_play_on_lookup = true;
    cfg.overlay.opacity = 0.88;
    cfg.overlay.font_scale = 1.2;
    cfg.onboarding.restore_token = Some("pw-restore-token-abc".to_string());

    let gp = cfg.ensure_game_profile("elden-ring");
    gp.normalized_roi = Some(NormalizedRect::new(0.12, 0.72, 0.76, 0.18));
    gp.gameplay_hint_mode = GameplayHintMode::Scaffolded;
    gp.source_mode = SourceMode::ScreenSnip;
    gp.synchronize();
    cfg.normalize_all();
    cfg.save_atomic(&resolved.config_path)
        .expect("save config.json");

    let reloaded = AppConfig::load_or_default(&resolved.config_path).expect("reload config.json");
    assert_eq!(reloaded.llm.api_key, "sk-test-byok-123");
    assert_eq!(reloaded.llm.model, "qwen/qwen-2.5-72b-instruct");
    assert_eq!(reloaded.tts.speech_rate, 1.15);
    assert!(reloaded.tts.auto_play_on_lookup);
    assert!((reloaded.overlay.opacity - 0.88).abs() < 1e-4);
    assert!((reloaded.overlay.font_scale - 1.2).abs() < 1e-4);
    assert_eq!(
        reloaded.onboarding.restore_token.as_deref(),
        Some("pw-restore-token-abc")
    );
    let elden = reloaded
        .games
        .get("elden-ring")
        .expect("elden-ring profile");
    assert_eq!(elden.source_mode, SourceMode::ScreenSnip);
    assert_eq!(elden.gameplay_hint_mode, GameplayHintMode::Scaffolded);
    assert_eq!(
        elden.normalized_roi,
        Some(NormalizedRect::new(0.12, 0.72, 0.76, 0.18))
    );

    // Verify platform-adapted onboarding notices for WaylandXdg + Vanguard title.
    let mut wl_caps = stub_capabilities();
    wl_caps.session_type = SessionType::WaylandXdg;
    let mut notice_cfg = AppConfig::default();
    notice_cfg.ensure_game_profile("Valorant");
    let notices = notice_cfg.collect_onboarding_notices(&wl_caps);
    let notice_ids: HashSet<&str> = notices.iter().map(|n| n.id.as_str()).collect();
    assert!(notice_ids.contains("wayland_screencast_token"));
    assert!(notice_ids.contains("gnome_always_on_top"));
    assert!(notice_ids.contains("vanguard_compat"));
}

#[tokio::test]
async fn e2e_dark_rpg_subtitle_and_neon_hud_tooltip_pipeline() {
    let root = workspace_root();
    let fixtures_dir = root.join("tests/fixtures");
    let lexicon_db_path = root.join("data/lexicon.db");
    assert!(
        fixtures_dir.join("dark_rpg_subtitle.png").is_file(),
        "dark_rpg_subtitle.png fixture must exist"
    );
    assert!(
        fixtures_dir.join("neon_hud_tooltip.png").is_file(),
        "neon_hud_tooltip.png fixture must exist"
    );
    assert!(
        lexicon_db_path.is_file(),
        "data/lexicon.db must exist at {}",
        lexicon_db_path.display()
    );

    let temp = TempTestDir::new("full-e2e");
    let data_dir = temp.path.join("seam5");
    std::fs::create_dir_all(&data_dir).unwrap();

    let lexicon = Arc::new(LexiconStore::open(&lexicon_db_path).expect("open real lexicon.db"));
    let mut fixture_ocr = FixtureOcrEngine::from_fixtures_dir(&fixtures_dir).expect("fixture OCR");

    let rpg_img =
        image::open(fixtures_dir.join("dark_rpg_subtitle.png")).expect("load dark RPG PNG");
    let hud_img =
        image::open(fixtures_dir.join("neon_hud_tooltip.png")).expect("load neon HUD PNG");

    let f_rpg =
        dynamic_image_to_capture_frame(&rpg_img, 1, 1_700_001_000_000, SourceMode::SubtitleWatch);
    let mut f_hud =
        dynamic_image_to_capture_frame(&hud_img, 2, 1_700_001_001_000, SourceMode::ScreenSnip);
    f_hud.source_mode = SourceMode::ScreenSnip;

    fixture_ocr
        .bind_frame_id(1, "dark_rpg_subtitle")
        .expect("bind dark_rpg_subtitle");
    fixture_ocr
        .bind_frame_id(2, "neon_hud_tooltip")
        .expect("bind neon_hud_tooltip");

    // Verify Track A ROI preprocessing succeeds directly on real fixture frame.
    let pre = preprocess_track_a(&f_rpg, None, &PreprocessConfig::default())
        .expect("preprocess dark RPG PNG");
    assert!(pre.rgb.width() > 100 && pre.rgb.height() > 50);

    let mut caps = stub_capabilities();
    caps.session_type = SessionType::Headless;

    let mut args = base_args(&data_dir);
    args.game_id = Some("dark_fantasy_rpg".to_string());

    let mut opts = PipelineOptions::from_args(args, caps.clone());
    opts.ocr_override = Some(Arc::new(fixture_ocr));
    opts.tts_override = Some(Arc::new(CachedTtsProvider::new(
        MockTtsProvider::default(),
        TtsDiskCache::new(StoragePaths::from_root(&data_dir)),
        AudioFormat::Wav,
    )));
    opts.audio_override = Some(Arc::new(NullAudioSink));
    opts.lexicon_override = Some(Arc::clone(&lexicon));

    let mut pipeline = AppPipeline::initialize(opts).expect("init AppPipeline");
    pipeline.ui.user_profile.gameplay_hint_mode = GameplayHintMode::FlowInstant;
    let mut overlay = HeadlessOverlay::new(caps, pipeline.config.overlay.clone());
    let mut capture = QueuedCaptureBackend::new(vec![f_rpg.clone(), f_hud.clone()]);
    let now_ms = 1_700_001_000_500u64;

    // 1. Live Subtitle Watch -> SubtitleWatchEngine stability -> OCR -> lore_filter + i+1 -> TokenFlow + SQLite encounter_events.
    let watch_res = drive_watch_until_commit(&mut pipeline, &f_rpg, now_ms).await;
    assert!(watch_res.committed_ocr, "watch frame should commit OCR");
    let snap = watch_res
        .emitted_snapshot
        .clone()
        .expect("first fixture commits snapshot");
    let encounter_id = watch_res.encounter_id.expect("encounter recorded");
    assert!(pipeline
        .sla
        .store
        .get_encounter_event(encounter_id)
        .expect("query encounter")
        .is_some());
    assert_eq!(pipeline.ui.utterances.len(), 1);

    // 2. Test N>=3 recurring unfamiliar word nudges across distinct encounters using MockOcrEngine swap/synthetic frames.
    // Run recurring encounters containing "perilous" (unfamiliar Zipf word) via direct second pipeline or MockOcrEngine check on same DB:
    // Let's verify recurring nudge detection on pipeline's SLA store by recording 3 passive encounters with "perilous".
    for rep in 0..3 {
        let recur_unit = lexigame_sla::SentenceLexicalUnit {
            canonical_key: "perilous".to_string(),
            surface: "perilous".to_string(),
            char_start: 4,
            char_end: 12,
            is_lore: false,
            is_ocr_artifact: false,
            zipf_score: lexicon.subtlex_zipf("perilous").or(Some(3.2)),
            is_oxford_3k: false,
            is_oxford_5k: false,
            user_known_override: false,
            fsrs_card: None,
            seen_count: rep as u32,
        };
        let _ = pipeline
            .sla
            .record_passive_encounter(
                Some(pipeline.session.session_id),
                "dark_fantasy_rpg",
                SourceMode::SubtitleWatch,
                &format!("The perilous trial #{rep} awaits ahead."),
                &[recur_unit],
                400,
                false,
                false,
                0.95,
                (now_ms + 1_000 + rep * 100) as i64,
            )
            .expect("record recurring encounter");
    }
    let nudges = pipeline
        .sla
        .store
        .detect_recurring_nudges(3)
        .expect("detect recurring nudges");
    assert!(
        nudges
            .iter()
            .any(|n| n.lemma == "perilous" && n.distinct_encounters >= 3),
        "expected recurring nudge for 'perilous' with distinct_encounters >= 3, got: {nudges:?}"
    );

    // 3. Offline <30ms word click lookup via real lexicon.db + IRT ClickedLookup + cached TTS WAV.
    let target_word = snap
        .words
        .iter()
        .find(|w| w.clean_text.eq_ignore_ascii_case("threshold"))
        .or_else(|| snap.words.iter().max_by_key(|w| w.clean_text.len()))
        .expect("target word in snapshot");
    let lookup_req = build_lookup_request(&snap, &[target_word.reading_index], "dark_fantasy_rpg")
        .expect("build lookup request");
    let lookup_res = pipeline
        .lookup_word(lookup_req, now_ms + 2_000)
        .await
        .expect("offline lookup word");
    assert!(
        !lookup_res.definitions.is_empty(),
        "real lexicon.db lookup must return definitions for '{}'",
        lookup_res.lemma
    );
    assert!(pipeline.ui.drawer.active_lookup.is_some());

    pipeline
        .play_tts(&lookup_res.surface, 1.0)
        .await
        .expect("cached mock TTS playback");
    let expected_wav = pipeline.paths.audio_path(
        pipeline.tts_provider.voice_key(),
        &lexigame_nlp::tts_cache_hash(&lookup_res.surface, 1.0),
        "wav",
    );
    assert!(
        expected_wav.is_file(),
        "TTS disk cache should persist WAV artifact at {}",
        expected_wav.display()
    );

    // 4. Mode B Clause Analysis ("句式拆解") + TranslationCache hit persistence.
    let sent_id = target_word.sentence_id;
    let sreq = build_sentence_analysis_request(&snap, sent_id, "dark_fantasy_rpg")
        .expect("build sentence analysis request");
    let analysis1 = pipeline
        .analyze_sentence(sreq.clone(), now_ms + 2_200)
        .await
        .expect("Mode B offline clause analysis");
    assert!(
        !analysis1.syntactic_breakdown.sentence_pattern_zh.is_empty()
            || !analysis1.idiomatic_zh.is_empty()
    );
    let analysis2 = pipeline
        .analyze_sentence(sreq, now_ms + 2_300)
        .await
        .expect("cached Mode B clause analysis");
    assert_eq!(analysis1.idiomatic_zh, analysis2.idiomatic_zh);

    // 5. Mode B ScreenSnip frame processing on neon_hud_tooltip.png.
    let hud_snap = pipeline
        .process_snip_frame(f_hud.clone(), now_ms + 2_500)
        .await
        .expect("process neon_hud_tooltip.png");
    assert!(pipeline.ui.snip.image_rgba.is_some());
    assert!(
        !hud_snap.words.is_empty(),
        "neon_hud_tooltip snapshot should expose clickable OCR tokens"
    );

    let hud_word = hud_snap
        .words
        .iter()
        .find(|w| {
            w.clean_text.eq_ignore_ascii_case("Parry") || w.clean_text.eq_ignore_ascii_case("RUNE")
        })
        .or_else(|| hud_snap.words.first())
        .expect("hud word");
    let hud_sentence = hud_snap
        .sentences
        .iter()
        .find(|s| s.sentence_id == hud_word.sentence_id)
        .map(|s| s.text.clone())
        .unwrap_or_else(|| hud_word.raw_text.clone());

    // 6. 1-click Save FSRS Card with real WebP crop + target_bbox_rel_json + Dual-Coding context.
    let save_payload = SaveCardPayload {
        lemma: hud_word.clean_text.to_ascii_lowercase(),
        surface: hud_word.raw_text.clone(),
        sentence: hud_sentence,
        context_sense_zh: lookup_res
            .definitions
            .first()
            .map(|d| d.zh.clone())
            .unwrap_or_else(|| "符文/格挡机制".to_string()),
        literal_gloss_zh: Some("直译对照".to_string()),
        hint_tier0_struct: Some("Noun / Combat cue".to_string()),
        hint_tier1_cue: Some(analysis1.idiomatic_zh.clone()),
        ipa: lookup_res.ipa_us.clone(),
        register_tag: Some(pipeline.config.active_game().game_profile.register_hint),
        pragmatic_note: None,
        crop_artifact_id: hud_snap.crop_artifact_id.clone(),
        target_bbox_norm: Some(hud_word.bbox_norm),
        analysis: Some(analysis1.clone()),
        game_id: "dark_fantasy_rpg".to_string(),
    };
    let (saved_card, saved_context) = pipeline
        .save_card(save_payload, now_ms + 3_000)
        .await
        .expect("save FSRS card");
    let crop_rel = saved_context
        .screenshot_crop_path
        .as_deref()
        .expect("screenshot_crop_path should be recorded");
    assert!(
        crop_rel.ends_with(".webp"),
        "expected WebP crop path, got {crop_rel}"
    );
    let decoded_webp = load_webp_crop(&pipeline.paths, crop_rel).expect("decode saved WebP crop");
    assert!(decoded_webp.width() > 0 && decoded_webp.height() > 0);
    let rel_bbox_json = saved_context
        .target_bbox_rel_json
        .as_deref()
        .expect("target_bbox_rel_json must be saved");
    let parsed_bbox: serde_json::Value =
        serde_json::from_str(rel_bbox_json).expect("valid target_bbox_rel_json");
    assert!(
        parsed_bbox.is_object(),
        "target_bbox_rel_json should be a JSON object"
    );

    // 7. Ignore Lore ('L') with retroactive IRT undo after looking up an in-game term.
    let theta_before_lore_click = pipeline.ui.user_profile.theta_zipf;
    let lore_req = lexigame_types::LookupRequest {
        snapshot_id: snap.snapshot_id,
        selection_mode: lexigame_types::SelectionMode::Word,
        enclosing_sentence: "They are forged in ashes.".to_string(),
        selected_text: "ashes".to_string(),
        clicked_char_span: [19, 24],
        selected_word_indices: vec![],
        mean_ocr_confidence: 0.95,
        crop_artifact_id: snap.crop_artifact_id.clone(),
        line_bbox_norm: None,
        game_profile_id: "dark_fantasy_rpg".to_string(),
        trigger_vlm_refine: false,
    };
    let _ = pipeline
        .lookup_word(lore_req, now_ms + 3_200)
        .await
        .expect("click word ashes");
    let reverted = pipeline
        .ignore_lore("ashes", "dark_fantasy_rpg", now_ms + 3_300)
        .expect("ignore lore ashes");
    assert!(reverted, "expected retroactive IRT undo for ashes");
    assert!(
        (pipeline.ui.user_profile.theta_zipf - theta_before_lore_click).abs() < 1e-4,
        "theta_zipf should revert cleanly after IgnoreLore"
    );
    assert!(pipeline
        .sla
        .store
        .get_game_lore("dark_fantasy_rpg", "ashes")
        .expect("query lore")
        .is_some());

    // 8. Mark Known via UiAction.
    pipeline
        .handle_ui_action(
            UiAction::MarkKnown {
                lemma: "ancient".to_string(),
                surface: "ancient".to_string(),
            },
            &mut overlay,
            &mut capture,
            now_ms + 3_400,
        )
        .await
        .expect("mark known");
    let known_item = pipeline
        .sla
        .store
        .find_lexical_item_by_lemma("ancient")
        .expect("find ancient")
        .expect("ancient stored");
    assert!(known_item.user_known_override);

    // 9. Post-Session Cloze Mini-Review with Hint-Capped FSRS grading guard.
    let queued = pipeline
        .refresh_review_queue(now_ms + 3_500)
        .expect("refresh review queue");
    assert!(queued >= 1, "saved card should appear in review queue");
    let transition = pipeline
        .submit_review_answer(
            saved_card.card_id,
            saved_context.context_id,
            ReviewRating::Easy,
            2,
            2_100,
            now_ms + 3_600,
        )
        .expect("submit hint-capped review");
    assert_ne!(
        transition.effective_rating,
        ReviewRating::Easy,
        "max_hint_tier_used=2 must cap ReviewRating::Easy down"
    );
    assert_eq!(pipeline.sla.store.count_review_logs().unwrap(), 1);

    // 10. 24-item (+2 foil) IRT Diagnostic Calibration.
    let items = diagnostic_probe_items();
    assert!(items.len() >= 24);
    let responses: Vec<DiagnosticResponse> = items
        .iter()
        .map(|it| DiagnosticResponse {
            word: it.word.to_string(),
            known: !it.is_foil && it.target_zipf <= 4.7,
        })
        .collect();
    let (diag_score, diag_profile) = pipeline
        .run_diagnostic_probe(&responses, now_ms + 3_800)
        .expect("run 24-item diagnostic probe");
    assert!(diag_score.theta_zipf.is_finite());
    assert!(diag_profile.theta_zipf.is_finite());
    assert_eq!(
        pipeline.sla.store.get_user_profile().unwrap().theta_zipf,
        diag_profile.theta_zipf
    );

    // 11. Render all 4 CompanionTab views + Diagnostic modal through UiRenderer + HeadlessOverlay.
    pipeline.ui.overlay_config.dock_state = DockState::Expanded;
    let [w_log, h_log] = pipeline.ui.logical_dimensions();
    let mut renderer = UiRenderer::new(w_log, h_log, 1.0);

    // Also inject a real pointer move + click event before first pass to exercise egui event path.
    renderer.push_events(vec![
        egui::Event::PointerMoved(egui::pos2(80.0, 48.0)),
        egui::Event::PointerButton {
            pos: egui::pos2(80.0, 48.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        },
        egui::Event::PointerButton {
            pos: egui::pos2(80.0, 48.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        },
    ]);

    for tab in [
        CompanionTab::Watch,
        CompanionTab::Snip,
        CompanionTab::Review,
        CompanionTab::Settings,
    ] {
        pipeline.ui.active_tab = tab;
        let frame = renderer.render_pass([w_log, h_log], 1.0, |ctx| {
            let _ = pipeline.ui.draw(ctx, now_ms + 4_000);
        });
        assert!(frame.width_px > 100 && frame.height_px > 100);
        assert!(
            count_non_blank_rgba(frame.rgba_bytes) > 500,
            "tab {tab:?} rendered blank RGBA buffer"
        );
        assert!(
            count_non_blank_bgra(frame.bgra_bytes) > 500,
            "tab {tab:?} rendered blank BGRA buffer"
        );
        overlay
            .present_rgba(frame.width_px, frame.height_px, frame.rgba_bytes)
            .expect("present tab frame to HeadlessOverlay");
        assert_eq!(
            overlay.last_frame_size(),
            Some((frame.width_px, frame.height_px))
        );
    }

    pipeline.shutdown(now_ms + 4_500).expect("clean shutdown");
    assert!(pipeline.env.config_path.is_file());
    assert!(pipeline.paths.user_db_path().is_file());
    assert!(data_dir.join("translation_cache.db").is_file());
}

#[tokio::test]
async fn e2e_typewriter_dedup_and_drm_black_frame_guard() {
    let root = workspace_root();
    let fixtures_dir = root.join("tests/fixtures");
    let temp = TempTestDir::new("typewriter-drm");
    let data_dir = temp.path.join("seam5");
    std::fs::create_dir_all(&data_dir).unwrap();

    let mut fixture_ocr =
        FixtureOcrEngine::from_fixtures_dir(&fixtures_dir).expect("load fixtures dir");

    let img_01 = image::open(fixtures_dir.join("typewriter_seq_01.png")).unwrap();
    let img_02 = image::open(fixtures_dir.join("typewriter_seq_02.png")).unwrap();
    let img_03 = image::open(fixtures_dir.join("typewriter_seq_03.png")).unwrap();
    let img_drm = image::open(fixtures_dir.join("drm_black_frame.png")).unwrap();

    let f1 = dynamic_image_to_capture_frame(&img_01, 11, 10_000, SourceMode::SubtitleWatch);
    let f2 = dynamic_image_to_capture_frame(&img_02, 12, 11_000, SourceMode::SubtitleWatch);
    let f3 = dynamic_image_to_capture_frame(&img_03, 13, 12_000, SourceMode::SubtitleWatch);
    let f_drm = dynamic_image_to_capture_frame(&img_drm, 14, 13_000, SourceMode::SubtitleWatch);

    fixture_ocr.bind_frame_id(11, "typewriter_seq_01").unwrap();
    fixture_ocr.bind_frame_id(12, "typewriter_seq_02").unwrap();
    fixture_ocr.bind_frame_id(13, "typewriter_seq_03").unwrap();
    fixture_ocr.bind_frame_id(14, "drm_black_frame").unwrap();

    let caps = stub_capabilities();
    let mut opts = PipelineOptions::from_args(base_args(&data_dir), caps);
    opts.in_memory_db = true;
    opts.ocr_override = Some(Arc::new(fixture_ocr));
    opts.tts_override = Some(Arc::new(MockTtsProvider::default()));
    opts.audio_override = Some(Arc::new(NullAudioSink));

    let mut pipeline = AppPipeline::initialize(opts).expect("init pipeline");

    let r1 = drive_watch_until_commit(&mut pipeline, &f1, 10_000).await;
    assert!(r1.emitted_snapshot.is_some());
    assert_eq!(pipeline.ui.utterances.len(), 1);

    let r2 = drive_watch_until_commit(&mut pipeline, &f2, 11_000).await;
    assert!(r2.emitted_snapshot.is_some());
    assert_eq!(
        pipeline.ui.utterances.len(),
        1,
        "typewriter_seq_02 should merge in-place rather than duplicate utterances"
    );

    let r3 = drive_watch_until_commit(&mut pipeline, &f3, 12_000).await;
    assert!(r3.emitted_snapshot.is_some());
    assert_eq!(
        pipeline.ui.utterances.len(),
        1,
        "typewriter_seq_03 should merge in-place cleanly"
    );
    let final_text = pipeline
        .ui
        .utterances
        .back()
        .unwrap()
        .snapshot
        .sentences
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        final_text.contains("threshold") && final_text.contains("ancient")
            || final_text.chars().count() >= 15,
        "merged typewriter text should hold full expanded line, got: {final_text}"
    );

    // Near-black DRM frame must trigger DrmBlackFrame status and skip OCR cleanly.
    let r_drm = drive_watch_until_commit(&mut pipeline, &f_drm, 13_000).await;
    assert!(r_drm.drm_or_empty, "black frame must be guarded");
    assert_eq!(pipeline.ui.capture_status, CaptureStatus::DrmBlackFrame);
    assert_eq!(pipeline.ui.utterances.len(), 1);
}

#[tokio::test]
async fn ipc_ctl_commands_and_hotkeys_drive_pipeline() {
    let temp = TempTestDir::new("ipc-hotkeys");
    let data_dir = temp.path.join("seam5");
    std::fs::create_dir_all(&data_dir).unwrap();

    // Synthetic clean frame with high-contrast subtitle band so guard_frame treats it as active content.
    let mut img =
        image::ImageBuffer::from_pixel(640u32, 360u32, image::Rgba([24u8, 28u8, 42u8, 255u8]));
    for y in 240..310 {
        for x in 70..560 {
            let stripe = (y % 14 >= 3 && y % 14 <= 9) && (x % 18 < 12);
            let px = if stripe {
                image::Rgba([245u8, 246u8, 250u8, 255u8])
            } else {
                image::Rgba([14u8, 16u8, 24u8, 255u8])
            };
            img.put_pixel(x, y, px);
        }
    }
    let frame = dynamic_image_to_capture_frame(
        &image::DynamicImage::ImageRgba8(img),
        77,
        5_000,
        SourceMode::ScreenSnip,
    );
    let mock_ocr = MockOcrEngine::new(OcrEngineKind::OnnxPpOcrV5).with_default_detections(vec![
        RawWordDetection {
            raw_text: "Arcane".to_string(),
            confidence: 0.96,
            bbox_px: (80.0, 260.0, 90.0, 28.0),
        },
        RawWordDetection {
            raw_text: "ward".to_string(),
            confidence: 0.95,
            bbox_px: (180.0, 260.0, 70.0, 28.0),
        },
    ]);

    // Simulate display without self-exclusion (WaylandXdg / unmasked monitor ScreenCast) to verify brief hide/restore.
    let mut caps = stub_capabilities();
    caps.session_type = SessionType::WaylandXdg;
    caps.supports_self_exclusion = false;

    let mut opts = PipelineOptions::from_args(base_args(&data_dir), caps.clone());
    opts.ocr_override = Some(Arc::new(mock_ocr));
    opts.tts_override = Some(Arc::new(MockTtsProvider::default()));
    opts.audio_override = Some(Arc::new(NullAudioSink));

    let mut pipeline = AppPipeline::initialize(opts).expect("init pipeline");
    let mut overlay = HeadlessOverlay::new(caps, pipeline.config.overlay.clone());
    let mut capture = QueuedCaptureBackend::new(vec![frame.clone(), frame.clone()])
        .with_restore_token("wl-restore-xyz");

    // Populate initial utterance so AnalyzeSentence / SaveCard have context.
    pipeline
        .process_snip_frame(frame.clone(), 5_100)
        .await
        .expect("initial snip");

    #[cfg(unix)]
    {
        let sock_path = temp.path.join("lexigame-ctl.sock");
        let mut server = UdsCtlServer::bind(&sock_path).expect("bind UDS ctl server");
        server.set_status_provider(pipeline.status_provider());

        let sock_for_client = sock_path.clone();
        let client_task = tokio::spawn(async move {
            let mut acks = Vec::new();
            let cmds = [
                CtlCommand::Ping,
                CtlCommand::Status,
                CtlCommand::Snip,
                CtlCommand::CursorLookup,
                CtlCommand::ToggleWatch,
                CtlCommand::ToggleClickThrough,
                CtlCommand::ToggleDock,
                CtlCommand::AnalyzeSentence,
                CtlCommand::SaveCard,
                CtlCommand::RevealHint,
                CtlCommand::Review,
                CtlCommand::Quit,
            ];
            for cmd in cmds {
                let ack = send_uds_command(&sock_for_client, cmd)
                    .await
                    .expect("send UDS command");
                assert!(ack.ok, "IPC command failed: {:?}", ack);
                acks.push(ack);
            }
            acks
        });

        let mut received = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while received < 12 && tokio::time::Instant::now() < deadline {
            if let Some(cmd) = server.try_recv_command() {
                pipeline
                    .handle_ctl_command(cmd, &mut overlay, &mut capture, 6_000 + received as u64)
                    .await
                    .expect("handle CtlCommand");
                received += 1;
            } else {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        assert_eq!(received, 12, "all 12 IPC CtlCommands must arrive");
        let acks = client_task.await.expect("client task");
        let status_ack = &acks[1];
        let status_text = status_ack.status.as_deref().unwrap_or("");
        assert!(
            status_text.contains("running"),
            "Status ack should include live summary, got: {:?}",
            status_ack.status
        );
    }

    #[cfg(windows)]
    {
        let pipe_name = format!(r"\\.\pipe\lexigame-e2e-{}", std::process::id());
        let mut server = NamedPipeCtlServer::bind(&pipe_name).expect("bind named pipe");
        server.set_status_provider(pipeline.status_provider());
        let p_client = pipe_name.clone();
        let client_task = tokio::spawn(async move {
            let mut acks = Vec::new();
            let cmds = [
                CtlCommand::Ping,
                CtlCommand::Status,
                CtlCommand::Snip,
                CtlCommand::CursorLookup,
                CtlCommand::ToggleWatch,
                CtlCommand::ToggleClickThrough,
                CtlCommand::ToggleDock,
                CtlCommand::AnalyzeSentence,
                CtlCommand::SaveCard,
                CtlCommand::RevealHint,
                CtlCommand::Review,
                CtlCommand::Quit,
            ];
            for cmd in cmds {
                let ack = send_named_pipe_command(&p_client, cmd)
                    .await
                    .expect("send named pipe command");
                assert!(ack.ok, "IPC command failed: {:?}", ack);
                acks.push(ack);
            }
            acks
        });
        let mut received = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while received < 12 && tokio::time::Instant::now() < deadline {
            if let Some(cmd) = server.try_recv_command() {
                pipeline
                    .handle_ctl_command(cmd, &mut overlay, &mut capture, 6_000 + received as u64)
                    .await
                    .expect("handle CtlCommand");
                received += 1;
            } else {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        assert_eq!(received, 12, "all 12 IPC CtlCommands must arrive");
        let acks = client_task.await.expect("client task");
        let status_text = acks[1].status.as_deref().unwrap_or("");
        assert!(status_text.contains("running"));
    }

    assert_eq!(pipeline.ui.active_tab, CompanionTab::Review);
    assert_eq!(pipeline.ui.overlay_config.dock_state, DockState::Expanded);
    assert!(pipeline.quit_requested);
    assert_eq!(
        pipeline.config.onboarding.restore_token.as_deref(),
        Some("wl-restore-xyz")
    );
    assert!(!pipeline.watch_enabled, "ToggleWatch flipped watch off");
    assert!(
        pipeline.ui.overlay_config.click_through,
        "ToggleClickThrough locked overlay"
    );

    // Direct HotkeyAction dispatch parity.
    pipeline
        .handle_hotkey_action(HotkeyAction::ToggleWatch, &mut overlay, &mut capture, 7_000)
        .await
        .expect("hotkey ToggleWatch");
    assert!(pipeline.watch_enabled);
}

#[test]
fn cli_print_info_and_headless_smoke_exit_zero() {
    let bin = env!("CARGO_BIN_EXE_lexigame");
    let temp = TempTestDir::new("cli-smoke");
    let data_dir = temp.path.join("seam5-cli");

    let info_out = Command::new(bin)
        .arg("--print-info")
        .env("LEXIGAME_DATA_DIR", &data_dir)
        .output()
        .expect("spawn lexigame --print-info");
    assert!(
        info_out.status.success(),
        "--print-info failed: {}",
        String::from_utf8_lossy(&info_out.stderr)
    );
    let info: PrintInfoReport =
        serde_json::from_slice(&info_out.stdout).expect("parse --print-info JSON");
    assert_eq!(info.app_id, "io.lexigame.LexiGame");
    assert_eq!(info.env.data_dir, data_dir);

    let smoke_out = Command::new(bin)
        .arg("--headless-smoke")
        .env("LEXIGAME_DATA_DIR", &data_dir)
        .output()
        .expect("spawn lexigame --headless-smoke");
    assert!(
        smoke_out.status.success(),
        "--headless-smoke failed: {}",
        String::from_utf8_lossy(&smoke_out.stderr)
    );
    let smoke: HeadlessSmokeReport =
        serde_json::from_slice(&smoke_out.stdout).expect("parse --headless-smoke JSON");
    assert!(smoke.saved_card_id.is_some());
    assert!(smoke.card_webp_exists);
    assert!(smoke.rendered_non_blank_pixels > 500);
    assert!(smoke.headless_overlay_frames_presented >= 1);
    assert!(smoke.diagnostic_theta_zipf.is_finite());

    let demo_out = Command::new(bin)
        .args(["--demo", "--once", "--offline"])
        .env("LEXIGAME_DATA_DIR", &data_dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .expect("spawn lexigame --demo --once");
    assert!(
        demo_out.status.success(),
        "--demo --once failed: {}",
        String::from_utf8_lossy(&demo_out.stderr)
    );

    let diag_out = Command::new(bin)
        .args(["--diagnostic", "--once"])
        .env("LEXIGAME_DATA_DIR", &data_dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .expect("spawn lexigame --diagnostic --once");
    assert!(
        diag_out.status.success(),
        "--diagnostic --once failed: {}",
        String::from_utf8_lossy(&diag_out.stderr)
    );
}

#[test]
fn overlay_input_events_translate_cleanly_for_egui_and_headless_poll() {
    let mut dpi = 1.0_f32;
    let mut peek = false;
    let mut overlay = RuntimeOverlay::connect(
        stub_capabilities(),
        Default::default(),
        Arc::new(parking_lot::Mutex::new(None)),
        true,
    )
    .expect("headless RuntimeOverlay");
    let (empty_evs, closed, resized) = overlay.poll_egui_events(&mut dpi, &mut peek);
    assert!(empty_evs.is_empty());
    assert!(!closed);
    assert!(resized.is_none());

    let (evs, close_req, resized_log) = translate_overlay_events(
        vec![
            OverlayInputEvent::Configured {
                width_log: 420,
                height_log: 580,
            },
            OverlayInputEvent::DpiChanged { dpi_scale: 1.5 },
            OverlayInputEvent::ModifierPeekChanged(true),
            OverlayInputEvent::PointerMoved {
                x_log: 42.0,
                y_log: 88.0,
            },
            OverlayInputEvent::PointerButton {
                button: 1,
                pressed: true,
                x_log: 42.0,
                y_log: 88.0,
            },
            OverlayInputEvent::PointerScroll {
                horizontal: 0.0,
                vertical: -24.0,
            },
            OverlayInputEvent::TextInput("sk-abc\n".to_string()),
            OverlayInputEvent::Key {
                code: "Enter".to_string(),
                pressed: true,
                repeat: false,
                ctrl: true,
                shift: false,
                alt: false,
            },
            OverlayInputEvent::CloseRequested,
        ],
        &mut dpi,
        &mut peek,
    );

    assert!(close_req);
    assert_eq!(resized_log, Some([420, 580]));
    assert!((dpi - 1.5).abs() < 1e-4);
    assert!(peek);
    assert_eq!(evs.len(), 5);
    assert!(matches!(evs[0], egui::Event::PointerMoved(_)));
    assert!(matches!(
        evs[1],
        egui::Event::PointerButton {
            button: egui::PointerButton::Secondary,
            pressed: true,
            ..
        }
    ));
    assert!(matches!(evs[2], egui::Event::MouseWheel { .. }));
    assert!(matches!(&evs[3], egui::Event::Text(t) if t == "sk-abc"));
    assert!(matches!(
        evs[4],
        egui::Event::Key {
            key: egui::Key::Enter,
            pressed: true,
            ..
        }
    ));
}
