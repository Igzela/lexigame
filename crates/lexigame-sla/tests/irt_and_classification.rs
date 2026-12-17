use lexigame_sla::{
    cefr_prior, diagnostic_probe_items, know_probability, required_passive_dwell_ms,
    score_diagnostic_probe, CardState, DiagnosticResponse, FsrsCard, FsrsScheduler, IrtEstimator,
    IrtEvidence, PromptType, SentenceIPlus1Status, SentenceLexicalUnit, UserProfile,
    FSRS5_DEFAULT_WEIGHTS, SIGMA_MAX, SIGMA_MIN, THETA_MAX, THETA_MIN,
};

#[test]
fn irt_logistic_formula_matches_spec_exact_points() {
    let theta = 3.8;
    assert!((know_probability(3.8, theta) - 0.50).abs() < 1e-6);
    assert!((know_probability(5.0, theta) - 0.93339).abs() < 1e-4);
    assert!((know_probability(2.6, theta) - 0.06661).abs() < 1e-4);
}

#[test]
fn diagnostic_probe_and_cefr_priors() {
    let probe = diagnostic_probe_items();
    assert_eq!(probe.len(), 26);
    assert_eq!(probe.iter().filter(|i| !i.is_foil).count(), 24);
    assert_eq!(probe.iter().filter(|i| i.is_foil).count(), 2);

    // B2 learner: knows strata >= 3.9, does not know <= 3.4, 0 foils claimed.
    let b2_responses: Vec<DiagnosticResponse> = probe
        .iter()
        .map(|item| DiagnosticResponse {
            word: item.word.to_string(),
            known: !item.is_foil && item.target_zipf >= 3.9,
        })
        .collect();
    let b2_score = score_diagnostic_probe(&b2_responses).unwrap();
    assert!((b2_score.theta_zipf - 3.65).abs() < 0.25);
    assert!((b2_score.theta_sigma - 0.35).abs() < 1e-6);
    assert_eq!(b2_score.cefr_estimate, "B2");
    assert_eq!(b2_score.foils_claimed_known, 0);

    // Same real answers, but falsely claims both foils -> higher (more conservative) theta & wider sigma.
    let overclaim_responses: Vec<DiagnosticResponse> = probe
        .iter()
        .map(|item| DiagnosticResponse {
            word: item.word.to_string(),
            known: item.is_foil || item.target_zipf >= 3.9,
        })
        .collect();
    let overclaim_score = score_diagnostic_probe(&overclaim_responses).unwrap();
    assert!(overclaim_score.theta_zipf > b2_score.theta_zipf);
    assert!(overclaim_score.theta_sigma > b2_score.theta_sigma);
    assert_eq!(overclaim_score.foils_claimed_known, 2);

    // Verify CEFR priors.
    assert_eq!(cefr_prior("A2").unwrap(), (4.8, 0.85, "A2"));
    assert_eq!(cefr_prior("B1").unwrap(), (4.2, 0.85, "B1"));
    assert_eq!(cefr_prior("B2").unwrap(), (3.7, 0.85, "B2"));
    assert_eq!(cefr_prior("C1").unwrap(), (3.1, 0.85, "C1"));
    assert_eq!(cefr_prior("C2").unwrap(), (2.5, 0.85, "C2"));
}

