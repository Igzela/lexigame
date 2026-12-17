use std::sync::atomic::{AtomicU64, Ordering};

use lexigame_sla::{
    GameplayHintMode, InteractionType, ItemType, NewEncounterEvent, NewEncounterToken,
    NewLexicalItem, PromptType, SlaStore, SourceMode, StoragePaths, FSRS5_DEFAULT_WEIGHTS,
};
use rusqlite::Connection;

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

fn temp_storage_paths(tag: &str) -> StoragePaths {
    let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "lexigame_sla_test_{tag}_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    StoragePaths::from_root(dir)
}

#[test]
fn sqlite_wal_9_tables_and_user_profile_defaults() {
    let paths = temp_storage_paths("wal_ddl");
    let store = SlaStore::open(&paths).expect("open SlaStore");

    assert!(paths.user_db_path().exists(), "lexigame.db must exist");

    let (journal_mode, foreign_keys) = store.pragma_status().expect("pragma_status");
    assert_eq!(journal_mode.to_lowercase(), "wal");
    assert!(foreign_keys, "PRAGMA foreign_keys must be ON");

    // Verify all 9 DDL tables and 5 indexes exist.
    let conn = Connection::open(paths.user_db_path()).unwrap();
    let expected_tables = [
        "user_profile",
        "lexical_items",
        "game_lore_lexicon",
        "learning_sessions",
        "encounter_events",
        "encounter_tokens",
        "fsrs_cards",
        "card_contexts",
        "fsrs_review_logs",
    ];
    for table in expected_tables {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "missing table {table}");
    }

    let expected_indexes = [
        "idx_fsrs_cards_due",
        "idx_encounter_events_game",
        "idx_encounter_tokens_item",
        "idx_lore_lookup",
        "idx_review_logs_card",
    ];
    for idx in expected_indexes {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                [idx],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "missing index {idx}");
    }

    let profile = store.get_user_profile().expect("default user_profile");
    assert!((profile.theta_zipf - 4.00).abs() < 1e-6);
    assert!((profile.theta_sigma - 0.85).abs() < 1e-6);
    assert_eq!(profile.cefr_estimate, "B1");
    assert!((profile.desired_retention - 0.90).abs() < 1e-6);
    assert_eq!(profile.fsrs_params_version, 5);
    assert_eq!(profile.fsrs_params.as_slice(), &FSRS5_DEFAULT_WEIGHTS);
    assert_eq!(profile.gameplay_hint_mode, GameplayHintMode::FlowInstant);
    assert_eq!(profile.daily_review_cap, 30);

    let _ = std::fs::remove_dir_all(&paths.root_dir);
}

#[test]
fn recurring_encounter_nudge_triggers_at_3_encounters_and_clears_on_save() {
    let store = SlaStore::open_in_memory().unwrap();
    let s1 = store
        .start_learning_session("elden-ring", Some("Elden Ring"), Some(3.8), 1_000)
        .unwrap();
    let s2 = store
        .start_learning_session("elden-ring", Some("Elden Ring"), Some(3.8), 2_000)
        .unwrap();

    let item = store
        .upsert_lexical_item(&NewLexicalItem {
            lemma: "usurp".into(),
            surface_display: "usurp".into(),
            item_type: ItemType::Word,
            pos: "VERB".into(),
            ipa: Some("/juːˈzɜːrp/".into()),
            zipf_score: Some(2.6),
            bnc_coca_band: Some(12),
            cefr_level: Some("C2".into()),
            is_oxford_3k: false,
            is_oxford_5k: false,
            dict_payload_json: None,
            now_ms: 1_000,
        })
        .unwrap();

    for (idx, (sid, sentence, ts)) in [
        (s1.session_id, "Do not dare usurp the throne.", 1_100),
        (s1.session_id, "He tried to usurp power.", 1_200),
    ]
    .into_iter()
    .enumerate()
    {
        let eid = store
            .record_encounter_event(&NewEncounterEvent {
                session_id: Some(sid),
                game_id: "elden-ring".into(),
                capture_mode: SourceMode::SubtitleWatch,
                raw_sentence: sentence.into(),
                translated_zh: None,
                clause_breakdown_json: None,
                register_tag: None,
                i_plus_1_status: None,
                sentence_coverage: None,
                dwell_ms: 2_500,
                was_full_translated: false,
                screenshot_path: None,
                screenshot_sha256: None,
                roi_bbox_json: None,
                ocr_confidence: Some(0.95),
                created_at: ts,
            })
            .unwrap();
        store
            .record_encounter_token(&NewEncounterToken {
                encounter_id: eid,
                item_id: item.item_id,
                surface_form: "usurp".into(),
                char_start: 10,
                char_end: 15,
                interaction_type: InteractionType::PassiveSeen,
                hint_tier_reached: 0,
                created_at: ts + idx as i64,
            })
            .unwrap();
    }

    // Only 2 passive encounters -> no nudge yet.
    assert!(store.detect_recurring_nudges(3).unwrap().is_empty());

    // 3rd encounter in session 2 triggers the recurring nudge!
    let eid3 = store
        .record_encounter_event(&NewEncounterEvent {
            session_id: Some(s2.session_id),
            game_id: "elden-ring".into(),
            capture_mode: SourceMode::CursorSnip,
            raw_sentence: "None may usurp the Golden Order.".into(),
            translated_zh: None,
            clause_breakdown_json: None,
            register_tag: None,
            i_plus_1_status: None,
            sentence_coverage: None,
            dwell_ms: 3_000,
            was_full_translated: false,
            screenshot_path: None,
            screenshot_sha256: None,
            roi_bbox_json: None,
            ocr_confidence: Some(0.97),
            created_at: 2_500,
        })
        .unwrap();
    store
        .record_encounter_token(&NewEncounterToken {
            encounter_id: eid3,
            item_id: item.item_id,
            surface_form: "usurp".into(),
            char_start: 9,
            char_end: 14,
            interaction_type: InteractionType::PassiveSeen,
            hint_tier_reached: 0,
            created_at: 2_500,
        })
        .unwrap();

    let nudges = store.detect_recurring_nudges(3).unwrap();
    assert_eq!(nudges.len(), 1);
    assert_eq!(nudges[0].lemma, "usurp");
    assert_eq!(nudges[0].distinct_encounters, 3);
    assert_eq!(nudges[0].distinct_sessions, 2);
    assert_eq!(
        nudges[0].latest_sentence.as_deref(),
        Some("None may usurp the Golden Order.")
    );

    // Saving an FSRS card removes it from unsaved nudges.
    store
        .create_or_get_fsrs_card(item.item_id, "default", PromptType::Cloze, 2_600)
        .unwrap();
    assert!(store.detect_recurring_nudges(3).unwrap().is_empty());
}
