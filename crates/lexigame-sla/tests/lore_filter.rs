use lexigame_sla::{
    tokenize_sentence_for_lore, IrtEvidence, ItemType, LoreEntityType, LoreFilter, LoreTokenInput,
    LoreUserStatus, NewEncounterEvent, NewLexicalItem, SlaEngine, SlaStore, SourceMode,
    WordFamiliarityStatus,
};

#[test]
fn lore_filter_handles_malenia_blade_and_preserves_real_english_blight() {
    let store = SlaStore::open_in_memory().unwrap();
    let filter = LoreFilter::new();
    let sentence =
        "Should you seek Malenia's Blade, heed my warning and ward off the creeping blight.";

    let decisions = filter
        .evaluate_sentence_text(&store, "elden-ring", sentence, 0.96, 1_000)
        .unwrap();

    let find_tok = |surface: &str| {
        decisions
            .iter()
            .find(|d| d.clean_surface.eq_ignore_ascii_case(surface))
            .unwrap_or_else(|| panic!("missing token {surface}"))
    };

    let malenia = find_tok("Malenia");
    assert!(malenia.is_lore, "Malenia's must be filtered as lore");
    assert!(malenia.lore_score >= 0.65);
    assert_eq!(malenia.status, WordFamiliarityStatus::ProperNounLore);

    // Stage 1 preservation: real English words ("Blade", "blight", "heed", "ward", "creeping")
    for real_word in [
        "Should", "seek", "Blade", "heed", "warning", "ward", "creeping", "blight",
    ] {
        let dec = find_tok(real_word);
        assert!(
            !dec.is_lore,
            "real English word '{real_word}' must NOT be stripped as fantasy lore"
        );
        assert!(!dec.is_oov);
    }

    // Also verify capitalized faction/title nouns: "The Tarnished sought the Covenant of Artorias."
    let title_decisions = filter
        .evaluate_sentence_text(
            &store,
            "elden-ring",
            "The Tarnished sought the Covenant of Artorias.",
            0.95,
            2_000,
        )
        .unwrap();
    let tarnished = title_decisions
        .iter()
        .find(|d| d.surface_norm == "tarnished")
        .unwrap();
    let covenant = title_decisions
        .iter()
        .find(|d| d.surface_norm == "covenant")
        .unwrap();
    let artorias = title_decisions
        .iter()
        .find(|d| d.surface_norm == "artorias")
        .unwrap();
    assert!(!tarnished.is_lore);
    assert!(!covenant.is_lore);
    assert!(artorias.is_lore);
}

#[test]
fn lore_filter_stage3_auto_promotes_oov_after_two_utterances() {
    let store = SlaStore::open_in_memory().unwrap();
    let filter = LoreFilter::new();

    // Utterance 1: OOV capitalized at k=0 ("Elphael") -> score 0.30 < 0.65, seen_count = 1 -> provisional.
    let d1 = filter
        .evaluate_sentence_text(&store, "elden-ring", "Elphael awaits.", 0.96, 1_000)
        .unwrap();
    let elphael1 = d1.iter().find(|d| d.surface_norm == "elphael").unwrap();
    assert!(!elphael1.is_lore);
    assert_eq!(elphael1.seen_count_in_game, 1);

    // Utterance 2: seen >= 2 across distinct utterances -> Stage 3 promotes to auto_filtered lore!
    let d2 = filter
        .evaluate_sentence_text(&store, "elden-ring", "Elphael endures.", 0.96, 2_000)
        .unwrap();
    let elphael2 = d2.iter().find(|d| d.surface_norm == "elphael").unwrap();
    assert!(elphael2.is_lore);
    assert_eq!(elphael2.seen_count_in_game, 2);

    let entry = store
        .get_game_lore("elden-ring", "elphael")
        .unwrap()
        .expect("persisted in game_lore_lexicon");
    assert_eq!(entry.user_status, LoreUserStatus::AutoFiltered);
    assert_eq!(entry.seen_count, 2);
}

#[test]
fn lore_filter_all_caps_guard_lowercase_penalty_and_ocr_artifact() {
    let store = SlaStore::open_in_memory().unwrap();
    let filter = LoreFilter::new();

    // All-caps UI line (>60% uppercase tokens): should NOT assign +0.45 TitleCase boost.
    let caps = filter
        .evaluate_sentence_text(&store, "demo-game", "ENTER XYZZY DUNGEON", 0.95, 1_000)
        .unwrap();
    let xyzzy_caps = caps.iter().find(|d| d.surface_norm == "xyzzy").unwrap();
    assert!(
        xyzzy_caps.lore_score < 0.65,
        "all-caps shouting should suppress TitleCase lore boost"
    );

    // Lowercase prior occurrence (-0.35 penalty) suppresses false lore flagging.
    store
        .record_encounter_event(&NewEncounterEvent {
            session_id: None,
            game_id: "sci-fi-game".into(),
            capture_mode: SourceMode::SubtitleWatch,
            raw_sentence: "the zorblax glowed softly".into(),
            translated_zh: None,
            clause_breakdown_json: None,
            register_tag: None,
            i_plus_1_status: None,
            sentence_coverage: None,
            dwell_ms: 2_000,
            was_full_translated: false,
            screenshot_path: None,
            screenshot_sha256: None,
            roi_bbox_json: None,
            ocr_confidence: Some(0.95),
            created_at: 1_500,
        })
        .unwrap();
    let lowered = filter
        .evaluate_sentence_text(&store, "sci-fi-game", "Find Zorblax now.", 0.95, 2_000)
        .unwrap();
    let zorblax = lowered
        .iter()
        .find(|d| d.surface_norm == "zorblax")
        .unwrap();
    assert!(
        !zorblax.is_lore,
        "prior lowercase sighting should apply -0.35 penalty (score={})",
        zorblax.lore_score
    );

    // OCR artifact suspect: ocr_confidence < 0.72 and Levenshtein <= 1 from core English ("should").
    let ocr_tokens = tokenize_sentence_for_lore("You shoulx flee", 0.61);
    let ocr_dec = filter
        .evaluate_tokens(&store, "sci-fi-game", &ocr_tokens, 3_000)
        .unwrap();
    let suspect = ocr_dec.iter().find(|d| d.surface_norm == "shoulx").unwrap();
    assert!(suspect.is_ocr_artifact_suspect);
    assert_eq!(suspect.status, WordFamiliarityStatus::OcrArtifactSuspect);
    assert!(!suspect.is_lore);
}

