use std::sync::atomic::{AtomicU64, Ordering};

use lexigame_sla::{
    blur_target_bbox, build_cloze_masked_text, extract_4_tier_hints, extract_cloze_target,
    load_webp_crop, render_cloze_display_blank, save_capture_crop_webp, CaptureFrame,
    ClozeHintSession, ItemType, LexiGameSentenceAnalysis, NewCardContext, NormalizedRect,
    PromptType, RegisterTag, ReviewRating, SaveClozeCardRequest, ScreenRectPx, SlaEngine,
    SourceMode, StoragePaths, WordClassification, WordDefinition, WordFamiliarityStatus,
    WordFrequencyInfo, WordLookupResult, DAY_MS, MAX_SCREENSHOT_HEIGHT, MAX_SCREENSHOT_WIDTH,
    MIN_MS,
};
use lexigame_types::{
    ChunkCategory, ClauseType, CollocationChunk, GrammaticalMood, GrammaticalVoice, IPlus1ItemType,
    IPlus1Note, LiteralMappingItem, MainClause, MweCategory, MweMatch, SpecialConstruction,
    SpecialConstructionKind, SubordinateClause, SyntacticBreakdown, SyntacticRole, TenseAspectMood,
};

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

fn temp_storage_paths(tag: &str) -> StoragePaths {
    let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "lexigame_sla_media_{tag}_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    StoragePaths::from_root(dir)
}

fn synthetic_1920x1080_bgra_frame() -> CaptureFrame {
    let width = 1920u32;
    let height = 1080u32;
    let mut bgra = vec![0u8; (width * height * 4) as usize];

    for y in 0..height {
        for x in 0..width {
            let off = ((y * width + x) * 4) as usize;
            // Background scene gradient (top portrait/world region)
            let b = ((x * 255) / width) as u8;
            let g = ((y * 255) / height) as u8;
            let r = 40u8;
            bgra[off] = b;
            bgra[off + 1] = g;
            bgra[off + 2] = r;
            bgra[off + 3] = 255;

            // High-contrast alternating checkerboard inside target word region
            // around x in [768..960], y in [864..918] (normalized [0.40..0.50, 0.80..0.85]).
            if (768..960).contains(&x) && (864..918).contains(&y) {
                let stripe = ((x + y) % 2) == 0;
                let v = if stripe { 250 } else { 10 };
                bgra[off] = v;
                bgra[off + 1] = v;
                bgra[off + 2] = v;
                bgra[off + 3] = 255;
            }
        }
    }

    CaptureFrame {
        frame_id: 42,
        timestamp_ms: 1_000,
        source_mode: SourceMode::SubtitleWatch,
        monitor_id: "eDP-1".into(),
        dpi_scale: 1.5,
        screen_rect_px: ScreenRectPx::new(0, 0, width, height),
        width,
        height,
        bgra_bytes: bgra,
    }
}

fn sample_lookup_usurp() -> WordLookupResult {
    WordLookupResult {
        latency_ms: 1.4,
        surface: "usurp".into(),
        lemma: "usurp".into(),
        contextual_pos: "VERB".into(),
        morph_tag: "VB".into(),
        morph_note: None,
        ipa_us: Some("/juːˈzɜːrp/".into()),
        ipa_uk: Some("/juːˈzɜːp/".into()),
        lemma_ipa_us: Some("/juːˈzɜːrp/".into()),
        definitions: vec![WordDefinition {
            pos: "VERB".into(),
            zh: "篡夺；非法夺取（王位或权力）".into(),
            en: "seize power or a position illegally or by force".into(),
        }],
        frequency: WordFrequencyInfo {
            subtlex_zipf: Some(2.6),
            bnc_rank: 11500,
            frq_rank: 12000,
            collins: 2,
            oxford_core: false,
            tags: vec![],
        },
        classification: WordClassification {
            is_proper_noun: false,
            is_proper_noun_candidate: false,
            is_gaming_slang: false,
            lore_score: 0.0,
            i_plus_1_status: WordFamiliarityStatus::TargetIPlus1,
        },
        overlapping_mwes: vec![MweMatch {
            phrase_lower: "usurp the throne".into(),
            category: MweCategory::Collocation,
            separable: false,
            char_start: 21,
            char_end: 37,
            pos: Some("PHRASE".into()),
            ipa_us: None,
            translation_zh: "篡夺王位".into(),
            explanation_zh: None,
        }],
        register_tag: RegisterTag::LiteraryArchaic,
        tts_cache_key: "usurp-key".into(),
    }
}

