use std::collections::{HashMap, HashSet};

use lexigame_types::{
    CardState, FsrsCard, LexiGameError, Result, SentenceIPlus1Status, UserProfile,
};

use crate::fsrs_engine::FsrsScheduler;

/// 1PL Logistic IRT slope parameter (`learning-science.md` §12.1).
pub const IRT_SLOPE_ALPHA: f32 = 2.2;
pub const THETA_MIN: f32 = 1.5;
pub const THETA_MAX: f32 = 6.5;
pub const SIGMA_MIN: f32 = 0.15;
pub const SIGMA_MAX: f32 = 1.50;
pub const UNKNOWN_PROB_THRESHOLD: f32 = 0.55;
pub const MAX_HIGHLIGHTED_TARGETS: usize = 2;
pub const MIN_OCR_CONFIDENCE_FOR_IRT: f32 = 0.75;
pub const BASE_PASSIVE_DWELL_MS: u64 = 1500;

/// Single item from the 24-item stratified cold-start diagnostic probe (+ 2 non-word foils)
/// matching `data/frequency_bands.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiagnosticProbeItem {
    pub word: &'static str,
    pub target_zipf: f32,
    pub is_foil: bool,
}

static DIAGNOSTIC_PROBE: [DiagnosticProbeItem; 26] = [
    // Stratum 5.0
    DiagnosticProbeItem {
        word: "remember",
        target_zipf: 5.0,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "between",
        target_zipf: 5.0,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "strong",
        target_zipf: 5.0,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "protect",
        target_zipf: 5.0,
        is_foil: false,
    },
    // Stratum 4.4
    DiagnosticProbeItem {
        word: "ancient",
        target_zipf: 4.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "escape",
        target_zipf: 4.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "promise",
        target_zipf: 4.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "weapon",
        target_zipf: 4.4,
        is_foil: false,
    },
    // Stratum 3.9
    DiagnosticProbeItem {
        word: "betray",
        target_zipf: 3.9,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "endure",
        target_zipf: 3.9,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "surrender",
        target_zipf: 3.9,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "reluctant",
        target_zipf: 3.9,
        is_foil: false,
    },
    // Stratum 3.4
    DiagnosticProbeItem {
        word: "heed",
        target_zipf: 3.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "omen",
        target_zipf: 3.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "stamina",
        target_zipf: 3.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "slay",
        target_zipf: 3.4,
        is_foil: false,
    },
    // Stratum 2.9
    DiagnosticProbeItem {
        word: "thwart",
        target_zipf: 2.9,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "beseech",
        target_zipf: 2.9,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "citadel",
        target_zipf: 2.9,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "forfeit",
        target_zipf: 2.9,
        is_foil: false,
    },
    // Stratum 2.4
    DiagnosticProbeItem {
        word: "usurp",
        target_zipf: 2.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "forbear",
        target_zipf: 2.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "sepulcher",
        target_zipf: 2.4,
        is_foil: false,
    },
    DiagnosticProbeItem {
        word: "obsequious",
        target_zipf: 2.4,
        is_foil: false,
    },
    // 2 non-word foils to calibrate false-claim bias
    DiagnosticProbeItem {
        word: "brantle",
        target_zipf: 0.0,
        is_foil: true,
    },
    DiagnosticProbeItem {
        word: "dravenish",
        target_zipf: 0.0,
        is_foil: true,
    },
];

/// Binary response to one diagnostic probe item.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiagnosticResponse {
    pub word: String,
    pub known: bool,
}

/// Result of scoring the 24-item cold-start diagnostic probe.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DiagnosticScore {
    pub theta_zipf: f32,
    pub theta_sigma: f32,
    pub cefr_estimate: String,
    pub real_words_known: usize,
    pub real_words_total: usize,
    pub foils_claimed_known: usize,
    pub false_alarm_rate: f32,
}