#[test]
fn online_irt_update_direction_guards_and_bounds() {
    let mut irt = IrtEstimator::new();
    let mut profile = UserProfile {
        theta_zipf: 3.8,
        theta_sigma: 0.85,
        ..Default::default()
    };

    // 1. Explicit ClickedLookup (y=0, w=1.0) on Zipf 4.5 word -> theta INCREASES (moves toward easier band).
    let d1 = irt
        .update_profile(
            &mut profile,
            &IrtEvidence::ClickedLookup {
                session_id: Some(7),
                item_id: 101,
                zipf_score: 4.5,
                is_lore: false,
                ocr_confidence: 0.95,
            },
            1_000,
        )
        .expect("lookup update should fire");
    assert!(d1.theta_after > d1.theta_before);
    assert!(d1.sigma_after < d1.sigma_before);

    // Repeat lookup of same item_id in same session -> blocked by 1-per-session cap.
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::ClickedLookup {
                session_id: Some(7),
                item_id: 101,
                zipf_score: 4.5,
                is_lore: false,
                ocr_confidence: 0.95,
            },
            1_100,
        )
        .is_none());

    // Low OCR confidence or lore -> blocked.
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::ClickedLookup {
                session_id: Some(7),
                item_id: 102,
                zipf_score: 4.5,
                is_lore: false,
                ocr_confidence: 0.60,
            },
            1_200,
        )
        .is_none());
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::MarkedKnown {
                zipf_score: 2.5,
                is_lore: true,
            },
            1_250,
        )
        .is_none());

    // 2. MarkedKnown (y=1, w=1.0) on Zipf 2.8 word -> theta DECREASES (moves toward rarer vocabulary).
    let before_mk = profile.theta_zipf;
    let d2 = irt
        .update_profile(
            &mut profile,
            &IrtEvidence::MarkedKnown {
                zipf_score: 2.8,
                is_lore: false,
            },
            1_300,
        )
        .expect("marked known should fire");
    assert!(d2.theta_after < before_mk);

    // 3. FsrsAgain guard: Learning blocked, Review accepted (theta increases).
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::FsrsAgain {
                card_state_before: CardState::Learning,
                zipf_score: 3.4,
                is_lore: false,
            },
            1_400,
        )
        .is_none());
    let d3 = irt
        .update_profile(
            &mut profile,
            &IrtEvidence::FsrsAgain {
                card_state_before: CardState::Review,
                zipf_score: 3.4,
                is_lore: false,
            },
            1_500,
        )
        .expect("Review Again should update");
    assert!(d3.theta_after > d3.theta_before);

    // 4. FsrsGoodOrEasy guard: requires reps >= 2 && scheduled_days >= 3.
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::FsrsGoodOrEasy {
                reps_after: 1,
                scheduled_days_after: 5,
                zipf_score: 3.0,
                is_lore: false,
            },
            1_600,
        )
        .is_none());
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::FsrsGoodOrEasy {
                reps_after: 2,
                scheduled_days_after: 2,
                zipf_score: 3.0,
                is_lore: false,
            },
            1_650,
        )
        .is_none());
    let d4 = irt
        .update_profile(
            &mut profile,
            &IrtEvidence::FsrsGoodOrEasy {
                reps_after: 2,
                scheduled_days_after: 4,
                zipf_score: 3.0,
                is_lore: false,
            },
            1_700,
        )
        .expect("graduated Good/Easy should update");
    assert!(d4.theta_after < d4.theta_before);

    // 5. PassiveSighting strict dwell gate.
    assert_eq!(required_passive_dwell_ms(8), 1500);
    assert_eq!(required_passive_dwell_ms(20), 2400);
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::PassiveSighting {
                zipf_score: 4.0,
                is_lore: false,
                ocr_confidence: 0.92,
                dwell_ms: 900, // too short
                token_count: 8,
                was_fast_skipped: false,
                was_full_translated: false,
            },
            1_800,
        )
        .is_none());
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::PassiveSighting {
                zipf_score: 4.0,
                is_lore: false,
                ocr_confidence: 0.92,
                dwell_ms: 2_500,
                token_count: 8,
                was_fast_skipped: false,
                was_full_translated: true, // user requested full sentence translation -> blocked
            },
            1_850,
        )
        .is_none());
    let too_rare_zipf = profile.theta_zipf - 1.5;
    assert!(irt
        .update_profile(
            &mut profile,
            &IrtEvidence::PassiveSighting {
                zipf_score: too_rare_zipf, // too rare -> blocked
                is_lore: false,
                ocr_confidence: 0.92,
                dwell_ms: 2_500,
                token_count: 8,
                was_fast_skipped: false,
                was_full_translated: false,
            },
            1_875,
        )
        .is_none());
    let d5 = irt
        .update_profile(
            &mut profile,
            &IrtEvidence::PassiveSighting {
                zipf_score: 3.4,
                is_lore: false,
                ocr_confidence: 0.92,
                dwell_ms: 2_500,
                token_count: 8,
                was_fast_skipped: false,
                was_full_translated: false,
            },
            1_900,
        )
        .expect("strict-dwell passive sighting should apply w=0.06");
    assert!((d5.weight_omega - 0.06).abs() < 1e-6);
    assert!(d5.theta_after < d5.theta_before);

    // 6. Bounds clamping under repeated extreme updates.
    for i in 0..200 {
        irt.update_profile(
            &mut profile,
            &IrtEvidence::MarkedKnown {
                zipf_score: 1.0,
                is_lore: false,
            },
            2_000 + i,
        );
    }
    assert!((THETA_MIN..=THETA_MAX).contains(&profile.theta_zipf));
    assert!((SIGMA_MIN..=SIGMA_MAX).contains(&profile.theta_sigma));
    assert!((profile.theta_zipf - THETA_MIN).abs() < 0.05);
    assert!(profile.theta_sigma >= SIGMA_MIN);

    for i in 0..300 {
        irt.update_profile(
            &mut profile,
            &IrtEvidence::ClickedLookup {
                session_id: Some(1000 + i),
                item_id: 500 + i,
                zipf_score: 7.0,
                is_lore: false,
                ocr_confidence: 0.99,
            },
            3_000 + i,
        );
    }
    assert!((THETA_MIN..=THETA_MAX).contains(&profile.theta_zipf));
    assert!((SIGMA_MIN..=SIGMA_MAX).contains(&profile.theta_sigma));
    assert!((profile.theta_sigma - SIGMA_MIN).abs() < 0.05 || profile.theta_sigma <= SIGMA_MAX);
}