fn sample_sentence_analysis() -> LexiGameSentenceAnalysis {
    LexiGameSentenceAnalysis {
        source_text: "I'll not allow you to usurp the throne of Stormveil.".into(),
        idiomatic_zh: "我绝不允许你篡夺史东薇尔的王位。".into(),
        literal_mapping: vec![LiteralMappingItem {
            en_span: "usurp the throne".into(),
            char_range: [22, 38],
            literal_zh: "篡夺王位".into(),
            syntactic_role: SyntacticRole::Predicate,
        }],
        syntactic_breakdown: SyntacticBreakdown {
            sentence_pattern_zh: "否定意志 + 不定式宾语补足语".into(),
            main_clause: MainClause {
                span: "I'll not allow you to usurp the throne".into(),
                subject: "I".into(),
                verb_phrase: "will not allow".into(),
                object_or_complement: Some("you to usurp the throne".into()),
            },
            subordinate_clauses: vec![SubordinateClause {
                clause_type: ClauseType::Infinitive,
                connector: Some("to".into()),
                span: "to usurp the throne of Stormveil".into(),
                modifies: Some("you".into()),
                function_zh: "宾语补足语".into(),
            }],
            tense_aspect_mood: TenseAspectMood {
                tense: "future".into(),
                aspect: "simple".into(),
                voice: GrammaticalVoice::Active,
                mood: GrammaticalMood::Indicative,
                explanation_zh: "古风否定语气 (I'll not...)".into(),
            },
            special_constructions: vec![SpecialConstruction {
                kind: SpecialConstructionKind::ArchaicSyntax,
                span: "I'll not".into(),
                explanation_zh: "省略 do 的古风/文学否定缩写。".into(),
            }],
        },
        collocations_and_chunks: vec![CollocationChunk {
            chunk: "usurp the throne".into(),
            lemma_form: "usurp the throne".into(),
            category: ChunkCategory::Collocation,
            meaning_zh: "篡夺王位".into(),
            usage_note_zh: "奇幻叙事常见搭配".into(),
        }],
        i_plus_1_notes: vec![IPlus1Note {
            target_item: "usurp".into(),
            item_type: IPlus1ItemType::Vocabulary,
            why_here_zh: "核心叙事动词，指非法篡位。".into(),
            register_tag: RegisterTag::LiteraryArchaic,
            cloze_hint_en: Some("seize power illegally".into()),
        }],
    }
}

