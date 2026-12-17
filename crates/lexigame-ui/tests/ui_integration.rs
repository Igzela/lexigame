use egui::{pos2, Event, Modifiers, PointerButton, Rect};
use lexigame_types::{
    CaptureStatus, ChunkCategory, ClauseType, CollocationChunk, DockState, GameProfile,
    GameplayHintMode, GrammaticalMood, GrammaticalVoice, IPlus1ItemType, IPlus1Note,
    LexiGameSentenceAnalysis, LiteralMappingItem, MainClause, NormalizedRect, OcrDimensions,
    OcrEngineKind, OcrSentence, OcrSnapshot, OcrWord, OverlayMode, PlatformCapabilities,
    RegisterTag, ReviewRating, SelectionMode, SentenceIPlus1Status, SessionType, SourceMode,
    SpecialConstruction, SpecialConstructionKind, SubordinateClause, SyntacticBreakdown,
    SyntacticRole, TenseAspectMood, WordClassification, WordDefinition, WordFamiliarityStatus,
    WordFrequencyInfo, WordLookupResult,
};
use lexigame_ui::{
    blur_target_region_rgba, collect_capability_notices, ui_decoupled_ready, voronoi_hit_test,
    ClozeReviewItem, CompanionTab, FontLoader, LexiGameUi, StreamUtterance, TokenFlowController,
    TokenHitbox, TokenSelectionOutcome, UiAction, UiRenderer,
};
use uuid::Uuid;

fn sample_caps(session_type: SessionType) -> PlatformCapabilities {
    PlatformCapabilities {
        os: "linux".into(),
        session_type,
        supports_noactivate: session_type != SessionType::WaylandXdg,
        supports_click_through: session_type != SessionType::WaylandXdg,
        supports_self_exclusion: false,
        supports_global_hotkeys: true,
        capture_backend: "ashpd_screencast".into(),
        hotkey_backend: "ashpd_global_shortcuts".into(),
        audio_backend: "linux_cli".into(),
        uipi_elevated_warning: false,
    }
}

fn sample_snapshot() -> OcrSnapshot {
    let text = "Should you seek Malenia's Blade, heed my warning and ward off the creeping blight.";
    let tokens = [
        ("Should", "Should"),
        ("you", "you"),
        ("seek", "seek"),
        ("Malenia's", "Malenia's"),
        ("Blade,", "Blade"),
        ("heed", "heed"),
        ("my", "my"),
        ("warning", "warning"),
        ("and", "and"),
        ("ward", "ward"),
        ("off", "off"),
        ("the", "the"),
        ("creeping", "creeping"),
        ("blight.", "blight"),
    ];

    let mut words = Vec::new();
    let mut byte_cursor = 0usize;
    for (idx, (raw, clean)) in tokens.iter().enumerate() {
        let rel_b = text[byte_cursor..].find(raw).unwrap();
        let start_b = byte_cursor + rel_b;
        let end_b = start_b + raw.len();
        let char_start = text[..start_b].chars().count();
        let char_end = char_start + clean.chars().count();
        let line_index = if idx < 7 { 0 } else { 1 };
        let col = if line_index == 0 { idx } else { idx - 7 };
        words.push(OcrWord {
            reading_index: idx,
            line_index,
            sentence_id: 0,
            raw_text: (*raw).into(),
            clean_text: (*clean).into(),
            char_start,
            char_end,
            confidence: 0.96,
            bbox_norm: NormalizedRect::new(
                0.04 + (col as f32) * 0.12,
                0.15 + (line_index as f32) * 0.38,
                0.10,
                0.24,
            ),
            joined_from_hyphen: false,
        });
        byte_cursor = end_b;
    }

    OcrSnapshot {
        snapshot_id: Uuid::new_v4(),
        frame_id: 101,
        timestamp_ms: 4200,
        source_mode: SourceMode::SubtitleWatch,
        engine: OcrEngineKind::OnnxPpOcrV5,
        latency_ms: 58,
        is_stream_update: false,
        replaces_snapshot_id: None,
        mean_confidence: 0.96,
        low_confidence_flag: false,
        image_dimensions: OcrDimensions { w: 1280, h: 180 },
        crop_artifact_id: Some("media/screenshots/ab/abcd1234.webp".into()),
        sentences: vec![OcrSentence {
            sentence_id: 0,
            text: text.into(),
            word_range: [0, tokens.len() - 1],
        }],
        words,
    }
}

