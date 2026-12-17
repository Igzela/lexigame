//! SLA & Retention Engine for LexiGame:
//! - SQLite WAL store & 9-table migrations (`store`)
//! - FSRS-5 spaced repetition engine over `fsrs 7.0.0` with Hint-Capped Grading Guard (`fsrs_engine`)
//! - 1PL Logistic IRT `theta_zipf` estimator & sentence `i+1` classifier (`irt`)
//! - 4-stage proper-noun & fantasy-lore filter (`lore_filter`)
//! - Dual-coding WebP crop encoder & target bbox blur mask (`media`)
//! - Contextual Cloze & 4-tier progressive hints with multi-context rotation (`cloze`)

pub mod cloze;
pub mod fsrs_engine;
pub mod irt;
pub mod lore_filter;
pub mod media;
pub mod store;

use std::collections::HashMap;

pub use cloze::{
    build_cloze_masked_text, extract_4_tier_hints, extract_cloze_target, make_first_letter_cue,
    render_cloze_display_blank, ClozeHintSession, ClozeVisibleState, ProgressiveHints,
};
pub use fsrs_engine::{
    FsrsScheduler, HintGradingPolicy, OptimizationOutcome, ReviewTransition, ScheduledChoice,
    ScheduledOutcomes, DAY_MS, DEFAULT_OPTIMIZER_MIN_LOGS, MIN_MS,
};
pub use irt::{
    cefr_from_theta, cefr_prior, diagnostic_probe_items, know_probability,
    required_passive_dwell_ms, score_diagnostic_probe, DiagnosticProbeItem, DiagnosticResponse,
    DiagnosticScore, HighlightTarget, IrtEstimator, IrtEvidence, IrtUpdateDelta,
    SentenceClassification, SentenceLexicalUnit, IRT_SLOPE_ALPHA, MAX_HIGHLIGHTED_TARGETS,
    SIGMA_MAX, SIGMA_MIN, THETA_MAX, THETA_MIN, UNKNOWN_PROB_THRESHOLD,
};
pub use lexigame_types::{
    CaptureFrame, CardContext, CardState, FsrsCard, FsrsReviewLog, GameLoreEntry, GameProfile,
    GameplayHintMode, InteractionType, ItemType, LexiGameError, LexiGameSentenceAnalysis,
    LexicalItem, LoreEntityType, LoreUserStatus, NormalizedRect, PromptType, RegisterTag, Result,
    ReviewRating, ScreenRectPx, SentenceIPlus1Status, SourceMode, StoragePaths, UserProfile,
    WordClassification, WordDefinition, WordFamiliarityStatus, WordFrequencyInfo, WordLookupResult,
    FSRS5_DEFAULT_WEIGHTS,
};
pub use lore_filter::{
    strip_genitive_and_punct, tokenize_sentence_for_lore, LoreFilter, LoreTokenDecision,
    LoreTokenInput, LORE_AUTO_FILTER_THRESHOLD, OCR_ARTIFACT_MAX_CONFIDENCE,
};
pub use media::{
    blur_target_bbox, load_webp_crop, project_target_to_crop, save_capture_crop_webp,
    SavedScreenshotCrop, MAX_SCREENSHOT_HEIGHT, MAX_SCREENSHOT_WIDTH,
};
pub use store::{
    EncounterEvent, EncounterToken, LearningSession, NewCardContext, NewEncounterEvent,
    NewEncounterToken, NewLexicalItem, RecurringWordNudge, SlaStore,
};

/// Returns the official FSRS-5 19-parameter default vector (`w0..w18`).
pub fn fsrs_default_weights() -> [f32; 19] {
    FSRS5_DEFAULT_WEIGHTS
}

/// Request payload for saving a Dual-Coding Cloze card from an in-game lookup.
#[derive(Debug, Clone)]
pub struct SaveClozeCardRequest<'a> {
    pub game_id: &'a str,
    pub encounter_id: Option<i64>,
    pub lookup: &'a WordLookupResult,
    pub item_type: ItemType,
    pub sense_id: &'a str,
    pub prompt_type: PromptType,
    pub sentence_text: &'a str,
    pub target_char_start: usize,
    pub target_char_end: usize,
    pub sentence_analysis: Option<&'a LexiGameSentenceAnalysis>,
    pub screenshot_crop_path: Option<String>,
    pub target_bbox_rel_json: Option<String>,
    pub tts_audio_path: Option<String>,
    pub tts_voice_key: Option<String>,
    pub is_primary: bool,
    pub now_ms: i64,
}