#[test]
fn pure_rust_webp_screenshot_crop_roundtrip_and_bbox_blur() {
    let paths = temp_storage_paths("webp_roundtrip");
    let frame = synthetic_1920x1080_bgra_frame();

    // Crop the full 1920x1080 frame to verify <= 1280x720 downscaling AND target bbox projection.
    let target_frame_norm = NormalizedRect::new(0.40, 0.80, 0.10, 0.05);
    let saved_full = save_capture_crop_webp(&paths, &frame, None, Some(target_frame_norm)).unwrap();

    assert!(saved_full.width <= MAX_SCREENSHOT_WIDTH);
    assert!(saved_full.height <= MAX_SCREENSHOT_HEIGHT);
    assert_eq!(saved_full.width, 1280);
    assert_eq!(saved_full.height, 720);
    assert!(saved_full.absolute_path.exists());
    assert!(saved_full
        .relative_path
        .starts_with(&format!("media/screenshots/{}/", &saved_full.sha256[..2])));
    assert!(saved_full.relative_path.ends_with(".webp"));

    let file_bytes = std::fs::read(&saved_full.absolute_path).unwrap();
    assert_eq!(StoragePaths::sha256_hex(&file_bytes), saved_full.sha256);

    let decoded = load_webp_crop(&paths, &saved_full.relative_path).unwrap();
    assert_eq!(decoded.width(), 1280);
    assert_eq!(decoded.height(), 720);

    let rel_bbox: NormalizedRect =
        serde_json::from_str(saved_full.target_bbox_rel_json.as_deref().unwrap()).unwrap();
    assert!((rel_bbox.x - 0.40).abs() < 1e-4);
    assert!((rel_bbox.y - 0.80).abs() < 1e-4);

    // Blur ONLY target_bbox_rel -> outside pixels stay identical, inside pixels get smoothed!
    let masked = blur_target_bbox(&decoded, rel_bbox);
    assert_eq!(
        masked.get_pixel(50, 50),
        decoded.get_pixel(50, 50),
        "pixels outside target bbox must remain unblurred"
    );

    let inner_x = (0.45 * 1280.0) as u32;
    let inner_y = (0.825 * 720.0) as u32;
    let mut diff_count = 0usize;
    for dy in 0..10 {
        for dx in 0..10 {
            if masked.get_pixel(inner_x + dx, inner_y + dy)
                != decoded.get_pixel(inner_x + dx, inner_y + dy)
            {
                diff_count += 1;
            }
        }
    }
    assert!(diff_count > 0, "pixels inside target bbox must be blurred");

    // Also verify subtitle ROI crop projection.
    let roi = NormalizedRect::new(0.20, 0.70, 0.60, 0.25);
    let saved_roi =
        save_capture_crop_webp(&paths, &frame, Some(roi), Some(target_frame_norm)).unwrap();
    assert!(saved_roi.width <= MAX_SCREENSHOT_WIDTH);
    assert!(saved_roi.height <= MAX_SCREENSHOT_HEIGHT);
    let roi_rel = saved_roi.target_bbox_rel.unwrap();
    assert!((roi_rel.x - (0.40 - 0.20) / 0.60).abs() < 1e-2);
    assert!((roi_rel.y - (0.80 - 0.70) / 0.25).abs() < 1e-2);

    let _ = std::fs::remove_dir_all(&paths.root_dir);
}

