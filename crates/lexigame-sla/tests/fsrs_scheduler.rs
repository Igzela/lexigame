use lexigame_sla::{
    CardState, FsrsScheduler, HintGradingPolicy, ItemType, NewLexicalItem, OptimizationOutcome,
    PromptType, ReviewRating, SentenceLexicalUnit, SlaEngine, SourceMode, DAY_MS,
    FSRS5_DEFAULT_WEIGHTS, MIN_MS,
};

#[test]
fn fsrs5_intervals_forgetting_curve_and_lapses() {
    let scheduler = FsrsScheduler::new(&FSRS5_DEFAULT_WEIGHTS, 0.90).unwrap();

    // Verify FSRS-5 power-law forgetting curve satisfies R(S, S) = 0.90.
    let r_at_s = scheduler.retrievability(10.0, 5.0, 10.0);
    assert!(
        (r_at_s - 0.90).abs() < 1e-4,
        "expected R(S, S) == 0.90, got {r_at_s}"
    );

    let mut engine = SlaEngine::open_in_memory().unwrap();
    let item = engine
        .store
        .upsert_lexical_item(&NewLexicalItem {
            lemma: "heed".into(),
            surface_display: "heed".into(),
            item_type: ItemType::Word,
            pos: "VERB".into(),
            ipa: Some("/hiːd/".into()),
            zipf_score: Some(3.4),
            bnc_coca_band: Some(6),
            cefr_level: Some("B2".into()),
            is_oxford_3k: false,
            is_oxford_5k: true,
            dict_payload_json: None,
            now_ms: 1_000,
        })
        .unwrap();

    let (card, _) = engine
        .store
        .create_or_get_fsrs_card(item.item_id, "default", PromptType::Cloze, 1_000)
        .unwrap();
    assert_eq!(card.state, CardState::New);

    // Preview on New card: stability growth order Again < Hard < Good < Easy.
    let preview_new = scheduler.preview_outcomes(&card, 1_000).unwrap();
    assert!(preview_new.again.stability < preview_new.hard.stability);
    assert!(preview_new.hard.stability < preview_new.good.stability);
    assert!(preview_new.good.stability < preview_new.easy.stability);
    assert_eq!(preview_new.easy.next_state, CardState::Review);
    assert!(preview_new.easy.scheduled_days >= 10);

    // Review 1 (New -> Good): enters Learning (+10m), stability = w2 (~3.173).
    let t1 = 10_000;
    let r1 = engine
        .submit_review(
            card.card_id,
            None,
            ReviewRating::Good,
            0,
            Some(900),
            t1,
            true,
        )
        .unwrap();
    assert_eq!(r1.updated_card.state, CardState::Learning);
    assert_eq!(r1.updated_card.reps, 1);
    assert_eq!(r1.updated_card.lapses, 0);
    assert_eq!(r1.updated_card.scheduled_days, 0);
    assert!((r1.updated_card.stability - FSRS5_DEFAULT_WEIGHTS[2] as f64).abs() < 0.05);

    // Review 2 (same-day Learning -> Good): exercises FSRS-5 w17/w18 S'_short and graduates to Review.
    let t2 = t1 + 10 * MIN_MS;
    let r2 = engine
        .submit_review(
            card.card_id,
            None,
            ReviewRating::Good,
            0,
            Some(800),
            t2,
            true,
        )
        .unwrap();
    assert_eq!(r2.updated_card.state, CardState::Review);
    assert_eq!(r2.updated_card.reps, 2);
    assert!(r2.updated_card.scheduled_days >= 3);
    assert!(r2.updated_card.stability > r1.updated_card.stability);

    // Review 3 (after scheduled interval -> Good): stability grows further.
    let t3 = t2 + (r2.updated_card.scheduled_days as i64) * DAY_MS;
    let r3 = engine
        .submit_review(
            card.card_id,
            None,
            ReviewRating::Good,
            0,
            Some(750),
            t3,
            true,
        )
        .unwrap();
    assert_eq!(r3.updated_card.state, CardState::Review);
    assert_eq!(r3.updated_card.reps, 3);
    assert!(r3.updated_card.scheduled_days > r2.updated_card.scheduled_days);
    assert!(r3.updated_card.stability > r2.updated_card.stability);

    // Review 4 (Review -> Again): lapses increments, enters Relearning, stability drops.
    let t4 = t3 + 5 * DAY_MS;
    let r4 = engine
        .submit_review(
            card.card_id,
            None,
            ReviewRating::Again,
            0,
            Some(1500),
            t4,
            true,
        )
        .unwrap();
    assert_eq!(r4.updated_card.state, CardState::Relearning);
    assert_eq!(r4.updated_card.lapses, 1);
    assert_eq!(r4.updated_card.scheduled_days, 0);
    assert!(r4.updated_card.stability < r3.updated_card.stability);

    let logs = engine.store.list_review_logs(Some(card.card_id)).unwrap();
    assert_eq!(logs.len(), 4);
    assert_eq!(logs[0].state_before, CardState::New);
    assert_eq!(logs[3].state_before, CardState::Review);
}

