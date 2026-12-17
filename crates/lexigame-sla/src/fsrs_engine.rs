use std::collections::BTreeMap;

use fsrs::{
    compute_parameters, ComputeParametersInput, ComputeParametersVersion, FSRSError, FSRSItem,
    FSRSReview, ItemState, MemoryState, FSRS,
};
use lexigame_types::{
    CardState, FsrsCard, FsrsReviewLog, LexiGameError, Result, ReviewRating, UserProfile,
    FSRS5_DEFAULT_WEIGHTS,
};

use crate::store::SlaStore;

pub const DAY_MS: i64 = 86_400_000;
pub const MIN_MS: i64 = 60_000;
pub const DEFAULT_OPTIMIZER_MIN_LOGS: usize = 200;

/// Policy returned by the Hint-Capped FSRS Grading Guard (`learning-science.md` §7).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HintGradingPolicy {
    pub max_hint_tier_used: u8,
    pub default_suggested_rating: ReviewRating,
    pub max_recommended_rating: ReviewRating,
    pub allowed_ratings: Vec<ReviewRating>,
    pub is_capped: bool,
}

impl HintGradingPolicy {
    /// Computes the Hint-Capped FSRS Grading Guard policy for `max_hint_tier_used` (`0..=3`).
    ///
    /// - Tier 0: All ratings allowed (`Again..Easy`), defaults to `Good`.
    /// - Tier 1: Caps max recommended rating at `Good` (never `Easy`), defaults to `Hard`.
    /// - Tier 2+: Full reveal needed before retrieval -> defaults & caps recommendation to `Again`.
    pub fn for_hint_tier(max_hint_tier_used: u8) -> Self {
        match max_hint_tier_used {
            0 => Self {
                max_hint_tier_used,
                default_suggested_rating: ReviewRating::Good,
                max_recommended_rating: ReviewRating::Easy,
                allowed_ratings: vec![
                    ReviewRating::Again,
                    ReviewRating::Hard,
                    ReviewRating::Good,
                    ReviewRating::Easy,
                ],
                is_capped: false,
            },
            1 => Self {
                max_hint_tier_used,
                default_suggested_rating: ReviewRating::Hard,
                max_recommended_rating: ReviewRating::Good,
                allowed_ratings: vec![ReviewRating::Again, ReviewRating::Hard, ReviewRating::Good],
                is_capped: true,
            },
            _ => Self {
                max_hint_tier_used,
                default_suggested_rating: ReviewRating::Again,
                max_recommended_rating: ReviewRating::Again,
                allowed_ratings: vec![ReviewRating::Again],
                is_capped: true,
            },
        }
    }

    /// Clamps a requested rating against `max_recommended_rating`.
    pub fn clamp_rating(&self, requested: ReviewRating) -> ReviewRating {
        if requested.as_u8() > self.max_recommended_rating.as_u8() {
            self.max_recommended_rating
        } else {
            requested
        }
    }
}

/// Scheduled transition preview for one rating choice.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScheduledChoice {
    pub rating: ReviewRating,
    pub next_state: CardState,
    pub next_step: u32,
    pub stability: f64,
    pub difficulty: f64,
    pub raw_interval_days: f32,
    pub elapsed_days: u32,
    pub scheduled_days: u32,
    pub due_at: i64,
    pub reps: u32,
    pub lapses: u32,
}

/// Preview of all four FSRS-5 rating outcomes for a card at `now_ms`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScheduledOutcomes {
    pub again: ScheduledChoice,
    pub hard: ScheduledChoice,
    pub good: ScheduledChoice,
    pub easy: ScheduledChoice,
}

impl ScheduledOutcomes {
    pub fn get(&self, rating: ReviewRating) -> &ScheduledChoice {
        match rating {
            ReviewRating::Again => &self.again,
            ReviewRating::Hard => &self.hard,
            ReviewRating::Good => &self.good,
            ReviewRating::Easy => &self.easy,
        }
    }
}

/// Complete output of applying a single review event to an `FsrsCard`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewTransition {
    pub requested_rating: ReviewRating,
    pub effective_rating: ReviewRating,
    pub grading_policy: HintGradingPolicy,
    pub state_before: CardState,
    pub updated_card: FsrsCard,
    pub review_log: FsrsReviewLog,
    pub raw_interval_days: f32,
}

/// Outcome of `optimize_fsrs_parameters`.
#[derive(Debug, Clone, PartialEq)]
pub enum OptimizationOutcome {
    InsufficientData {
        current_logs: usize,
        required_logs: usize,
    },
    Optimized {
        params: Vec<f32>,
        params_version: u8,
        logs_used: usize,
    },
}