#[test]
fn four_tier_progressive_hints_cloze_and_multi_context_rotation() {
    let sentence = "I'll not allow you to usurp the throne of Stormveil.";
    let start = sentence.find("usurp").unwrap();
    let end = start + "usurp".len();
    let cloze = build_cloze_masked_text(sentence, start, end).unwrap();
    assert_eq!(
        cloze,
        "I'll not allow you to {{c1::usurp}} the throne of Stormveil."
    );
    assert_eq!(extract_cloze_target(&cloze), Some("usurp"));
    assert_eq!(
        render_cloze_display_blank(&cloze),
        "I'll not allow you to [______] the throne of Stormveil."
    );

    let lookup = sample_lookup_usurp();
    let analysis = sample_sentence_analysis();
    let hints = extract_4_tier_hints(&lookup, Some(&analysis), sentence, start, end);
    assert!(hints.hint_tier0_struct.contains("VERB"));
    assert!(hints.hint_tier0_struct.contains("usurp the throne"));
    assert!(hints.hint_tier1_cue.contains("u____"));
    assert!(!hints.hint_tier1_cue.contains("usurp"));
    assert!(hints.context_sense_zh.contains("篡夺"));
    assert!(hints.clause_breakdown_json.is_some());

    // End-to-end save_cloze_card + 6 contexts (capped at 5) + rotation on reps >= 2.
    let mut engine = SlaEngine::open_in_memory().unwrap();
    let (card, primary_ctx) = engine
        .save_cloze_card(&SaveClozeCardRequest {
            game_id: "elden-ring",
            encounter_id: None,
            lookup: &lookup,
            item_type: ItemType::Word,
            sense_id: "default",
            prompt_type: PromptType::Cloze,
            sentence_text: sentence,
            target_char_start: start,
            target_char_end: end,
            sentence_analysis: Some(&analysis),
            screenshot_crop_path: Some("media/screenshots/ab/ab12.webp".into()),
            target_bbox_rel_json: Some(r#"{"x":0.4,"y":0.8,"w":0.1,"h":0.05}"#.into()),
            tts_audio_path: Some("media/audio/piper/usurp.wav".into()),
            tts_voice_key: Some("piper:en_US-lessac-medium".into()),
            is_primary: true,
            now_ms: 1_000,
        })
        .unwrap();

    // Test ClozeHintSession progressive disclosure & blur toggle.
    let mut session = ClozeHintSession::new(card.clone(), primary_ctx.clone());
    assert_eq!(session.revealed_tier(), 0);
    assert!(session.should_blur_target_bbox());
    assert!(session.visible_state().tier1_cue.is_none());
    assert!(session.visible_state().tier2_sense_zh.is_none());

    session.request_next_hint(); // Tier 1
    assert_eq!(session.revealed_tier(), 1);
    assert!(session.should_blur_target_bbox());
    assert!(session.visible_state().tier1_cue.is_some());
    assert_eq!(
        session.grading_policy().max_recommended_rating,
        ReviewRating::Good
    );

    session.reveal_answer(); // Tier 2
    assert_eq!(session.revealed_tier(), 2);
    assert!(!session.should_blur_target_bbox(), "Tier 2 unblurs crop");
    assert!(session.visible_state().tier2_sense_zh.is_some());
    assert_eq!(
        session.grading_policy().default_suggested_rating,
        ReviewRating::Again
    );

    session.expand_clause_breakdown(); // Tier 3
    assert_eq!(session.revealed_tier(), 3);
    assert!(session
        .visible_state()
        .tier3_clause_breakdown_json
        .is_some());

    // Attach 5 additional sentences (6 total attempted) -> verify max 5 contexts retained!
    for i in 2..=6 {
        let s = format!("Context {i}: none shall usurp the crown.");
        let st = s.find("usurp").unwrap();
        engine
            .store
            .attach_card_context(
                card.card_id,
                &NewCardContext {
                    encounter_id: None,
                    game_id: "elden-ring".into(),
                    sentence_text: s.clone(),
                    cloze_masked_text: build_cloze_masked_text(&s, st, st + 5).unwrap(),
                    target_span_start: st,
                    target_span_end: st + 5,
                    target_bbox_rel_json: None,
                    hint_tier0_struct: Some("(VERB)".into()),
                    hint_tier1_cue: Some("seize • u____".into()),
                    context_sense_zh: "篡夺".into(),
                    literal_gloss_zh: None,
                    register_tag: Some(RegisterTag::LiteraryArchaic),
                    pragmatic_note: None,
                    clause_breakdown_json: None,
                    screenshot_crop_path: None,
                    tts_audio_path: None,
                    tts_voice_key: None,
                    is_primary: false,
                    created_at: 1_000 + i as i64 * 100,
                },
            )
            .unwrap();
    }

    let contexts = engine.store.list_card_contexts(card.card_id).unwrap();
    assert_eq!(contexts.len(), 5, "card_contexts must cap at 5 per card");
    assert!(contexts
        .iter()
        .any(|c| c.context_id == primary_ctx.context_id));

    // When reps < 2, review selects primary context.
    let sel0 = engine
        .store
        .select_context_for_review(card.card_id)
        .unwrap()
        .unwrap();
    assert_eq!(sel0.context_id, primary_ctx.context_id);

    // Review 1 (reps becomes 1, still < 2)
    engine
        .submit_review(
            card.card_id,
            Some(sel0.context_id),
            ReviewRating::Good,
            0,
            Some(800),
            2_000,
            true,
        )
        .unwrap();
    let sel1 = engine
        .store
        .select_context_for_review(card.card_id)
        .unwrap()
        .unwrap();
    assert_eq!(sel1.context_id, primary_ctx.context_id);

    // Review 2 (reps becomes 2, graduates to Review) -> subsequent reviews rotate away from primary!
    engine
        .submit_review(
            card.card_id,
            Some(sel1.context_id),
            ReviewRating::Good,
            0,
            Some(800),
            2_000 + 10 * MIN_MS,
            true,
        )
        .unwrap();

    let sel2 = engine
        .store
        .select_context_for_review(card.card_id)
        .unwrap()
        .unwrap();
    assert_ne!(
        sel2.context_id, primary_ctx.context_id,
        "at reps >= 2, multi-context rotation must pick an unseen secondary context"
    );

    // Review 3 with sel2 -> next selection rotates to yet another unseen context!
    engine
        .submit_review(
            card.card_id,
            Some(sel2.context_id),
            ReviewRating::Good,
            0,
            Some(700),
            2_000 + 4 * DAY_MS,
            true,
        )
        .unwrap();
    let sel3 = engine
        .store
        .select_context_for_review(card.card_id)
        .unwrap()
        .unwrap();
    assert_ne!(sel3.context_id, primary_ctx.context_id);
    assert_ne!(sel3.context_id, sel2.context_id);
}