#[test]
fn lore_filter_stage4_overrides_and_retroactive_irt_undo() {
    let mut engine = SlaEngine::open_in_memory().unwrap();
    let session = engine
        .store
        .start_learning_session("elden-ring", Some("Elden Ring"), Some(4.0), 1_000)
        .unwrap();

    // Suppose user clicks an OOV lore token "khorinis" before it was filtered, lowering/shifting theta.
    let item = engine
        .store
        .upsert_lexical_item(&NewLexicalItem {
            lemma: "khorinis".into(),
            surface_display: "Khorinis".into(),
            item_type: ItemType::Word,
            pos: "NOUN".into(),
            ipa: None,
            zipf_score: Some(2.2),
            bnc_coca_band: None,
            cefr_level: None,
            is_oxford_3k: false,
            is_oxford_5k: false,
            dict_payload_json: None,
            now_ms: 1_100,
        })
        .unwrap();
    let theta_before = engine.store.get_user_profile().unwrap().theta_zipf;

    let mut profile = engine.store.get_user_profile().unwrap();
    let delta = engine
        .irt
        .update_profile(
            &mut profile,
            &IrtEvidence::ClickedLookup {
                session_id: Some(session.session_id),
                item_id: item.item_id,
                zipf_score: 2.2,
                is_lore: false,
                ocr_confidence: 0.95,
            },
            1_200,
        )
        .unwrap();
    engine.store.update_user_profile(&profile).unwrap();
    assert!(engine.store.get_user_profile().unwrap().theta_zipf > theta_before);

    // Stage 4 ignore_lore marks both "Khorinis" and "Khorinis's" as ignored_lore.
    engine
        .lore_filter
        .override_ignore_lore(
            &engine.store,
            "elden-ring",
            "Khorinis's",
            LoreEntityType::Place,
            1_300,
        )
        .unwrap();
    let decs = engine
        .lore_filter
        .evaluate_sentence_text(
            &engine.store,
            "elden-ring",
            "Khorinis's gates and Khorinis harbor.",
            0.95,
            1_400,
        )
        .unwrap();
    assert!(decs
        .iter()
        .all(|d| d.surface_norm != "khorinis" || d.is_lore));
    assert_eq!(
        decs.iter()
            .find(|d| d.surface_norm == "khorinis")
            .unwrap()
            .user_override,
        Some(LoreUserStatus::IgnoredLore)
    );

    // Also verify SlaEngine::ignore_lore retroactively undoes pending lookup delta.
    let mut engine2 = SlaEngine::open_in_memory().unwrap();
    let base_theta = engine2.store.get_user_profile().unwrap().theta_zipf;
    let lookup = lexigame_types::WordLookupResult {
        latency_ms: 1.0,
        surface: "Malenia's".into(),
        lemma: "malenia".into(),
        contextual_pos: "NOUN".into(),
        morph_tag: "NNP".into(),
        morph_note: None,
        ipa_us: None,
        ipa_uk: None,
        lemma_ipa_us: None,
        definitions: vec![],
        frequency: lexigame_types::WordFrequencyInfo {
            subtlex_zipf: Some(2.0),
            ..Default::default()
        },
        classification: lexigame_types::WordClassification {
            is_proper_noun: false,
            is_proper_noun_candidate: true,
            is_gaming_slang: false,
            lore_score: 0.4,
            i_plus_1_status: WordFamiliarityStatus::RarePlus2,
        },
        overlapping_mwes: vec![],
        register_tag: lexigame_types::RegisterTag::Everyday,
        tts_cache_key: "k".into(),
    };
    let (_, d) = engine2
        .record_word_lookup(None, None, "elden-ring", &lookup, 0, 9, 0.95, 2, 2_000)
        .unwrap();
    assert!(d.is_some());
    assert!(engine2.store.get_user_profile().unwrap().theta_zipf > base_theta);

    let reverted = engine2
        .ignore_lore("elden-ring", "Malenia's", LoreEntityType::Person, 2_100)
        .unwrap();
    assert!(reverted);
    assert!((engine2.store.get_user_profile().unwrap().theta_zipf - base_theta).abs() < 1e-5);

    // Stage 4 accepted_vocab restores an auto-filtered token.
    engine2
        .lore_filter
        .override_accept_vocab(&engine2.store, "elden-ring", "Malenia", 2_200)
        .unwrap();
    let accepted = engine2
        .lore_filter
        .evaluate_tokens(
            &engine2.store,
            "elden-ring",
            &[LoreTokenInput {
                raw_text: "Malenia".into(),
                char_start: 0,
                char_end: 7,
                ocr_confidence: 0.95,
                is_in_standard_lexicon: Some(false),
                zipf_score: None,
                lemma_hint: None,
                is_gaming_slang: false,
            }],
            2_300,
        )
        .unwrap();
    assert!(!accepted[0].is_lore);
    assert_eq!(
        accepted[0].user_override,
        Some(LoreUserStatus::AcceptedVocab)
    );
    let _ = delta;
}