#[test]
fn hint_capped_fsrs_grading_guard_enforces_tier_caps() {
    let p0 = HintGradingPolicy::for_hint_tier(0);
    assert!(!p0.is_capped);
    assert_eq!(p0.max_recommended_rating, ReviewRating::Easy);
    assert_eq!(p0.default_suggested_rating, ReviewRating::Good);
    assert_eq!(p0.clamp_rating(ReviewRating::Easy), ReviewRating::Easy);

    let p1 = HintGradingPolicy::for_hint_tier(1);
    assert!(p1.is_capped);
    assert_eq!(p1.default_suggested_rating, ReviewRating::Hard);
    assert_eq!(p1.max_recommended_rating, ReviewRating::Good);
    assert!(!p1.allowed_ratings.contains(&ReviewRating::Easy));
    assert_eq!(p1.clamp_rating(ReviewRating::Easy), ReviewRating::Good);

    let p2 = HintGradingPolicy::for_hint_tier(2);
    assert!(p2.is_capped);
    assert_eq!(p2.default_suggested_rating, ReviewRating::Again);
    assert_eq!(p2.max_recommended_rating, ReviewRating::Again);
    assert_eq!(p2.clamp_rating(ReviewRating::Easy), ReviewRating::Again);
    assert_eq!(p2.clamp_rating(ReviewRating::Good), ReviewRating::Again);

    let mut engine = SlaEngine::open_in_memory().unwrap();
    let item = engine
        .store
        .upsert_lexical_item(&NewLexicalItem {
            lemma: "beseech".into(),
            surface_display: "beseech".into(),
            item_type: ItemType::Word,
            pos: "VERB".into(),
            ipa: None,
            zipf_score: Some(2.9),
            bnc_coca_band: Some(11),
            cefr_level: Some("C1".into()),
            is_oxford_3k: false,
            is_oxford_5k: false,
            dict_payload_json: None,
            now_ms: 1_000,
        })
        .unwrap();
    let (card, _) = engine
        .store
        .create_or_get_fsrs_card(item.item_id, "default", PromptType::Cloze, 1_000)
        .unwrap();

    // User requests Easy after Tier 1 hint -> capped to Good and recorded with max_hint_tier_used=1.
    let t1 = engine
        .submit_review(
            card.card_id,
            None,
            ReviewRating::Easy,
            1,
            Some(1_100),
            2_000,
            true,
        )
        .unwrap();
    assert_eq!(t1.effective_rating, ReviewRating::Good);
    assert_eq!(t1.review_log.rating, ReviewRating::Good);
    assert_eq!(t1.review_log.max_hint_tier_used, 1);

    // User requests Good after Tier 2 reveal -> capped to Again and recorded with max_hint_tier_used=2.
    let t2 = engine
        .submit_review(
            card.card_id,
            None,
            ReviewRating::Good,
            2,
            Some(2_000),
            2_000 + 10 * MIN_MS,
            true,
        )
        .unwrap();
    assert_eq!(t2.effective_rating, ReviewRating::Again);
    assert_eq!(t2.review_log.rating, ReviewRating::Again);
    assert_eq!(t2.review_log.max_hint_tier_used, 2);
}