/// Online evidence signal for updating `theta_zipf` and `theta_sigma` (`learning-science.md` §12.3).
#[derive(Debug, Clone, PartialEq)]
pub enum IrtEvidence {
    ClickedLookup {
        session_id: Option<i64>,
        item_id: i64,
        zipf_score: f32,
        is_lore: bool,
        ocr_confidence: f32,
    },
    FsrsAgain {
        card_state_before: CardState,
        zipf_score: f32,
        is_lore: bool,
    },
    FsrsGoodOrEasy {
        reps_after: u32,
        scheduled_days_after: u32,
        zipf_score: f32,
        is_lore: bool,
    },
    MarkedKnown {
        zipf_score: f32,
        is_lore: bool,
    },
    PassiveSighting {
        zipf_score: f32,
        is_lore: bool,
        ocr_confidence: f32,
        dwell_ms: u64,
        token_count: usize,
        was_fast_skipped: bool,
        was_full_translated: bool,
    },
}

/// Recorded IRT state delta produced by an accepted evidence event.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IrtUpdateDelta {
    pub theta_before: f32,
    pub theta_after: f32,
    pub sigma_before: f32,
    pub sigma_after: f32,
    pub observation_y: f32,
    pub weight_omega: f32,
    pub predicted_p: f32,
}

/// Per-token input for real-time sentence `i+1` classification.
#[derive(Debug, Clone, PartialEq)]
pub struct SentenceLexicalUnit {
    pub canonical_key: String,
    pub surface: String,
    pub char_start: usize,
    pub char_end: usize,
    pub is_lore: bool,
    pub is_ocr_artifact: bool,
    pub zipf_score: Option<f32>,
    pub is_oxford_3k: bool,
    pub is_oxford_5k: bool,
    pub user_known_override: bool,
    pub fsrs_card: Option<FsrsCard>,
    pub seen_count: u32,
}

/// Micro-highlight metadata for a single target unit (`max 2` underlines per line).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HighlightTarget {
    pub canonical_key: String,
    pub surface: String,
    pub char_start: usize,
    pub char_end: usize,
    pub known_prob: f32,
    pub zipf_score: Option<f32>,
    pub is_due_fsrs_card: bool,
    pub is_recurring_nudge: bool,
}

/// Output of real-time sentence `i+1` classification (`learning-science.md` §12.4).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SentenceClassification {
    pub status: SentenceIPlus1Status,
    pub coverage: f32,
    pub real_token_count: usize,
    pub unknown_count: usize,
    pub unknown_keys: Vec<String>,
    pub highlighted_targets: Vec<HighlightTarget>,
    pub due_card_keys: Vec<String>,
    pub show_clause_breakdown_chip: bool,
}

/// Returns the canonical 24-item stratified probe + 2 non-word foils.
pub fn diagnostic_probe_items() -> &'static [DiagnosticProbeItem] {
    &DIAGNOSTIC_PROBE
}

/// Exact 1PL Logistic IRT probability:
/// `P(know(w) | theta) = 1 / (1 + exp(-2.2 * (Zipf(w) - theta)))`.
pub fn know_probability(zipf: f32, theta_zipf: f32) -> f32 {
    let exponent = -IRT_SLOPE_ALPHA * (zipf - theta_zipf);
    1.0 / (1.0 + exponent.exp())
}

/// Maps `theta_zipf` to an approximate CEFR label.
pub fn cefr_from_theta(theta_zipf: f32) -> &'static str {
    if theta_zipf >= 5.1 {
        "A1"
    } else if theta_zipf >= 4.5 {
        "A2"
    } else if theta_zipf >= 3.95 {
        "B1"
    } else if theta_zipf >= 3.4 {
        "B2"
    } else if theta_zipf >= 2.8 {
        "C1"
    } else {
        "C2"
    }
}

/// Path B cold-start prior from user-selected CEFR band (`learning-science.md` §12.2).
pub fn cefr_prior(cefr: &str) -> Result<(f32, f32, &'static str)> {
    match cefr.trim().to_ascii_uppercase().as_str() {
        "A1" => Ok((5.4, 0.85, "A1")),
        "A2" => Ok((4.8, 0.85, "A2")),
        "B1" => Ok((4.2, 0.85, "B1")),
        "B2" => Ok((3.7, 0.85, "B2")),
        "C1" => Ok((3.1, 0.85, "C1")),
        "C2" => Ok((2.5, 0.85, "C2")),
        other => Err(LexiGameError::Config(format!(
            "unsupported CEFR band '{other}'; expected A1..C2"
        ))),
    }
}