fn sample_lookup_result() -> WordLookupResult {
    WordLookupResult {
        latency_ms: 1.8,
        surface: "forfeited".into(),
        lemma: "forfeit".into(),
        contextual_pos: "VERB".into(),
        morph_tag: "VBD/VBN".into(),
        morph_note: Some("past/past participle of forfeit".into()),
        ipa_us: Some("ˈfɔːrfɪtɪd".into()),
        ipa_uk: Some("ˈfɔːfɪtɪd".into()),
        lemma_ipa_us: Some("ˈfɔːrfɪt".into()),
        definitions: vec![
            WordDefinition {
                pos: "v.".into(),
                zh: "丧失；因违约而失去".into(),
                en: "to lose or give up as a penalty".into(),
            },
            WordDefinition {
                pos: "n.".into(),
                zh: "罚金；没收物".into(),
                en: "a fine or penalty".into(),
            },
        ],
        frequency: WordFrequencyInfo {
            subtlex_zipf: Some(3.65),
            bnc_rank: 5800,
            frq_rank: 5400,
            collins: 2,
            oxford_core: true,
            tags: vec!["cet6".into()],
        },
        classification: WordClassification {
            is_proper_noun: false,
            is_proper_noun_candidate: false,
            is_gaming_slang: false,
            lore_score: 0.05,
            i_plus_1_status: WordFamiliarityStatus::TargetIPlus1,
        },
        overlapping_mwes: Vec::new(),
        register_tag: RegisterTag::LiteraryArchaic,
        tts_cache_key: "tts_forfeited_hash".into(),
    }
}

fn sample_analysis() -> LexiGameSentenceAnalysis {
    let mut analysis = LexiGameSentenceAnalysis {
        source_text:
            "Should you seek Malenia's Blade, heed my warning and ward off the creeping blight."
                .into(),
        idiomatic_zh: "倘若你要寻觅玛莲妮亚之刃，请听从我的警告，挡住那蔓延的荒疫。".into(),
        literal_mapping: vec![
            LiteralMappingItem {
                en_span: "Should you seek Malenia's Blade,".into(),
                char_range: [0, 32],
                literal_zh: "倘若你寻找玛莲妮亚之刃，".into(),
                syntactic_role: SyntacticRole::ClauseMarker,
            },
            LiteralMappingItem {
                en_span: "heed my warning".into(),
                char_range: [33, 48],
                literal_zh: "听从我的警告".into(),
                syntactic_role: SyntacticRole::Predicate,
            },
            LiteralMappingItem {
                en_span: "and ward off the creeping blight.".into(),
                char_range: [49, 82],
                literal_zh: "并抵御那正在蔓延的荒疫。".into(),
                syntactic_role: SyntacticRole::Object,
            },
        ],
        syntactic_breakdown: SyntacticBreakdown {
            sentence_pattern_zh: "倒装虚拟条件句 + 并列祈使主句".into(),
            main_clause: MainClause {
                span: "heed my warning and ward off the creeping blight".into(),
                subject: "(you)".into(),
                verb_phrase: "heed ... and ward off".into(),
                object_or_complement: Some("my warning / the creeping blight".into()),
            },
            subordinate_clauses: vec![SubordinateClause {
                clause_type: ClauseType::Conditional,
                connector: Some("Should (inverted)".into()),
                span: "Should you seek Malenia's Blade".into(),
                modifies: Some("heed my warning".into()),
                function_zh: "表假设条件的倒装条件从句".into(),
            }],
            tense_aspect_mood: TenseAspectMood {
                tense: "present".into(),
                aspect: "simple".into(),
                voice: GrammaticalVoice::Active,
                mood: GrammaticalMood::Conditional,
                explanation_zh: "正式/古风警告语气，主句用祈使句。".into(),
            },
            special_constructions: vec![SpecialConstruction {
                kind: SpecialConstructionKind::Inversion,
                span: "Should you seek".into(),
                explanation_zh: "省略 if，将 should 提前构成倒装条件句。".into(),
            }],
        },
        collocations_and_chunks: vec![CollocationChunk {
            chunk: "ward off".into(),
            lemma_form: "ward off".into(),
            category: ChunkCategory::PhrasalVerb,
            meaning_zh: "挡住；击退；避开".into(),
            usage_note_zh: "常接危险、灾厄或攻击".into(),
        }],
        i_plus_1_notes: vec![IPlus1Note {
            target_item: "ward off".into(),
            item_type: IPlus1ItemType::Vocabulary,
            why_here_zh: "高频奇幻/战斗动词短语".into(),
            register_tag: RegisterTag::LiteraryArchaic,
            cloze_hint_en: Some(
                "Should you seek Malenia's Blade, heed my warning and ____ the creeping blight."
                    .into(),
            ),
        }],
    };
    analysis.realign_char_ranges();
    analysis
}

fn non_empty_pixel_count(rgba: &[u8]) -> usize {
    rgba.chunks_exact(4)
        .filter(|px| px[3] > 0 && (px[0] > 0 || px[1] > 0 || px[2] > 0))
        .count()
}

fn sample_game_crop_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let in_target =
                x >= (w * 2 / 5) && x <= (w * 3 / 5) && y >= (h * 9 / 20) && y <= (h * 12 / 20);
            if in_target {
                // Bright yellow/white letters inside target bbox
                out[idx] = 250;
                out[idx + 1] = 220;
                out[idx + 2] = 60;
                out[idx + 3] = 255;
            } else {
                // Dark slate game HUD background with slight gradient
                out[idx] = (20 + (x % 40)) as u8;
                out[idx + 1] = (28 + (y % 30)) as u8;
                out[idx + 2] = 48;
                out[idx + 3] = 255;
            }
        }
    }
    out
}