#[test]
fn passive_encounters_never_mutate_fsrs_stability_or_difficulty() {
    let mut engine = SlaEngine::open_in_memory().unwrap();
    let item = engine
        .store
        .upsert_lexical_item(&NewLexicalItem {
            lemma: "blight".into(),
            surface_display: "blight".into(),
            item_type: ItemType::Word,
            pos: "NOUN".into(),
            ipa: Some("/blaɪt/".into()),
            zipf_score: Some(3.2),
            bnc_coca_band: Some(8),
            cefr_level: Some("C1".into()),
            is_oxford_3k: false,
            is_oxford_5k: false,
            dict_payload_json: None,
            now_ms: 1_000,
        })
        .unwrap();

    let (card, _) = engine
        .store
        .create_or_get_fsrs_card(item.item_id, "default", PromptType::Cloze, 1_000)
        .unwrap();
    engine
        .submit_review(
            card.card_id,
            None,
            ReviewRating::Easy,
            0,
            Some(600),
            2_000,
            true,
        )
        .unwrap();

    let before_card = engine.store.get_fsrs_card(card.card_id).unwrap().unwrap();
    let before_logs = engine.store.count_review_logs().unwrap();
    assert_eq!(before_logs, 1);

    // Simulate 10 passive sightings of "blight" in live subtitles.
    for i in 0..10 {
        let now = 10_000 + i * 5_000;
        engine
            .record_passive_encounter(
                None,
                "elden-ring",
                SourceMode::SubtitleWatch,
                "Beware the creeping blight.",
                &[SentenceLexicalUnit {
                    canonical_key: "blight".into(),
                    surface: "blight".into(),
                    char_start: 20,
                    char_end: 26,
                    is_lore: false,
                    is_ocr_artifact: false,
                    zipf_score: Some(3.2),
                    is_oxford_3k: false,
                    is_oxford_5k: false,
                    user_known_override: false,
                    fsrs_card: Some(before_card.clone()),
                    seen_count: i as u32 + 1,
                }],
                3_000,
                false,
                false,
                0.96,
                now,
            )
            .unwrap();
    }

    let after_card = engine.store.get_fsrs_card(card.card_id).unwrap().unwrap();
    let after_logs = engine.store.count_review_logs().unwrap();
    assert_eq!(
        after_card, before_card,
        "passive encounters must NEVER mutate fsrs_cards"
    );
    assert_eq!(
        after_logs, before_logs,
        "passive encounters must NEVER write fsrs_review_logs"
    );
}

#[test]
fn optimize_fsrs_parameters_gates_below_200_and_runs_at_200() {
    let mut engine = SlaEngine::open_in_memory().unwrap();

    // Create 50 cards and generate 199 authentic review logs (below 200 threshold).
    let mut cards = Vec::new();
    for idx in 0..50 {
        let item = engine
            .store
            .upsert_lexical_item(&NewLexicalItem {
                lemma: format!("word{idx}"),
                surface_display: format!("word{idx}"),
                item_type: ItemType::Word,
                pos: "NOUN".into(),
                ipa: None,
                zipf_score: Some(3.5),
                bnc_coca_band: None,
                cefr_level: None,
                is_oxford_3k: false,
                is_oxford_5k: false,
                dict_payload_json: None,
                now_ms: 1_000,
            })
            .unwrap();
        let (card, _) = engine
            .store
            .create_or_get_fsrs_card(item.item_id, "default", PromptType::Cloze, 1_000)
            .unwrap();
        cards.push(card.card_id);
    }

    let mut log_count = 0usize;
    let base_ts = 1_000_000_000i64;
    for round in 0..4 {
        for (idx, &cid) in cards.iter().enumerate() {
            if log_count == 199 {
                break;
            }
            let card = engine.store.get_fsrs_card(cid).unwrap().unwrap();
            let ts = base_ts + (round as i64) * 5 * DAY_MS + (idx as i64) * 1_000;
            let rating = if (idx + round) % 5 == 0 && card.state == CardState::Review {
                ReviewRating::Again
            } else if round == 0 {
                ReviewRating::Easy
            } else {
                ReviewRating::Good
            };
            engine
                .submit_review(cid, None, rating, 0, Some(700), ts, true)
                .unwrap();
            log_count += 1;
        }
    }
    assert_eq!(engine.store.count_review_logs().unwrap(), 199);

    let below_200 = engine.optimize_parameters(base_ts + 30 * DAY_MS).unwrap();
    assert_eq!(
        below_200,
        OptimizationOutcome::InsufficientData {
            current_logs: 199,
            required_logs: 200
        }
    );

    // Add the 200th review log -> optimization executes and persists personalized params.
    let last_cid = *cards.last().unwrap();
    let ts_200 = base_ts + 4 * 5 * DAY_MS;
    engine
        .submit_review(
            last_cid,
            None,
            ReviewRating::Good,
            0,
            Some(650),
            ts_200,
            true,
        )
        .unwrap();
    assert_eq!(engine.store.count_review_logs().unwrap(), 200);

    let outcome = engine.optimize_parameters(ts_200 + 1_000).unwrap();
    match outcome {
        OptimizationOutcome::Optimized {
            params,
            params_version,
            logs_used,
        } => {
            assert_eq!(logs_used, 200);
            assert_eq!(params_version, 6);
            assert_eq!(params.len(), 21);
            assert!(params.iter().all(|p| p.is_finite()));

            let profile = engine.store.get_user_profile().unwrap();
            assert_eq!(profile.fsrs_params, params);
            assert_eq!(profile.fsrs_params_version, 6);
            assert!(FsrsScheduler::from_profile(&profile).is_ok());
        }
        other => panic!("expected Optimized outcome at 200 logs, got {other:?}"),
    }
}