/// FSRS-5 spaced repetition engine wrapping `fsrs 7.0.0`.
#[derive(Debug, Clone)]
pub struct FsrsScheduler {
    inner: FSRS,
    params: Vec<f32>,
    desired_retention: f32,
}

impl FsrsScheduler {
    /// Creates a scheduler using the official FSRS-5 19-parameter defaults when `params` is empty.
    pub fn new(params: &[f32], desired_retention: f32) -> Result<Self> {
        if !(0.70..=0.97).contains(&desired_retention) {
            return Err(LexiGameError::Config(format!(
                "desired_retention {desired_retention} must lie in [0.70, 0.97]"
            )));
        }
        let effective = if params.is_empty() {
            FSRS5_DEFAULT_WEIGHTS.to_vec()
        } else {
            params.to_vec()
        };
        let inner = FSRS::new(&effective).map_err(map_fsrs_err)?;
        Ok(Self {
            inner,
            params: effective,
            desired_retention,
        })
    }

    pub fn from_profile(profile: &UserProfile) -> Result<Self> {
        Self::new(&profile.fsrs_params, profile.desired_retention)
    }

    pub fn desired_retention(&self) -> f32 {
        self.desired_retention
    }

    pub fn parameters(&self) -> &[f32] {
        &self.params
    }

    /// Computes instantaneous recall probability `R(t, S)` via `fsrs 7.0.0`.
    pub fn retrievability(&self, stability: f64, difficulty: f64, elapsed_days: f32) -> f32 {
        if stability <= 0.0 {
            return 0.0;
        }
        let mem = MemoryState {
            stability: stability as f32,
            difficulty: difficulty.clamp(1.0, 10.0) as f32,
            stability_fast: stability as f32,
        };
        self.inner
            .current_retrievability(mem, elapsed_days.max(0.0))
    }

    /// Computes instantaneous retrievability for a persisted `FsrsCard` at `now_ms`.
    pub fn card_retrievability(&self, card: &FsrsCard, now_ms: i64) -> f32 {
        if card.state == CardState::New || card.stability <= 0.0 {
            return 0.0;
        }
        let elapsed_days = card
            .last_review_at
            .map(|prev| ((now_ms - prev).max(0) as f64 / DAY_MS as f64) as f32)
            .unwrap_or(0.0);
        self.retrievability(card.stability, card.difficulty, elapsed_days)
    }

    /// Computes all 4 FSRS-5 rating outcomes for `card` at `now_ms` without mutating state.
    pub fn preview_outcomes(&self, card: &FsrsCard, now_ms: i64) -> Result<ScheduledOutcomes> {
        let (prev_mem, elapsed_days_f32) = if card.state == CardState::New
            || card.stability <= 0.0
            || card.last_review_at.is_none()
        {
            (None, 0.0)
        } else {
            let prev_ms = card.last_review_at.unwrap_or(now_ms);
            let elapsed = ((now_ms - prev_ms).max(0) as f64 / DAY_MS as f64) as f32;
            (
                Some(MemoryState {
                    stability: card.stability as f32,
                    difficulty: card.difficulty.clamp(1.0, 10.0) as f32,
                    stability_fast: card.stability as f32,
                }),
                elapsed,
            )
        };

        let elapsed_days_u32 = elapsed_days_f32.round().max(0.0) as u32;
        let next = self
            .inner
            .next_states_with_elapsed_days(prev_mem, self.desired_retention, elapsed_days_f32)
            .map_err(map_fsrs_err)?;

        let mut again = build_choice(
            card,
            ReviewRating::Again,
            &next.again,
            elapsed_days_u32,
            now_ms,
        );
        let mut hard = build_choice(
            card,
            ReviewRating::Hard,
            &next.hard,
            elapsed_days_u32,
            now_ms,
        );
        let good = build_choice(
            card,
            ReviewRating::Good,
            &next.good,
            elapsed_days_u32,
            now_ms,
        );
        let mut easy = build_choice(
            card,
            ReviewRating::Easy,
            &next.easy,
            elapsed_days_u32,
            now_ms,
        );

        // Guard discrete rounding monotonicity in Review state (Hard <= Good <= Easy).
        if hard.next_state == CardState::Review
            && good.next_state == CardState::Review
            && hard.scheduled_days > good.scheduled_days
        {
            hard.scheduled_days = good.scheduled_days;
            hard.due_at = now_ms + (hard.scheduled_days as i64) * DAY_MS;
        }
        if good.next_state == CardState::Review
            && easy.next_state == CardState::Review
            && easy.scheduled_days < good.scheduled_days
        {
            easy.scheduled_days = good.scheduled_days;
            easy.due_at = now_ms + (easy.scheduled_days as i64) * DAY_MS;
        }
        // Keep Again in Learning/Relearning strictly at 0 scheduled_days.
        again.scheduled_days = 0;

        Ok(ScheduledOutcomes {
            again,
            hard,
            good,
            easy,
        })
    }