fn make_unit(key: &str, zipf: f32, is_lore: bool) -> SentenceLexicalUnit {
    SentenceLexicalUnit {
        canonical_key: key.to_string(),
        surface: key.to_string(),
        char_start: 0,
        char_end: key.len(),
        is_lore,
        is_ocr_artifact: false,
        zipf_score: Some(zipf),
        is_oxford_3k: false,
        is_oxford_5k: false,
        user_known_override: false,
        fsrs_card: None,
        seen_count: 1,
    }
}

#[test]
fn sentence_i_plus_1_classifier_worked_example_and_underline_cap() {
    let profile = UserProfile {
        theta_zipf: 3.8,
        theta_sigma: 0.35,
        ..Default::default()
    };
    let scheduler = FsrsScheduler::new(&FSRS5_DEFAULT_WEIGHTS, 0.90).unwrap();

    // i+0 comfort sentence (with lore excluded)
    let i0_units = vec![
        make_unit("speak", 5.2, false),
        make_unit("with", 6.1, false),
        make_unit("malenia", 0.5, true), // lore excluded from unknowns!
        make_unit("in", 6.2, false),
        make_unit("elphael", 0.5, true), // lore excluded!
    ];
    let c0 = IrtEstimator::classify_sentence(&profile, &scheduler, &i0_units, 10_000);
    assert_eq!(c0.status, SentenceIPlus1Status::IPlus0);
    assert_eq!(c0.unknown_count, 0);
    assert!(c0.highlighted_targets.is_empty());

    // i+1 sentence (1 unknown among 10 tokens -> 90% coverage >= 85%)
    let mut i1_units = vec![
        make_unit("the", 6.8, false),
        make_unit("old", 5.5, false),
        make_unit("knight", 4.6, false),
        make_unit("will", 6.0, false),
        make_unit("never", 5.7, false),
        make_unit("allow", 5.1, false),
        make_unit("you", 6.6, false),
        make_unit("to", 6.7, false),
        make_unit("usurp", 2.6, false),
        make_unit("power", 5.3, false),
    ];
    let c1 = IrtEstimator::classify_sentence(&profile, &scheduler, &i1_units, 10_000);
    assert_eq!(c1.status, SentenceIPlus1Status::IPlus1);
    assert_eq!(c1.unknown_count, 1);
    assert_eq!(c1.highlighted_targets.len(), 1);
    assert_eq!(c1.highlighted_targets[0].canonical_key, "usurp");

    // Worked example from learning-science.md §12.4:
    // "Should you seek Malenia's Blade, heed my warning and ward off the creeping blight."
    // 12 non-lore lexical units, 3 unknowns (heed 3.4, ward off 3.5, blight 3.2) -> 75% cov, i+2+, max 2 underlines.
    let worked_units = vec![
        make_unit("should", 5.8, false),
        make_unit("you", 6.5, false),
        make_unit("seek", 4.7, false),
        make_unit("malenia", 0.0, true), // lore excluded
        make_unit("blade", 4.4, false),
        make_unit("heed", 3.4, false),
        make_unit("my", 6.1, false),
        make_unit("warning", 4.6, false),
        make_unit("and", 6.7, false),
        make_unit("ward off", 3.5, false),
        make_unit("the", 6.9, false),
        make_unit("creeping", 4.1, false),
        make_unit("blight", 3.2, false),
    ];
    let c2 = IrtEstimator::classify_sentence(&profile, &scheduler, &worked_units, 10_000);
    assert_eq!(c2.real_token_count, 12);
    assert_eq!(c2.unknown_count, 3);
    assert!((c2.coverage - 0.75).abs() < 1e-5);
    assert_eq!(c2.status, SentenceIPlus1Status::IPlus2Plus);
    assert!(c2.show_clause_breakdown_chip);
    assert_eq!(
        c2.highlighted_targets.len(),
        2,
        "must cap at max 2 underlines/line"
    );

    // Due FSRS card prioritization check.
    i1_units[8].fsrs_card = Some(FsrsCard {
        card_id: 1,
        item_id: 1,
        sense_id: "default".into(),
        prompt_type: PromptType::Cloze,
        state: CardState::Review,
        step: 0,
        stability: 5.0,
        difficulty: 5.0,
        elapsed_days: 6,
        scheduled_days: 5,
        reps: 2,
        lapses: 0,
        due_at: 9_000, // due!
        last_review_at: Some(1_000),
        suspended: false,
        created_at: 500,
    });
    let c_due = IrtEstimator::classify_sentence(&profile, &scheduler, &i1_units, 10_000);
    assert_eq!(c_due.due_card_keys, vec!["usurp".to_string()]);
}