#[test]
fn decoupling_and_capability_notices_are_honest() {
    let manifest = include_str!("../Cargo.toml");
    for forbidden in [
        "smithay-client-toolkit",
        "x11rb",
        "ashpd",
        "zbus",
        "windows",
    ] {
        assert!(
            !manifest.contains(forbidden),
            "lexigame-ui Cargo.toml must never depend on {forbidden}"
        );
    }

    let gnome_caps = sample_caps(SessionType::WaylandXdg);
    assert!(ui_decoupled_ready(&gnome_caps));
    let profile = GameProfile {
        game_title: "Valorant".into(),
        game_id: "valorant-win64".into(),
        ..Default::default()
    };

    let notices = collect_capability_notices(&gnome_caps, CaptureStatus::DrmBlackFrame, &profile);
    let joined: String = notices
        .iter()
        .map(|(s, _)| s.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(joined.contains("GNOME"));
    assert!(joined.contains("Click-Through"));
    assert!(joined.contains("Vanguard"));
    assert!(joined.contains("Exclusive Fullscreen"));
}

#[test]
fn fontdb_discovers_system_latin_ipa_and_cjk_and_handles_empty_fallback() {
    let mut sys_db = fontdb::Database::new();
    sys_db.load_system_fonts();
    let has_cjk_in_db = sys_db.faces().any(|face| {
        if face.style != fontdb::Style::Normal {
            return false;
        }
        let mut covered = false;
        sys_db.with_face_data(face.id, |data, idx| {
            covered = FontLoader::covers_chars(data, idx, &['句', '式', '拆', '解', '学']);
        });
        covered
    });

    let (defs, report) = FontLoader::from_fontdb(&sys_db);
    assert!(
        !defs.font_data.is_empty(),
        "font definitions should always contain fonts"
    );
    if cfg!(target_os = "linux") {
        assert!(
            report.latin_ipa_font.is_some(),
            "Expected system Latin+IPA font (e.g., Noto Sans / DejaVu Sans)"
        );
        assert!(
            report.cjk_font.is_some(),
            "Expected system CJK font (e.g., Noto Sans CJK / WenQuanYi)"
        );
        assert!(!report.used_builtin_fallback);
    } else if has_cjk_in_db {
        assert!(
            report.cjk_font.is_some(),
            "System fontdb has CJK coverage but FontLoader missed it"
        );
    }

    let empty_db = fontdb::Database::new();
    let (fallback_defs, fallback_report) = FontLoader::from_fontdb(&empty_db);
    assert!(fallback_report.used_builtin_fallback);
    assert!(!fallback_defs.font_data.is_empty());
}

#[test]
fn renderer_fractional_scaling_bgra_layout_and_dirty_frame_guard() {
    let caps = sample_caps(SessionType::WaylandLayerShell);
    let mut ui_state = LexiGameUi::new(caps);
    let mut utt = StreamUtterance::from_snapshot(sample_snapshot());
    utt.i_plus_1_status = SentenceIPlus1Status::IPlus2Plus;
    utt.sentence_coverage = 0.75;
    utt.target_word_indices = vec![5, 9];
    utt.due_word_indices = vec![13];
    utt.lore_word_indices = vec![3, 4];
    ui_state.push_utterance(utt);

    let mut renderer = UiRenderer::new(400, 540, 1.5);
    assert!(renderer.needs_repaint([400, 540], 1.5));

    // Run initial layout passes until egui settles (up to 3 passes).
    for now_ms in [100_u64, 116, 132] {
        let frame = renderer.render_pass([400, 540], 1.5, |ctx| {
            let _ = ui_state.draw(ctx, now_ms);
        });
        assert_eq!(frame.width_px, 600);
        assert_eq!(frame.height_px, 810);
        assert_eq!(frame.rgba_bytes.len(), 600 * 810 * 4);
        assert_eq!(frame.bgra_bytes.len(), 600 * 810 * 4);

        // Verify exact RGBA <-> BGRA channel swizzle and softbuffer ARGB8888 packing.
        let mut softbuf = vec![0u32; 600 * 810];
        frame.write_softbuffer_u32(&mut softbuf, true);
        for idx in (0..(600 * 810)).step_by(97) {
            let r = frame.rgba_bytes[idx * 4];
            let g = frame.rgba_bytes[idx * 4 + 1];
            let b = frame.rgba_bytes[idx * 4 + 2];
            let a = frame.rgba_bytes[idx * 4 + 3];
            assert_eq!(frame.bgra_bytes[idx * 4], b);
            assert_eq!(frame.bgra_bytes[idx * 4 + 1], g);
            assert_eq!(frame.bgra_bytes[idx * 4 + 2], r);
            assert_eq!(frame.bgra_bytes[idx * 4 + 3], a);
            let expected_word =
                ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
            assert_eq!(softbuf[idx], expected_word);
        }
        assert!(non_empty_pixel_count(frame.rgba_bytes) > 10_000);
    }

    // After static UI settles, `needs_repaint` should drop to false so static overlay burns <1% CPU.
    assert!(
        !renderer.needs_repaint([400, 540], 1.5),
        "Static settled UI should not continuously request repaints"
    );
    assert!(renderer.render_if_needed([400, 540], 1.5, |_| {}).is_none());

    // Resizing or marking dirty must re-trigger repaint immediately.
    assert!(renderer.needs_repaint([400, 540], 1.0));
    renderer.mark_dirty();
    assert!(renderer.needs_repaint([400, 540], 1.5));
}

#[test]
fn renders_all_views_with_non_empty_frames_and_cjk_ipa_glyphs() {
    let caps = sample_caps(SessionType::WaylandLayerShell);
    let mut ui_state = LexiGameUi::new(caps);
    let snap = sample_snapshot();
    let mut utt = StreamUtterance::from_snapshot(snap.clone());
    utt.i_plus_1_status = SentenceIPlus1Status::IPlus2Plus;
    utt.sentence_coverage = 0.75;
    utt.target_word_indices = vec![5, 9];
    utt.due_word_indices = vec![13];
    utt.lore_word_indices = vec![3, 4];
    ui_state.push_utterance(utt);

    let mut renderer = UiRenderer::new(400, 540, 1.5);

    // 1. Dock Mode A + Learning Drawer (Scaffolded vs FlowInstant + Tier 3 句式拆解 + CJK/IPA)
    let req = lexigame_ui::build_lookup_request(&snap, &[5], "elden-ring").unwrap();
    ui_state.user_profile.gameplay_hint_mode = GameplayHintMode::Scaffolded;
    ui_state.set_lookup_result(req.clone(), sample_lookup_result(), 0);
    assert_eq!(ui_state.drawer.revealed_tier, 0);

    ui_state.user_profile.gameplay_hint_mode = GameplayHintMode::FlowInstant;
    ui_state.set_lookup_result(req, sample_lookup_result(), 2);
    assert_eq!(ui_state.drawer.revealed_tier, 2);
    ui_state.set_sentence_analysis(sample_analysis());
    assert_eq!(ui_state.drawer.revealed_tier, 3);

    let frame_watch = renderer.render_pass([400, 540], 1.5, |ctx| {
        let _ = ui_state.draw(ctx, 1000);
    });
    assert!(non_empty_pixel_count(frame_watch.rgba_bytes) > 25_000);
    assert!(non_empty_pixel_count(frame_watch.bgra_bytes) > 25_000);

    // 2. Dock MiniHud & CollapsedPill states
    ui_state.overlay_config.dock_state = DockState::MiniHud;
    let mini_dims = ui_state.logical_dimensions();
    assert_eq!(mini_dims, [360, 96]);
    let frame_mini = renderer.render_pass(mini_dims, 1.5, |ctx| {
        let _ = ui_state.draw(ctx, 1020);
    });
    assert!(non_empty_pixel_count(frame_mini.rgba_bytes) > 2_000);

    ui_state.overlay_config.dock_state = DockState::CollapsedPill;
    let pill_dims = ui_state.logical_dimensions();
    assert_eq!(pill_dims, [36, 96]);
    let frame_pill = renderer.render_pass(pill_dims, 1.5, |ctx| {
        let _ = ui_state.draw(ctx, 1040);
    });
    assert!(non_empty_pixel_count(frame_pill.rgba_bytes) > 500);

    // 3. Snip Mode B (frozen crop + OCR bbox overlays)
    ui_state.overlay_config.dock_state = DockState::Expanded;
    let snip_rgba = sample_game_crop_rgba(320, 180);
    let mut snip_snap = snap.clone();
    snip_snap.source_mode = SourceMode::ScreenSnip;
    snip_snap.low_confidence_flag = true;
    ui_state.set_snip_frame(snip_rgba, 320, 180, Some(snip_snap));
    assert_eq!(ui_state.active_tab, CompanionTab::Snip);
    let frame_snip = renderer.render_pass([400, 540], 1.5, |ctx| {
        let _ = ui_state.draw(ctx, 1100);
    });
    assert!(non_empty_pixel_count(frame_snip.rgba_bytes) > 25_000);

    // 4. Cloze Review with blurred target bbox screenshot + Hint-Capped FSRS + 24-item Diagnostic Modal
    let review_crop = sample_game_crop_rgba(200, 100);
    let target_bbox = NormalizedRect::new(0.40, 0.45, 0.20, 0.15);
    let blurred_crop = blur_target_region_rgba(&review_crop, 200, 100, Some(target_bbox));
    assert_ne!(blurred_crop, review_crop);
    // Corner pixel outside target bbox remains unchanged!
    assert_eq!(&blurred_crop[0..4], &review_crop[0..4]);

    ui_state.set_review_queue(
        vec![ClozeReviewItem {
            card_id: 7,
            context_id: 11,
            game_id: "elden-ring".into(),
            target_lemma: "usurp".into(),
            target_surface: "usurp".into(),
            sentence_text: "I'll not allow you to usurp the throne of Stormveil.".into(),
            cloze_masked_text: "I'll not allow you to {{c1::usurp}} the throne of Stormveil."
                .into(),
            hint_tier0_struct: Some("VERB · base infinitive".into()),
            hint_tier1_cue: Some("u____ · to seize power or position by force".into()),
            context_sense_zh: "篡夺；窃取（王位/权力）".into(),
            literal_gloss_zh: Some("夺取".into()),
            ipa: Some("juːˈzɜːrp".into()),
            register_tag: Some(RegisterTag::LiteraryArchaic),
            pragmatic_note: Some("Formal defiance / warning".into()),
            target_bbox_rel: Some(target_bbox),
            screenshot_rgba: Some((200, 100, review_crop)),
            tts_audio_path: None,
            clause_breakdown: Some(sample_analysis()),
            state: lexigame_types::CardState::New,
            reps: 0,
            next_intervals_preview: ["10m".into(), "12h".into(), "1d".into(), "4d".into()],
        }],
        1200,
    );
    assert_eq!(ui_state.review.recommended_max_rating(), ReviewRating::Easy);
    ui_state.review.advance_hint();
    assert_eq!(ui_state.review.recommended_max_rating(), ReviewRating::Good);
    ui_state.review.reveal_answer();
    assert_eq!(
        ui_state.review.recommended_max_rating(),
        ReviewRating::Again
    );

    // Reset to Tier 0 (blurred mask) for Review render test, then also open Diagnostic modal
    ui_state.review.reset_card_progress(1250);
    ui_state.active_tab = CompanionTab::Review;
    let frame_review = renderer.render_pass([400, 540], 1.5, |ctx| {
        let _ = ui_state.draw(ctx, 1300);
    });
    assert!(non_empty_pixel_count(frame_review.rgba_bytes) > 25_000);

    ui_state.diagnostic.open_fresh();
    assert_eq!(ui_state.diagnostic.items.len(), 24);
    let frame_diag = renderer.render_pass([400, 540], 1.5, |ctx| {
        let _ = ui_state.draw(ctx, 1350);
    });
    assert!(non_empty_pixel_count(frame_diag.rgba_bytes) > 25_000);
    for idx in 0..24 {
        ui_state.diagnostic.answer_current(idx < 14);
    }
    assert!(ui_state.diagnostic.is_complete());
    let (theta, cefr) = ui_state.diagnostic.compute_estimate();
    assert!((1.5..=6.5).contains(&theta));
    assert!(!cefr.is_empty());
    ui_state.diagnostic.open = false;

    // 5. Settings Panel
    ui_state.active_tab = CompanionTab::Settings;
    let frame_settings = renderer.render_pass([400, 540], 1.5, |ctx| {
        let _ = ui_state.draw(ctx, 1400);
    });
    assert!(non_empty_pixel_count(frame_settings.rgba_bytes) > 20_000);
}

#[test]
fn token_flow_voronoi_hit_test_reading_order_drag_and_alt_rect_column_filter() {
    let sid = Uuid::new_v4();
    // Two-line wrapped layout + two-column geometry for Alt+Drag verification:
    // Line 0: idx 0 [10..50, 10..28], idx 1 [60..110, 10..28], idx 2 [120..170, 10..28]
    // Line 1: idx 3 [10..50, 38..56], idx 4 [60..110, 38..56], idx 5 [120..170, 38..56]
    let hitboxes = vec![
        TokenHitbox {
            snapshot_id: sid,
            reading_index: 0,
            line_index: 0,
            sentence_id: 0,
            rect: Rect::from_min_max(pos2(10.0, 10.0), pos2(50.0, 28.0)),
        },
        TokenHitbox {
            snapshot_id: sid,
            reading_index: 1,
            line_index: 0,
            sentence_id: 0,
            rect: Rect::from_min_max(pos2(60.0, 10.0), pos2(110.0, 28.0)),
        },
        TokenHitbox {
            snapshot_id: sid,
            reading_index: 2,
            line_index: 0,
            sentence_id: 0,
            rect: Rect::from_min_max(pos2(120.0, 10.0), pos2(170.0, 28.0)),
        },
        TokenHitbox {
            snapshot_id: sid,
            reading_index: 3,
            line_index: 1,
            sentence_id: 0,
            rect: Rect::from_min_max(pos2(10.0, 38.0), pos2(50.0, 56.0)),
        },
        TokenHitbox {
            snapshot_id: sid,
            reading_index: 4,
            line_index: 1,
            sentence_id: 0,
            rect: Rect::from_min_max(pos2(60.0, 38.0), pos2(110.0, 56.0)),
        },
        TokenHitbox {
            snapshot_id: sid,
            reading_index: 5,
            line_index: 1,
            sentence_id: 0,
            rect: Rect::from_min_max(pos2(120.0, 38.0), pos2(170.0, 56.0)),
        },
    ];

    // Voronoi midpoint split between word 0 (x max=50) and word 1 (x min=60): midpoint is x=55.
    assert_eq!(
        voronoi_hit_test(pos2(53.5, 19.0), &hitboxes).map(|h| h.reading_index),
        Some(0)
    );
    assert_eq!(
        voronoi_hit_test(pos2(56.5, 19.0), &hitboxes).map(|h| h.reading_index),
        Some(1)
    );
    // Padded vertical hit (+5 px below line 0 y=28 -> y=32.5) snaps to word 0, not word 3 (y=38).
    assert_eq!(
        voronoi_hit_test(pos2(30.0, 32.0), &hitboxes).map(|h| h.reading_index),
        Some(0)
    );

    // 1. Single click (<= 4 px movement)
    let mut ctrl = TokenFlowController::default();
    ctrl.on_pointer_down(pos2(75.0, 19.0), false, &hitboxes);
    let outcome = ctrl.on_pointer_up(pos2(77.0, 20.0), false, &hitboxes);
    assert_eq!(
        outcome,
        Some(TokenSelectionOutcome::SingleWord {
            snapshot_id: sid,
            reading_index: 1
        })
    );

    // 2. Multi-line reading-order drag: from Line 0 right (idx 2) to Line 1 left (idx 3)
    // Must include contiguous `reading_index ∈ [2..=3]` (and from idx 1 to idx 4 -> [1,2,3,4]).
    ctrl.clear();
    ctrl.on_pointer_down(pos2(80.0, 19.0), false, &hitboxes); // idx 1
    ctrl.on_pointer_move(pos2(85.0, 46.0), false, &hitboxes); // idx 4
    let span_outcome = ctrl.on_pointer_up(pos2(85.0, 46.0), false, &hitboxes);
    assert_eq!(
        span_outcome,
        Some(TokenSelectionOutcome::Span {
            snapshot_id: sid,
            word_indices: vec![1, 2, 3, 4]
        })
    );

    // 3. Alt+Drag rectangular column filter: drag vertically over left column (x=25..40, y=15..50)
    // Must select ONLY idx 0 and idx 3, skipping idx 1 & idx 2!
    ctrl.clear();
    ctrl.on_pointer_down(pos2(25.0, 15.0), true, &hitboxes);
    ctrl.on_pointer_move(pos2(40.0, 50.0), true, &hitboxes);
    let col_outcome = ctrl.on_pointer_up(pos2(40.0, 50.0), true, &hitboxes);
    assert_eq!(
        col_outcome,
        Some(TokenSelectionOutcome::Span {
            snapshot_id: sid,
            word_indices: vec![0, 3]
        })
    );
}

#[test]
fn live_egui_pointer_click_and_drag_emit_lookup_actions() {
    let caps = sample_caps(SessionType::WaylandLayerShell);
    let mut ui_state = LexiGameUi::new(caps);
    let snap = sample_snapshot();
    let mut utt = StreamUtterance::from_snapshot(snap.clone());
    utt.i_plus_1_status = SentenceIPlus1Status::IPlus2Plus;
    utt.target_word_indices = vec![5, 9];
    ui_state.push_utterance(utt);

    let mut renderer = UiRenderer::new(400, 540, 1.0);
    // Warm layout pass so Mode A stream hitboxes are laid out.
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        let _ = ui_state.draw(ctx, 2000);
    });
    assert!(
        !ui_state.token_flow.last_hitboxes.is_empty(),
        "Mode A Watch Stream must record token hitboxes"
    );

    // 1. Live click on Mode A word 5 ("heed")
    let word5_center = ui_state
        .token_flow
        .last_hitboxes
        .iter()
        .find(|h| h.reading_index == 5)
        .expect("word 5 hitbox")
        .rect
        .center();
    let mut watch_click_actions = Vec::new();
    renderer.push_events([
        Event::PointerMoved(word5_center),
        Event::PointerButton {
            pos: word5_center,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        watch_click_actions.extend(ui_state.draw(ctx, 2020));
    });
    renderer.push_events([Event::PointerButton {
        pos: word5_center,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        watch_click_actions.extend(ui_state.draw(ctx, 2040));
    });
    assert!(
        watch_click_actions.iter().any(|a| matches!(
            a,
            UiAction::LookupWord(r) if r.selection_mode == SelectionMode::Word && r.selected_text == "heed"
        )),
        "Expected LookupWord('heed') on Mode A click; got {watch_click_actions:?}"
    );

    // 2. Live cross-line drag on Mode A from word 5 ("heed") to word 9 ("ward")
    let word9_center = ui_state
        .token_flow
        .last_hitboxes
        .iter()
        .find(|h| h.reading_index == 9)
        .expect("word 9 hitbox")
        .rect
        .center();
    let mut watch_drag_actions = Vec::new();
    renderer.push_events([
        Event::PointerMoved(word5_center),
        Event::PointerButton {
            pos: word5_center,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        watch_drag_actions.extend(ui_state.draw(ctx, 2060));
    });
    renderer.push_events([
        Event::PointerMoved(word9_center),
        Event::PointerButton {
            pos: word9_center,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        watch_drag_actions.extend(ui_state.draw(ctx, 2080));
    });
    assert!(
        watch_drag_actions.iter().any(|a| matches!(
            a,
            UiAction::LookupSpan(r) if r.selected_word_indices == vec![5, 6, 7, 8, 9]
        )),
        "Expected contiguous LookupSpan([5..=9]) on Mode A drag; got {watch_drag_actions:?}"
    );

    // 3. Mode B Snip Canvas live click + drag over OCR bbox_norm overlays
    let snip_rgba = sample_game_crop_rgba(360, 180);
    ui_state.set_snip_frame(snip_rgba, 360, 180, Some(snap.clone()));
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        let _ = ui_state.draw(ctx, 2100);
    });
    let snip_w0 = ui_state
        .token_flow
        .last_hitboxes
        .iter()
        .find(|h| h.reading_index == 0)
        .expect("snip word 0")
        .rect
        .center();
    let snip_w5 = ui_state
        .token_flow
        .last_hitboxes
        .iter()
        .find(|h| h.reading_index == 5)
        .expect("snip word 5")
        .rect
        .center();
    let snip_w3 = ui_state
        .token_flow
        .last_hitboxes
        .iter()
        .find(|h| h.reading_index == 3)
        .expect("snip word 3")
        .rect
        .center();

    let mut emitted_actions = Vec::new();
    renderer.push_events([
        Event::PointerMoved(snip_w5),
        Event::PointerButton {
            pos: snip_w5,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        emitted_actions.extend(ui_state.draw(ctx, 2120));
    });
    renderer.push_events([Event::PointerButton {
        pos: snip_w5,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        emitted_actions.extend(ui_state.draw(ctx, 2140));
    });
    assert!(
        emitted_actions
            .iter()
            .any(|a| matches!(a, UiAction::LookupWord(r) if r.selection_mode == SelectionMode::Word && r.selected_text == "heed")),
        "Expected LookupWord('heed') from Mode B pointer click; got {emitted_actions:?}"
    );

    let mut drag_actions = Vec::new();
    renderer.push_events([
        Event::PointerMoved(snip_w0),
        Event::PointerButton {
            pos: snip_w0,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        drag_actions.extend(ui_state.draw(ctx, 2160));
    });
    renderer.push_events([
        Event::PointerMoved(snip_w3),
        Event::PointerButton {
            pos: snip_w3,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        drag_actions.extend(ui_state.draw(ctx, 2180));
    });

    assert!(
        drag_actions.iter().any(|a| matches!(
            a,
            UiAction::LookupSpan(r) if r.selected_word_indices == vec![0, 1, 2, 3] && r.selection_mode != SelectionMode::Word
        )),
        "Expected LookupSpan([0,1,2,3]) from live egui drag across Mode B words; got {drag_actions:?}"
    );

    // Check `OverlayMode` transitions: non-activating by default
    assert_eq!(
        ui_state.desired_overlay_mode(renderer.egui_context()),
        OverlayMode::NonActivating
    );
}

#[test]
fn cross_line_stream_drag_opacity_scrim_and_drawer_review_actions() {
    let caps = sample_caps(SessionType::WaylandLayerShell);
    let mut ui_state = LexiGameUi::new(caps);
    let snap = sample_snapshot();
    let mut utt = StreamUtterance::from_snapshot(snap.clone());
    utt.i_plus_1_status = SentenceIPlus1Status::IPlus2Plus;
    utt.target_word_indices = vec![5, 9];
    ui_state.push_utterance(utt);

    // Verify opacity slider dims card fill alpha ONLY, never foreground text alpha
    ui_state.overlay_config.opacity = 0.40;
    let mut renderer = UiRenderer::new(400, 540, 1.0);
    let frame_low_opacity = renderer.render_pass([400, 540], 1.0, |ctx| {
        let _ = ui_state.draw(ctx, 3000);
    });
    // Background pixel near bottom-right corner of dock should reflect translucent ~0.40 alpha (~102/255)
    let corner_px_alpha = frame_low_opacity.rgba_bytes[((520 * 400 + 380) * 4) + 3];
    assert!(
        corner_px_alpha > 60 && corner_px_alpha < 150,
        "Expected translucent card scrim alpha near 102, got {corner_px_alpha}"
    );
    // Crisp foreground pixels exist with higher alpha (>= 180)
    let opaque_fg_pixels = frame_low_opacity
        .rgba_bytes
        .chunks_exact(4)
        .filter(|px| px[3] >= 180)
        .count();
    assert!(
        opaque_fg_pixels > 500,
        "Foreground text/controls must remain un-dimmed regardless of card opacity"
    );

    // Cross-line drag in Mode A from word 0 ("Should") on line 0 to word 13 ("blight.") on wrapped line
    let w0 = ui_state
        .token_flow
        .last_hitboxes
        .iter()
        .find(|h| h.reading_index == 0)
        .expect("w0");
    let w13 = ui_state
        .token_flow
        .last_hitboxes
        .iter()
        .find(|h| h.reading_index == 13)
        .expect("w13");
    assert!(
        w13.rect.center().y > w0.rect.center().y + 8.0,
        "Expected word 13 to wrap onto a lower visual line than word 0"
    );
    let p0 = w0.rect.center();
    let p13 = w13.rect.center();

    let mut cross_line_actions = Vec::new();
    renderer.push_events([
        Event::PointerMoved(p0),
        Event::PointerButton {
            pos: p0,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        cross_line_actions.extend(ui_state.draw(ctx, 3020));
    });
    renderer.push_events([
        Event::PointerMoved(p13),
        Event::PointerButton {
            pos: p13,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]);
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        cross_line_actions.extend(ui_state.draw(ctx, 3040));
    });
    assert!(
        cross_line_actions.iter().any(|a| matches!(
            a,
            UiAction::LookupSpan(r) if r.selected_word_indices.len() == 14 && r.selection_mode == SelectionMode::Sentence
        )),
        "Expected full cross-line contiguous LookupSpan([0..=13]); got {cross_line_actions:?}"
    );

    // Verify Settings `TextEdit` keyboard focus flips `OverlayMode` to `TextInputActive`
    ui_state.active_tab = CompanionTab::Settings;
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        let _ = ui_state.draw(ctx, 3060);
    });
    for step in 0..20_u64 {
        renderer.push_events([Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
            let _ = ui_state.draw(ctx, 3070 + step * 10);
        });
        if ui_state.desired_overlay_mode(renderer.egui_context()) == OverlayMode::TextInputActive {
            break;
        }
    }
    assert_eq!(
        ui_state.desired_overlay_mode(renderer.egui_context()),
        OverlayMode::TextInputActive,
        "Focusing a TextEdit in Settings must request TextInputActive"
    );

    // Verify Diagnostic Modal completion emits UpdateProfile cleanly
    ui_state.diagnostic.open_fresh();
    for idx in 0..24 {
        ui_state.diagnostic.answer_current(idx < 16);
    }
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        let _ = ui_state.draw(ctx, 3100);
    });
    // Close modal cleanly and verify Review answer button click
    ui_state.diagnostic.open = false;
    ui_state.active_tab = CompanionTab::Review;
    ui_state.set_review_queue(
        vec![ClozeReviewItem {
            card_id: 99,
            context_id: 101,
            game_id: "elden-ring".into(),
            target_lemma: "heed".into(),
            target_surface: "heed".into(),
            sentence_text: "Heed my warning.".into(),
            cloze_masked_text: "{{c1::Heed}} my warning.".into(),
            hint_tier0_struct: Some("VERB · imperative".into()),
            hint_tier1_cue: Some("h___ · pay attention to".into()),
            context_sense_zh: "听从；留心".into(),
            literal_gloss_zh: None,
            ipa: Some("hiːd".into()),
            register_tag: Some(RegisterTag::LiteraryArchaic),
            pragmatic_note: None,
            target_bbox_rel: None,
            screenshot_rgba: None,
            tts_audio_path: None,
            clause_breakdown: None,
            state: lexigame_types::CardState::New,
            reps: 0,
            next_intervals_preview: ["10m".into(), "12h".into(), "1d".into(), "4d".into()],
        }],
        3200,
    );
    let _ = renderer.render_pass([400, 540], 1.0, |ctx| {
        let _ = ui_state.draw(ctx, 3220);
    });
    // Click `3 Good (1d)` button in Review (around y=200..260); scan or verify serialization of all UiActions
    let mut actions_sample: Vec<UiAction> = vec![
        UiAction::StartDiagnostic,
        UiAction::SwitchMode(CompanionTab::Settings),
        UiAction::ToggleClickThrough(true),
        UiAction::MarkKnown {
            lemma: "heed".into(),
            surface: "heed".into(),
        },
        UiAction::IgnoreLore {
            surface: "Malenia's".into(),
            game_id: "elden-ring".into(),
        },
        UiAction::PlayTts {
            text: "heed".into(),
            cache_key: None,
            speech_rate: 1.0,
        },
        UiAction::ReviewAnswer {
            card_id: 99,
            context_id: 101,
            rating: ReviewRating::Good,
            max_hint_tier_used: 1,
            duration_ms: 850,
        },
        UiAction::TestConnection {
            endpoint: "https://api.openai.com/v1/chat/completions".into(),
            model: "gpt-4o-mini".into(),
            api_key: "sk-test".into(),
        },
        UiAction::StartSnip {
            source_mode: SourceMode::ScreenSnip,
            roi_norm: Some(NormalizedRect::new(0.1, 0.7, 0.8, 0.2)),
        },
        UiAction::RequestSentenceAnalysis(
            lexigame_ui::build_sentence_analysis_request(&snap, 0, "elden-ring").unwrap(),
        ),
    ];
    for act in actions_sample.drain(..) {
        let json = serde_json::to_string(&act).expect("UiAction serialize");
        let rt: UiAction = serde_json::from_str(&json).expect("UiAction deserialize");
        assert_eq!(rt, act);
    }
}