    /// Computes the FSRS-5 state transition for `card`, enforcing the Hint-Capped FSRS Grading Guard
    /// when `enforce_hint_guard` is `true`.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_review(
        &self,
        card: &FsrsCard,
        requested_rating: ReviewRating,
        max_hint_tier_used: u8,
        context_id_shown: Option<i64>,
        review_duration_ms: Option<u32>,
        now_ms: i64,
        enforce_hint_guard: bool,
    ) -> Result<ReviewTransition> {
        let policy = HintGradingPolicy::for_hint_tier(max_hint_tier_used);
        let effective_rating = if enforce_hint_guard {
            policy.clamp_rating(requested_rating)
        } else {
            requested_rating
        };

        let outcomes = self.preview_outcomes(card, now_ms)?;
        let chosen = outcomes.get(effective_rating);

        let mut updated_card = card.clone();
        updated_card.state = chosen.next_state;
        updated_card.step = chosen.next_step;
        updated_card.stability = chosen.stability;
        updated_card.difficulty = chosen.difficulty;
        updated_card.elapsed_days = chosen.elapsed_days;
        updated_card.scheduled_days = chosen.scheduled_days;
        updated_card.reps = chosen.reps;
        updated_card.lapses = chosen.lapses;
        updated_card.due_at = chosen.due_at;
        updated_card.last_review_at = Some(now_ms);

        let review_log = FsrsReviewLog {
            log_id: 0,
            card_id: card.card_id,
            context_id_shown,
            rating: effective_rating,
            state_before: card.state,
            stability_before: card.stability,
            difficulty_before: card.difficulty,
            elapsed_days: chosen.elapsed_days,
            scheduled_days: chosen.scheduled_days,
            review_duration_ms,
            max_hint_tier_used,
            reviewed_at: now_ms,
        };

        Ok(ReviewTransition {
            requested_rating,
            effective_rating,
            grading_policy: policy,
            state_before: card.state,
            updated_card,
            review_log,
            raw_interval_days: chosen.raw_interval_days,
        })
    }

    /// Runs `fsrs::compute_parameters` once `>= min_logs` (default `200`) authentic
    /// `fsrs_review_logs` rows have accumulated, persisting the personalized weights in `user_profile`.
    pub fn optimize_fsrs_parameters(
        store: &SlaStore,
        min_logs: Option<usize>,
        now_ms: i64,
    ) -> Result<OptimizationOutcome> {
        let required_logs = min_logs.unwrap_or(DEFAULT_OPTIMIZER_MIN_LOGS).max(1);
        let total_logs = store.count_review_logs()?;
        if total_logs < required_logs {
            return Ok(OptimizationOutcome::InsufficientData {
                current_logs: total_logs,
                required_logs,
            });
        }

        let logs = store.list_review_logs(None)?;
        if logs.len() < required_logs {
            return Ok(OptimizationOutcome::InsufficientData {
                current_logs: logs.len(),
                required_logs,
            });
        }

        let mut by_card: BTreeMap<i64, Vec<FsrsReviewLog>> = BTreeMap::new();
        for log in logs {
            by_card.entry(log.card_id).or_default().push(log);
        }

        let mut prefix_items: Vec<(i64, i64, FSRSItem)> = Vec::new();
        for (card_id, mut card_logs) in by_card {
            card_logs.sort_by_key(|l| (l.reviewed_at, l.log_id));
            let mut history: Vec<FSRSReview> = Vec::with_capacity(card_logs.len());
            for (idx, log) in card_logs.iter().enumerate() {
                let delta_t = if idx == 0 {
                    0.0
                } else {
                    let prev_ts = card_logs[idx - 1].reviewed_at;
                    let diff_days =
                        ((log.reviewed_at - prev_ts).max(0) as f64 / DAY_MS as f64).round() as f32;
                    diff_days.max(log.elapsed_days as f32)
                };
                history.push(FSRSReview {
                    rating: log.rating.as_u8() as u32,
                    delta_t,
                });
                prefix_items.push((
                    log.reviewed_at,
                    card_id,
                    FSRSItem {
                        reviews: history.clone(),
                    },
                ));
            }
        }

        // Order prefixes chronologically so FSRS recency weighting matches real review order.
        prefix_items.sort_by_key(|(ts, card_id, _)| (*ts, *card_id));
        let mut train_set = Vec::with_capacity(prefix_items.len());
        let mut card_ids = Vec::with_capacity(prefix_items.len());
        for (_, cid, item) in prefix_items {
            card_ids.push(cid);
            train_set.push(item);
        }

        let optimized = compute_parameters(ComputeParametersInput {
            train_set,
            card_ids: Some(card_ids),
            enable_short_term: true,
            model_version: ComputeParametersVersion::Fsrs6,
            ..Default::default()
        })
        .map_err(map_fsrs_err)?;

        let mut profile = store.get_user_profile()?;
        profile.fsrs_params = optimized.clone();
        profile.fsrs_params_version = 6;
        profile.updated_at = now_ms;
        store.update_user_profile(&profile)?;

        Ok(OptimizationOutcome::Optimized {
            params: optimized,
            params_version: 6,
            logs_used: total_logs,
        })
    }
}