/// Path A cold-start initialization: scores the 24-item stratified diagnostic probe (+ 2 foils)
/// via regularized 1PL MLE with foil false-claim bias calibration (`learning-science.md` §12.2).
pub fn score_diagnostic_probe(responses: &[DiagnosticResponse]) -> Result<DiagnosticScore> {
    let answer_map: HashMap<String, bool> = responses
        .iter()
        .map(|r| (r.word.trim().to_lowercase(), r.known))
        .collect();

    let mut foils_claimed = 0usize;
    let mut foils_total = 0usize;
    let mut real_known = 0usize;
    let mut real_items: Vec<(f32, bool)> = Vec::with_capacity(24);

    for item in &DIAGNOSTIC_PROBE {
        let claimed = answer_map.get(item.word).copied().unwrap_or(false);
        if item.is_foil {
            foils_total += 1;
            if claimed {
                foils_claimed += 1;
            }
        } else {
            if claimed {
                real_known += 1;
            }
            real_items.push((item.target_zipf, claimed));
        }
    }

    let false_alarm_rate = if foils_total > 0 {
        foils_claimed as f32 / foils_total as f32
    } else {
        0.0
    };

    // Calibrate false-claim bias: shrink positive claims proportionally when foils are falsely marked known.
    let positive_credibility = 1.0 - 0.50 * false_alarm_rate;
    let mut best_theta = 4.0_f32;
    let mut best_log_post = f64::NEG_INFINITY;

    // 0.01-step grid search over [THETA_MIN, THETA_MAX] guarantees global MAP optimum.
    for step in 0..=500 {
        let theta = THETA_MIN + (step as f32) * 0.01;
        let mut ll = 0.0_f64;
        for &(zipf, claimed) in &real_items {
            let p = (know_probability(zipf, theta) as f64).clamp(1e-6, 1.0 - 1e-6);
            let y_eff = if claimed {
                positive_credibility as f64
            } else {
                0.0
            };
            ll += y_eff * p.ln() + (1.0 - y_eff) * (1.0 - p).ln();
        }
        // Mild Gaussian prior centered at 4.0 (sigma = 2.0) prevents +/-infinity collapse at 0/24 or 24/24.
        let prior = -0.5 * (((theta - 4.0) as f64) / 2.0).powi(2);
        let log_post = ll + prior;
        if log_post > best_log_post {
            best_log_post = log_post;
            best_theta = theta;
        }
    }

    let theta_zipf = best_theta.clamp(THETA_MIN, THETA_MAX);
    let theta_sigma = (0.35 + 0.15 * foils_claimed as f32).clamp(SIGMA_MIN, SIGMA_MAX);
    let cefr_estimate = cefr_from_theta(theta_zipf).to_string();

    Ok(DiagnosticScore {
        theta_zipf,
        theta_sigma,
        cefr_estimate,
        real_words_known: real_known,
        real_words_total: real_items.len(),
        foils_claimed_known: foils_claimed,
        false_alarm_rate,
    })
}

/// Computes minimum dwell duration in milliseconds for passive sightings scaled by sentence length.
pub fn required_passive_dwell_ms(token_count: usize) -> u64 {
    BASE_PASSIVE_DWELL_MS.max((token_count as u64).saturating_mul(120))
}

/// Tracks per-session lookup caps and performs online asymmetric IRT updates.
#[derive(Debug, Default, Clone)]
pub struct IrtEstimator {
    /// `(session_id, item_id)` already updated by `ClickedLookup` in the active session.
    session_lookup_seen: HashSet<(i64, i64)>,
}