/// High-level coordinator combining `SlaStore`, `FsrsScheduler`, `IrtEstimator`, and `LoreFilter`.
#[derive(Debug)]
pub struct SlaEngine {
    pub store: SlaStore,
    pub paths: Option<StoragePaths>,
    pub irt: IrtEstimator,
    pub lore_filter: LoreFilter,
    /// Tracks recent `ClickedLookup` IRT deltas by `(game_id, surface_norm)` for Stage 4 retroactive undo.
    pending_lookup_deltas: HashMap<(String, String), IrtUpdateDelta>,
}

impl SlaEngine {
    pub fn open(paths: StoragePaths) -> Result<Self> {
        let store = SlaStore::open(&paths)?;
        Ok(Self {
            store,
            paths: Some(paths),
            irt: IrtEstimator::new(),
            lore_filter: LoreFilter::new(),
            pending_lookup_deltas: HashMap::new(),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let store = SlaStore::open_in_memory()?;
        Ok(Self {
            store,
            paths: None,
            irt: IrtEstimator::new(),
            lore_filter: LoreFilter::new(),
            pending_lookup_deltas: HashMap::new(),
        })
    }

    pub fn scheduler(&self) -> Result<FsrsScheduler> {
        let profile = self.store.get_user_profile()?;
        FsrsScheduler::from_profile(&profile)
    }

    /// Initializes `user_profile` from the 24-item stratified diagnostic probe (+ 2 foils).
    pub fn apply_diagnostic_probe(
        &self,
        responses: &[DiagnosticResponse],
        now_ms: i64,
    ) -> Result<(DiagnosticScore, UserProfile)> {
        let score = score_diagnostic_probe(responses)?;
        let mut profile = self.store.get_user_profile()?;
        profile.theta_zipf = score.theta_zipf;
        profile.theta_sigma = score.theta_sigma;
        profile.cefr_estimate = score.cefr_estimate.clone();
        profile.updated_at = now_ms;
        self.store.update_user_profile(&profile)?;
        Ok((score, profile))
    }

    /// Initializes `user_profile` from a CEFR prior (`A2..C2`).
    pub fn apply_cefr_prior(&self, cefr: &str, now_ms: i64) -> Result<UserProfile> {
        let (theta, sigma, band) = cefr_prior(cefr)?;
        let mut profile = self.store.get_user_profile()?;
        profile.theta_zipf = theta;
        profile.theta_sigma = sigma;
        profile.cefr_estimate = band.to_string();
        profile.updated_at = now_ms;
        self.store.update_user_profile(&profile)?;
        Ok(profile)
    }

    /// Records an explicit word click lookup, updates `lexical_items` / `encounter_tokens`,
    /// and applies the guarded IRT `ClickedLookup` update (`y=0, w=1.0`, max 1 per session/item).
    #[allow(clippy::too_many_arguments)]
    pub fn record_word_lookup(
        &mut self,
        session_id: Option<i64>,
        encounter_id: Option<i64>,
        game_id: &str,
        lookup: &WordLookupResult,
        char_start: usize,
        char_end: usize,
        ocr_confidence: f32,
        hint_tier_reached: u8,
        now_ms: i64,
    ) -> Result<(LexicalItem, Option<IrtUpdateDelta>)> {
        let (clean_surface, _) = strip_genitive_and_punct(&lookup.surface);
        let surface_norm = clean_surface.to_lowercase();
        let existing_lore = self.store.get_game_lore(game_id, &surface_norm)?;
        let is_lore = lookup.classification.is_proper_noun
            || existing_lore.as_ref().is_some_and(|e| {
                e.user_status == LoreUserStatus::IgnoredLore
                    || (e.user_status == LoreUserStatus::AutoFiltered
                        && (e.auto_flag_score >= LORE_AUTO_FILTER_THRESHOLD || e.seen_count >= 2))
            });

        let item_type = if lookup.classification.is_gaming_slang {
            ItemType::GamingSlang
        } else {
            ItemType::Word
        };
        let item = self.store.upsert_lexical_item(&NewLexicalItem {
            lemma: lookup.lemma.clone(),
            surface_display: lookup.surface.clone(),
            item_type,
            pos: lookup.contextual_pos.clone(),
            ipa: lookup.ipa_us.clone().or_else(|| lookup.ipa_uk.clone()),
            zipf_score: lookup.frequency.subtlex_zipf,
            bnc_coca_band: (lookup.frequency.bnc_rank > 0)
                .then_some((lookup.frequency.bnc_rank.saturating_sub(1) / 1000) + 1),
            cefr_level: None,
            is_oxford_3k: lookup.frequency.oxford_core,
            is_oxford_5k: false,
            dict_payload_json: serde_json::to_string(&lookup.definitions).ok(),
            now_ms,
        })?;

        if let Some(sid) = session_id {
            if self.store.has_session_lookup(sid, item.item_id)? {
                self.irt.mark_session_lookup_recorded(sid, item.item_id);
            }
        }

        if let Some(eid) = encounter_id {
            self.store.record_encounter_token(&NewEncounterToken {
                encounter_id: eid,
                item_id: item.item_id,
                surface_form: lookup.surface.clone(),
                char_start,
                char_end,
                interaction_type: InteractionType::ClickedLookup,
                hint_tier_reached,
                created_at: now_ms,
            })?;
        }

        let delta = if let Some(zipf) = lookup.frequency.subtlex_zipf {
            let mut profile = self.store.get_user_profile()?;
            let d = self.irt.update_profile(
                &mut profile,
                &IrtEvidence::ClickedLookup {
                    session_id,
                    item_id: item.item_id,
                    zipf_score: zipf,
                    is_lore,
                    ocr_confidence,
                },
                now_ms,
            );
            if let Some(ref delta) = d {
                self.store.update_user_profile(&profile)?;
                self.pending_lookup_deltas
                    .insert((game_id.to_string(), surface_norm), delta.clone());
            }
            d
        } else {
            None
        };

        let refreshed = self.store.get_lexical_item(item.item_id)?.unwrap_or(item);
        Ok((refreshed, delta))
    }

    /// Marks an item as explicitly known (`user_known_override = 1`) and updates `theta_zipf` (`y=1, w=1.0`).
    pub fn mark_word_known(
        &mut self,
        encounter_id: Option<i64>,
        item_id: i64,
        surface_form: &str,
        char_start: usize,
        char_end: usize,
        now_ms: i64,
    ) -> Result<Option<IrtUpdateDelta>> {
        self.store.set_lexical_item_known(item_id, true)?;
        if let Some(eid) = encounter_id {
            self.store.record_encounter_token(&NewEncounterToken {
                encounter_id: eid,
                item_id,
                surface_form: surface_form.to_string(),
                char_start,
                char_end,
                interaction_type: InteractionType::MarkedKnown,
                hint_tier_reached: 0,
                created_at: now_ms,
            })?;
        }

        let item = self.store.get_lexical_item(item_id)?;
        let zipf = item.and_then(|i| i.zipf_score);
        if let Some(z) = zipf {
            let mut profile = self.store.get_user_profile()?;
            let delta = self.irt.update_profile(
                &mut profile,
                &IrtEvidence::MarkedKnown {
                    zipf_score: z,
                    is_lore: false,
                },
                now_ms,
            );
            if delta.is_some() {
                self.store.update_user_profile(&profile)?;
            }
            return Ok(delta);
        }
        Ok(None)
    }

    /// Stage 4 one-click `"Ignore Name / Lore (L)"` override.
    /// Persists `ignored_lore` in `game_lore_lexicon` (covering possessive/inflected variants)
    /// and retroactively reverts any pending negative IRT `ClickedLookup` effect on `theta_zipf`.
    pub fn ignore_lore(
        &mut self,
        game_id: &str,
        surface: &str,
        entity_type: LoreEntityType,
        now_ms: i64,
    ) -> Result<bool> {
        self.lore_filter.override_ignore_lore(
            &self.store,
            game_id,
            surface,
            entity_type,
            now_ms,
        )?;
        let (clean, _) = strip_genitive_and_punct(surface);
        let norm = clean.to_lowercase();
        if let Some(delta) = self
            .pending_lookup_deltas
            .remove(&(game_id.to_string(), norm))
        {
            let mut profile = self.store.get_user_profile()?;
            IrtEstimator::revert_delta(&mut profile, &delta, now_ms);
            self.store.update_user_profile(&profile)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Records a passive stabilized subtitle encounter into `encounter_events` and `encounter_tokens`,
    /// applying the strict-dwell-gated `PassiveSighting` IRT update while maintaining **zero mutation**
    /// of `fsrs_cards` or `fsrs_review_logs` (`learning-science.md` §6.4).
    #[allow(clippy::too_many_arguments)]
    pub fn record_passive_encounter(
        &mut self,
        session_id: Option<i64>,
        game_id: &str,
        capture_mode: SourceMode,
        raw_sentence: &str,
        units: &[SentenceLexicalUnit],
        dwell_ms: u64,
        was_fast_skipped: bool,
        was_full_translated: bool,
        ocr_confidence: f32,
        now_ms: i64,
    ) -> Result<(i64, SentenceClassification)> {
        let mut profile = self.store.get_user_profile()?;
        let scheduler = FsrsScheduler::from_profile(&profile)?;
        let classification = IrtEstimator::classify_sentence(&profile, &scheduler, units, now_ms);

        let encounter_id = self.store.record_encounter_event(&NewEncounterEvent {
            session_id,
            game_id: game_id.to_string(),
            capture_mode,
            raw_sentence: raw_sentence.to_string(),
            translated_zh: None,
            clause_breakdown_json: None,
            register_tag: None,
            i_plus_1_status: Some(classification.status),
            sentence_coverage: Some(classification.coverage),
            dwell_ms,
            was_full_translated,
            screenshot_path: None,
            screenshot_sha256: None,
            roi_bbox_json: None,
            ocr_confidence: Some(ocr_confidence),
            created_at: now_ms,
        })?;

        let non_lore_count = units
            .iter()
            .filter(|u| !u.is_lore && !u.is_ocr_artifact)
            .count();
        let mut profile_dirty = false;

        for unit in units {
            if unit.is_lore || unit.is_ocr_artifact {
                continue;
            }
            let item = self.store.upsert_lexical_item(&NewLexicalItem {
                lemma: unit.canonical_key.clone(),
                surface_display: unit.surface.clone(),
                item_type: ItemType::Word,
                pos: String::new(),
                ipa: None,
                zipf_score: unit.zipf_score,
                bnc_coca_band: None,
                cefr_level: None,
                is_oxford_3k: unit.is_oxford_3k,
                is_oxford_5k: unit.is_oxford_5k,
                dict_payload_json: None,
                now_ms,
            })?;

            self.store.record_encounter_token(&NewEncounterToken {
                encounter_id,
                item_id: item.item_id,
                surface_form: unit.surface.clone(),
                char_start: unit.char_start,
                char_end: unit.char_end,
                interaction_type: InteractionType::PassiveSeen,
                hint_tier_reached: 0,
                created_at: now_ms,
            })?;

            if let Some(zipf) = unit.zipf_score {
                if self
                    .irt
                    .update_profile(
                        &mut profile,
                        &IrtEvidence::PassiveSighting {
                            zipf_score: zipf,
                            is_lore: false,
                            ocr_confidence,
                            dwell_ms,
                            token_count: non_lore_count,
                            was_fast_skipped,
                            was_full_translated,
                        },
                        now_ms,
                    )
                    .is_some()
                {
                    profile_dirty = true;
                }
            }
        }

        if profile_dirty {
            self.store.update_user_profile(&profile)?;
        }

        Ok((encounter_id, classification))
    }

    /// Creates or retrieves an FSRS card and attaches its Dual-Coding Cloze context.
    pub fn save_cloze_card(
        &self,
        req: &SaveClozeCardRequest<'_>,
    ) -> Result<(FsrsCard, CardContext)> {
        let item = self.store.upsert_lexical_item(&NewLexicalItem {
            lemma: req.lookup.lemma.clone(),
            surface_display: req.lookup.surface.clone(),
            item_type: req.item_type,
            pos: req.lookup.contextual_pos.clone(),
            ipa: req
                .lookup
                .ipa_us
                .clone()
                .or_else(|| req.lookup.ipa_uk.clone()),
            zipf_score: req.lookup.frequency.subtlex_zipf,
            bnc_coca_band: (req.lookup.frequency.bnc_rank > 0)
                .then_some((req.lookup.frequency.bnc_rank.saturating_sub(1) / 1000) + 1),
            cefr_level: None,
            is_oxford_3k: req.lookup.frequency.oxford_core,
            is_oxford_5k: false,
            dict_payload_json: serde_json::to_string(&req.lookup.definitions).ok(),
            now_ms: req.now_ms,
        })?;

        let (card, _created) = self.store.create_or_get_fsrs_card(
            item.item_id,
            req.sense_id,
            req.prompt_type,
            req.now_ms,
        )?;

        let cloze_masked_text = build_cloze_masked_text(
            req.sentence_text,
            req.target_char_start,
            req.target_char_end,
        )?;
        let hints = extract_4_tier_hints(
            req.lookup,
            req.sentence_analysis,
            req.sentence_text,
            req.target_char_start,
            req.target_char_end,
        );

        let context = self.store.attach_card_context(
            card.card_id,
            &NewCardContext {
                encounter_id: req.encounter_id,
                game_id: req.game_id.to_string(),
                sentence_text: req.sentence_text.to_string(),
                cloze_masked_text,
                target_span_start: req.target_char_start,
                target_span_end: req.target_char_end,
                target_bbox_rel_json: req.target_bbox_rel_json.clone(),
                hint_tier0_struct: Some(hints.hint_tier0_struct),
                hint_tier1_cue: Some(hints.hint_tier1_cue),
                context_sense_zh: hints.context_sense_zh,
                literal_gloss_zh: hints.literal_gloss_zh,
                register_tag: hints.register_tag,
                pragmatic_note: hints.pragmatic_note,
                clause_breakdown_json: hints.clause_breakdown_json,
                screenshot_crop_path: req.screenshot_crop_path.clone(),
                tts_audio_path: req.tts_audio_path.clone(),
                tts_voice_key: req.tts_voice_key.clone(),
                is_primary: req.is_primary,
                created_at: req.now_ms,
            },
        )?;

        Ok((card, context))
    }

    /// Submits a post-session FSRS review with Hint-Capped Grading Guard, commits the immutable
    /// `fsrs_review_logs` record, and applies eligible IRT feedback (`Again` on Review/Relearning
    /// or `Good/Easy` after `reps >= 2 && scheduled_days >= 3`).
    #[allow(clippy::too_many_arguments)]
    pub fn submit_review(
        &mut self,
        card_id: i64,
        context_id_shown: Option<i64>,
        requested_rating: ReviewRating,
        max_hint_tier_used: u8,
        review_duration_ms: Option<u32>,
        now_ms: i64,
        enforce_hint_guard: bool,
    ) -> Result<ReviewTransition> {
        let mut profile = self.store.get_user_profile()?;
        let scheduler = FsrsScheduler::from_profile(&profile)?;
        let card = self
            .store
            .get_fsrs_card(card_id)?
            .ok_or_else(|| LexiGameError::Database(format!("fsrs_card {card_id} not found")))?;

        let mut transition = scheduler.apply_review(
            &card,
            requested_rating,
            max_hint_tier_used,
            context_id_shown,
            review_duration_ms,
            now_ms,
            enforce_hint_guard,
        )?;

        let committed_log = self
            .store
            .commit_fsrs_review(&transition.updated_card, &transition.review_log)?;
        transition.review_log = committed_log;

        if let Some(item) = self.store.get_lexical_item(card.item_id)? {
            if let Some(zipf) = item.zipf_score {
                let evidence = match transition.effective_rating {
                    ReviewRating::Again => Some(IrtEvidence::FsrsAgain {
                        card_state_before: transition.state_before,
                        zipf_score: zipf,
                        is_lore: false,
                    }),
                    ReviewRating::Good | ReviewRating::Easy => Some(IrtEvidence::FsrsGoodOrEasy {
                        reps_after: transition.updated_card.reps,
                        scheduled_days_after: transition.updated_card.scheduled_days,
                        zipf_score: zipf,
                        is_lore: false,
                    }),
                    ReviewRating::Hard => None,
                };
                if let Some(ev) = evidence {
                    if self.irt.update_profile(&mut profile, &ev, now_ms).is_some() {
                        self.store.update_user_profile(&profile)?;
                    }
                }
            }
        }

        Ok(transition)
    }

    pub fn optimize_parameters(&self, now_ms: i64) -> Result<OptimizationOutcome> {
        FsrsScheduler::optimize_fsrs_parameters(&self.store, None, now_ms)
    }
}