fn build_choice(
    card: &FsrsCard,
    rating: ReviewRating,
    item: &ItemState,
    elapsed_days: u32,
    now_ms: i64,
) -> ScheduledChoice {
    let (next_state, next_step, scheduled_days, due_at, lapses) = match (card.state, rating) {
        (CardState::New, ReviewRating::Again) => {
            (CardState::Learning, 0, 0, now_ms + MIN_MS, card.lapses)
        }
        (CardState::New, ReviewRating::Hard) => {
            (CardState::Learning, 0, 0, now_ms + 5 * MIN_MS, card.lapses)
        }
        (CardState::New, ReviewRating::Good) => {
            (CardState::Learning, 0, 0, now_ms + 10 * MIN_MS, card.lapses)
        }
        (CardState::New, ReviewRating::Easy) => {
            let days = item.interval.round().max(1.0) as u32;
            (
                CardState::Review,
                0,
                days,
                now_ms + (days as i64) * DAY_MS,
                card.lapses,
            )
        }
        (CardState::Learning, ReviewRating::Again) => {
            (CardState::Learning, 0, 0, now_ms + MIN_MS, card.lapses)
        }
        (CardState::Learning, ReviewRating::Hard) => (
            CardState::Learning,
            card.step,
            0,
            now_ms + 10 * MIN_MS,
            card.lapses,
        ),
        (CardState::Learning, ReviewRating::Good | ReviewRating::Easy) => {
            let days = item.interval.round().max(1.0) as u32;
            (
                CardState::Review,
                0,
                days,
                now_ms + (days as i64) * DAY_MS,
                card.lapses,
            )
        }
        (CardState::Review, ReviewRating::Again) => (
            CardState::Relearning,
            0,
            0,
            now_ms + 10 * MIN_MS,
            card.lapses + 1,
        ),
        (CardState::Review, ReviewRating::Hard | ReviewRating::Good | ReviewRating::Easy) => {
            let days = item.interval.round().max(1.0) as u32;
            (
                CardState::Review,
                0,
                days,
                now_ms + (days as i64) * DAY_MS,
                card.lapses,
            )
        }
        (CardState::Relearning, ReviewRating::Again) => (
            CardState::Relearning,
            0,
            0,
            now_ms + 10 * MIN_MS,
            card.lapses,
        ),
        (CardState::Relearning, ReviewRating::Hard) => (
            CardState::Relearning,
            card.step,
            0,
            now_ms + 10 * MIN_MS,
            card.lapses,
        ),
        (CardState::Relearning, ReviewRating::Good | ReviewRating::Easy) => {
            let days = item.interval.round().max(1.0) as u32;
            (
                CardState::Review,
                0,
                days,
                now_ms + (days as i64) * DAY_MS,
                card.lapses,
            )
        }
    };

    ScheduledChoice {
        rating,
        next_state,
        next_step,
        stability: item.memory.stability as f64,
        difficulty: item.memory.difficulty as f64,
        raw_interval_days: item.interval,
        elapsed_days,
        scheduled_days,
        due_at,
        reps: card.reps + 1,
        lapses,
    }
}

fn map_fsrs_err(err: FSRSError) -> LexiGameError {
    LexiGameError::Config(format!("FSRS error: {err:?}"))
}