impl IrtEstimator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks `(session_id, item_id)` as having already consumed its per-session lookup IRT cap.
    pub fn mark_session_lookup_recorded(&mut self, session_id: i64, item_id: i64) {
        self.session_lookup_seen.insert((session_id, item_id));
    }

    /// Applies one asymmetric online Bayesian/SGD IRT update to `profile` if all guard conditions pass.
    pub fn update_profile(
        &mut self,
        profile: &mut UserProfile,
        evidence: &IrtEvidence,
        now_ms: i64,
    ) -> Option<IrtUpdateDelta> {
        let (y, omega, zipf) = match *evidence {
            IrtEvidence::ClickedLookup {
                session_id,
                item_id,
                zipf_score,
                is_lore,
                ocr_confidence,
            } => {
                if is_lore || ocr_confidence < MIN_OCR_CONFIDENCE_FOR_IRT {
                    return None;
                }
                if let Some(sid) = session_id {
                    if !self.session_lookup_seen.insert((sid, item_id)) {
                        return None;
                    }
                }
                (0.0_f32, 1.00_f32, zipf_score)
            }
            IrtEvidence::FsrsAgain {
                card_state_before,
                zipf_score,
                is_lore,
            } => {
                if is_lore
                    || !matches!(card_state_before, CardState::Review | CardState::Relearning)
                {
                    return None;
                }
                (0.0_f32, 0.80_f32, zipf_score)
            }
            IrtEvidence::FsrsGoodOrEasy {
                reps_after,
                scheduled_days_after,
                zipf_score,
                is_lore,
            } => {
                if is_lore || reps_after < 2 || scheduled_days_after < 3 {
                    return None;
                }
                (1.0_f32, 0.60_f32, zipf_score)
            }
            IrtEvidence::MarkedKnown {
                zipf_score,
                is_lore,
            } => {
                if is_lore {
                    return None;
                }
                (1.0_f32, 1.00_f32, zipf_score)
            }
            IrtEvidence::PassiveSighting {
                zipf_score,
                is_lore,
                ocr_confidence,
                dwell_ms,
                token_count,
                was_fast_skipped,
                was_full_translated,
            } => {
                if is_lore
                    || ocr_confidence < MIN_OCR_CONFIDENCE_FOR_IRT
                    || was_fast_skipped
                    || was_full_translated
                    || dwell_ms < required_passive_dwell_ms(token_count)
                    || zipf_score < profile.theta_zipf - 1.2
                {
                    return None;
                }
                (1.0_f32, 0.06_f32, zipf_score)
            }
        };

        if !zipf.is_finite() {
            return None;
        }

        let theta_before = profile.theta_zipf.clamp(THETA_MIN, THETA_MAX);
        let sigma_before = profile.theta_sigma.clamp(SIGMA_MIN, SIGMA_MAX);

        let p = know_probability(zipf, theta_before);
        let eta = 0.08 + 0.18 * (sigma_before / SIGMA_MAX);
        let theta_after =
            (theta_before - eta * omega * IRT_SLOPE_ALPHA * (y - p)).clamp(THETA_MIN, THETA_MAX);
        let sigma_after = (sigma_before * (1.0 - 0.015 * omega)).max(SIGMA_MIN);

        profile.theta_zipf = theta_after;
        profile.theta_sigma = sigma_after;
        profile.cefr_estimate = cefr_from_theta(theta_after).to_string();
        profile.updated_at = now_ms;

        Some(IrtUpdateDelta {
            theta_before,
            theta_after,
            sigma_before,
            sigma_after,
            observation_y: y,
            weight_omega: omega,
            predicted_p: p,
        })
    }

    /// Reverses a prior IRT update (e.g., when a clicked OOV token is retroactively marked `ignored_lore`).
    pub fn revert_delta(profile: &mut UserProfile, delta: &IrtUpdateDelta, now_ms: i64) {
        let shift = delta.theta_after - delta.theta_before;
        profile.theta_zipf = (profile.theta_zipf - shift).clamp(THETA_MIN, THETA_MAX);
        profile.theta_sigma = delta.sigma_before.clamp(SIGMA_MIN, SIGMA_MAX);
        profile.cefr_estimate = cefr_from_theta(profile.theta_zipf).to_string();
        profile.updated_at = now_ms;
    }

    /// Classifies a stabilized sentence into `i+0` / `i+1` / `i+2+` and selects up to 2 target
    /// micro-underlines (`learning-science.md` §12.4).
    pub fn classify_sentence(
        profile: &UserProfile,
        scheduler: &FsrsScheduler,
        units: &[SentenceLexicalUnit],
        now_ms: i64,
    ) -> SentenceClassification {
        let mut seen_keys = HashSet::new();
        let mut real_units: Vec<(&SentenceLexicalUnit, f32, bool)> = Vec::new();
        let mut due_card_keys = Vec::new();

        for unit in units {
            if unit.is_lore || unit.is_ocr_artifact {
                continue;
            }
            let key_norm = unit.canonical_key.trim().to_lowercase();
            if key_norm.is_empty() || !seen_keys.insert(key_norm.clone()) {
                continue;
            }

            let is_due_card = unit
                .fsrs_card
                .as_ref()
                .is_some_and(|c| !c.suspended && c.due_at <= now_ms);
            if is_due_card {
                due_card_keys.push(key_norm);
            }

            let known_prob = if unit.user_known_override {
                1.0
            } else if let Some(card) = &unit.fsrs_card {
                if card.stability >= 14.0 {
                    1.0
                } else if card.state == CardState::New || card.stability <= 0.0 {
                    0.0
                } else {
                    scheduler.card_retrievability(card, now_ms)
                }
            } else {
                let zipf = unit.zipf_score.unwrap_or(2.5);
                know_probability(zipf, profile.theta_zipf)
            };

            real_units.push((unit, known_prob, is_due_card));
        }

        let real_token_count = real_units.len();
        let mut unknown_candidates: Vec<(&SentenceLexicalUnit, f32, bool)> = real_units
            .iter()
            .copied()
            .filter(|&(_, prob, _)| prob < UNKNOWN_PROB_THRESHOLD)
            .collect();

        let unknown_count = unknown_candidates.len();
        let unknown_keys: Vec<String> = unknown_candidates
            .iter()
            .map(|(u, _, _)| u.canonical_key.clone())
            .collect();

        let coverage = if real_token_count == 0 {
            1.0
        } else {
            (1.0 - (unknown_count as f32 / real_token_count as f32)).clamp(0.0, 1.0)
        };

        let min_cov = if real_token_count < 15 { 0.85 } else { 0.94 };
        let status = if unknown_count == 0 {
            SentenceIPlus1Status::IPlus0
        } else if (1..=2).contains(&unknown_count) && coverage >= min_cov {
            SentenceIPlus1Status::IPlus1
        } else {
            SentenceIPlus1Status::IPlus2Plus
        };

        // Rank unknown candidates so at most MAX_HIGHLIGHTED_TARGETS (2) underlines render per line.
        unknown_candidates.sort_by(|(a, a_prob, a_due), (b, b_prob, b_due)| {
            // 1. Due FSRS cards first
            b_due
                .cmp(a_due)
                // 2. Recurring unsaved encounters (N >= 3)
                .then_with(|| (b.seen_count >= 3).cmp(&(a.seen_count >= 3)))
                // 3. Oxford 3k / 5k priority
                .then_with(|| {
                    (b.is_oxford_3k || b.is_oxford_5k).cmp(&(a.is_oxford_3k || a.is_oxford_5k))
                })
                // 4. Zipf closest to theta_zipf (peak i+1 leverage)
                .then_with(|| {
                    let da = a
                        .zipf_score
                        .map(|z| (z - profile.theta_zipf).abs())
                        .unwrap_or(9.9);
                    let db = b
                        .zipf_score
                        .map(|z| (z - profile.theta_zipf).abs())
                        .unwrap_or(9.9);
                    da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| {
                    a_prob
                        .partial_cmp(b_prob)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.char_start.cmp(&b.char_start))
        });

        let highlighted_targets = unknown_candidates
            .into_iter()
            .take(MAX_HIGHLIGHTED_TARGETS)
            .map(|(u, prob, is_due)| HighlightTarget {
                canonical_key: u.canonical_key.clone(),
                surface: u.surface.clone(),
                char_start: u.char_start,
                char_end: u.char_end,
                known_prob: prob,
                zipf_score: u.zipf_score,
                is_due_fsrs_card: is_due,
                is_recurring_nudge: u.fsrs_card.is_none() && u.seen_count >= 3,
            })
            .collect();

        SentenceClassification {
            status,
            coverage,
            real_token_count,
            unknown_count,
            unknown_keys,
            highlighted_targets,
            due_card_keys,
            show_clause_breakdown_chip: status == SentenceIPlus1Status::IPlus2Plus,
        }
    }
}
