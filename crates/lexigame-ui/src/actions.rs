use lexigame_types::{
    CardState, DockEdge, DockState, FontProfile, GameProfile, GameplayHintMode,
    LexiGameSentenceAnalysis, LookupRequest, MweMatch, NormalizedRect, OcrSnapshot, RegisterTag,
    ReviewRating, SentenceIPlus1Status, SourceMode, UserProfile, WordLookupResult,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Active tab inside the Expanded Companion Dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanionTab {
    #[default]
    Watch,
    Snip,
    Review,
    Settings,
}

/// Payload emitted when the user clicks `Save Card` in the Learning Drawer or stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveCardPayload {
    pub lemma: String,
    pub surface: String,
    pub sentence: String,
    pub context_sense_zh: String,
    pub literal_gloss_zh: Option<String>,
    pub hint_tier0_struct: Option<String>,
    pub hint_tier1_cue: Option<String>,
    pub ipa: Option<String>,
    pub register_tag: Option<RegisterTag>,
    pub pragmatic_note: Option<String>,
    pub crop_artifact_id: Option<String>,
    pub target_bbox_norm: Option<NormalizedRect>,
    pub analysis: Option<LexiGameSentenceAnalysis>,
    pub game_id: String,
}

/// Payload emitted when the user saves settings, ROI, or calibration changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileUpdatePayload {
    pub user_profile: UserProfile,
    pub game_profile: GameProfile,
    pub overlay_config: lexigame_types::OverlayConfig,
    pub settings: UiSettingsState,
}

/// Semantic UI actions emitted from `lexigame-ui` to `lexigame-app` (`Seam 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiAction {
    LookupWord(LookupRequest),
    LookupSpan(LookupRequest),
    RequestSentenceAnalysis(LookupRequest),
    SaveCard(SaveCardPayload),
    MarkKnown {
        lemma: String,
        surface: String,
    },
    IgnoreLore {
        surface: String,
        game_id: String,
    },
    PlayTts {
        text: String,
        cache_key: Option<String>,
        speech_rate: f32,
    },
    ReviewAnswer {
        card_id: i64,
        context_id: i64,
        rating: ReviewRating,
        max_hint_tier_used: u8,
        duration_ms: u32,
    },
    ToggleClickThrough(bool),
    SwitchMode(CompanionTab),
    StartSnip {
        source_mode: SourceMode,
        roi_norm: Option<NormalizedRect>,
    },
    StartDiagnostic,
    UpdateProfile(ProfileUpdatePayload),
    TestConnection {
        endpoint: String,
        model: String,
        api_key: String,
    },
    ChangeDockState(DockState),
    RequestVlmDeepRead {
        snapshot_id: Uuid,
        crop_artifact_id: Option<String>,
    },
}

/// BYOK LLM endpoint settings (`nlp-and-translation` Mode A vs Mode B offline fallback).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmSettings {
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
    pub status_message: Option<String>,
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            endpoint: "https://api.openai.com/v1/chat/completions".to_string(),
            model: "gpt-4o-mini".to_string(),
            api_key: String::new(),
            status_message: None,
        }
    }
}

/// Configurable global hotkey display bindings shown in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyBindings {
    pub snip: String,
    pub cursor_lookup: String,
    pub toggle_watch: String,
    pub toggle_click_through: String,
    pub toggle_dock: String,
    pub analyze_sentence: String,
    pub save_card: String,
    pub reveal_hint: String,
}

impl Default for HotkeyBindings {
    fn default() -> Self {
        Self {
            snip: "Ctrl+Shift+S".to_string(),
            cursor_lookup: "Ctrl+Shift+D".to_string(),
            toggle_watch: "Ctrl+Shift+W".to_string(),
            toggle_click_through: "Ctrl+Shift+L".to_string(),
            toggle_dock: "Ctrl+Shift+H".to_string(),
            analyze_sentence: "Ctrl+Shift+A".to_string(),
            save_card: "S".to_string(),
            reveal_hint: "Space".to_string(),
        }
    }
}

/// Persistent UI preferences editable in the Settings panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiSettingsState {
    pub llm: LlmSettings,
    pub offline_mode_b: bool,
    pub hotkeys: HotkeyBindings,
    pub gameplay_hint_mode: GameplayHintMode,
    pub auto_collapse_secs: u32,
    pub peek_on_new_subtitle: bool,
    pub preferred_edge: DockEdge,
    pub preferred_font_profile: FontProfile,
}

impl Default for UiSettingsState {
    fn default() -> Self {
        Self {
            llm: LlmSettings::default(),
            offline_mode_b: false,
            hotkeys: HotkeyBindings::default(),
            gameplay_hint_mode: GameplayHintMode::FlowInstant,
            auto_collapse_secs: 0,
            peek_on_new_subtitle: true,
            preferred_edge: DockEdge::Right,
            preferred_font_profile: FontProfile::Auto,
        }
    }
}

/// Enriched Mode A subtitle utterance rendered in the Live Stream.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamUtterance {
    pub snapshot: OcrSnapshot,
    pub i_plus_1_status: SentenceIPlus1Status,
    pub sentence_coverage: f32,
    /// Reading indices of `i+1` target words (capped at 2 per line in UI rendering).
    pub target_word_indices: Vec<usize>,
    /// Reading indices of words that are due FSRS cards (amber noticing dot).
    pub due_word_indices: Vec<usize>,
    /// Reading indices of auto-filtered or ignored lore tokens.
    pub lore_word_indices: Vec<usize>,
    /// Multi-word expressions overlapping tokens in this utterance.
    pub mwe_spans: Vec<MweMatch>,
}

impl StreamUtterance {
    pub fn from_snapshot(snapshot: OcrSnapshot) -> Self {
        Self {
            snapshot,
            i_plus_1_status: SentenceIPlus1Status::IPlus0,
            sentence_coverage: 1.0,
            target_word_indices: Vec::new(),
            due_word_indices: Vec::new(),
            lore_word_indices: Vec::new(),
            mwe_spans: Vec::new(),
        }
    }
}

/// State of the Mode B Frozen-Frame Snip & Cursor Canvas.
#[derive(Debug, Clone, Default)]
pub struct SnipCanvasState {
    pub image_rgba: Option<(u32, u32, Vec<u8>)>,
    pub snapshot: Option<OcrSnapshot>,
    pub active_roi_norm: Option<NormalizedRect>,
    pub draw_roi_mode: bool,
    pub texture_dirty: bool,
    pub last_drag_hint: Option<String>,
}

/// State of the 4-Stage Learning Drawer.
#[derive(Debug, Clone, Default)]
pub struct LearningDrawerState {
    pub active_request: Option<LookupRequest>,
    pub active_lookup: Option<WordLookupResult>,
    pub active_analysis: Option<LexiGameSentenceAnalysis>,
    pub analysis_loading: bool,
    /// Currently revealed hint tier (`0..=3`).
    pub revealed_tier: u8,
    pub in_deck_count: u32,
    pub save_toast: Option<String>,
    pub expanded_secondary_senses: bool,
}

impl LearningDrawerState {
    pub fn open_lookup(
        &mut self,
        request: LookupRequest,
        lookup: WordLookupResult,
        in_deck_count: u32,
        hint_mode: GameplayHintMode,
    ) {
        self.active_request = Some(request);
        self.active_lookup = Some(lookup);
        self.in_deck_count = in_deck_count;
        self.save_toast = None;
        self.expanded_secondary_senses = false;
        self.revealed_tier = match hint_mode {
            GameplayHintMode::FlowInstant => 2,
            GameplayHintMode::Scaffolded => 0,
        };
    }

    pub fn set_analysis(&mut self, analysis: LexiGameSentenceAnalysis) {
        self.active_analysis = Some(analysis);
        self.analysis_loading = false;
        self.revealed_tier = self.revealed_tier.max(3);
    }
}

/// One Dual-Coding Cloze card presented in Post-Session Mini-Review.
#[derive(Debug, Clone, PartialEq)]
pub struct ClozeReviewItem {
    pub card_id: i64,
    pub context_id: i64,
    pub game_id: String,
    pub target_lemma: String,
    pub target_surface: String,
    pub sentence_text: String,
    pub cloze_masked_text: String,
    pub hint_tier0_struct: Option<String>,
    pub hint_tier1_cue: Option<String>,
    pub context_sense_zh: String,
    pub literal_gloss_zh: Option<String>,
    pub ipa: Option<String>,
    pub register_tag: Option<RegisterTag>,
    pub pragmatic_note: Option<String>,
    pub target_bbox_rel: Option<NormalizedRect>,
    pub screenshot_rgba: Option<(u32, u32, Vec<u8>)>,
    pub tts_audio_path: Option<String>,
    pub clause_breakdown: Option<LexiGameSentenceAnalysis>,
    pub state: CardState,
    pub reps: u32,
    pub next_intervals_preview: [String; 4],
}

/// State of the Post-Session Mini-Review view.
#[derive(Debug, Clone, Default)]
pub struct ClozeReviewState {
    pub queue: Vec<ClozeReviewItem>,
    pub current_index: usize,
    /// `0` = cloze + Tier 0 struct, `1` = Tier 1 cue, `2` = full reveal + unblurred crop, `3` = Tier 3 breakdown
    pub current_hint_tier: u8,
    pub max_hint_tier_used: u8,
    pub card_opened_ms: u64,
    pub completed_in_session: usize,
    pub typed_attempt: String,
}

impl ClozeReviewState {
    pub fn current_item(&self) -> Option<&ClozeReviewItem> {
        self.queue.get(self.current_index)
    }

    pub fn reset_card_progress(&mut self, now_ms: u64) {
        self.current_hint_tier = 0;
        self.max_hint_tier_used = 0;
        self.card_opened_ms = now_ms;
        self.typed_attempt.clear();
    }

    pub fn advance_hint(&mut self) {
        if self.current_hint_tier < 3 {
            self.current_hint_tier += 1;
            self.max_hint_tier_used = self.max_hint_tier_used.max(self.current_hint_tier);
        }
    }

    pub fn reveal_answer(&mut self) {
        self.current_hint_tier = self.current_hint_tier.max(2);
        self.max_hint_tier_used = self.max_hint_tier_used.max(2);
    }

    /// Hint-capped FSRS grading guard (`learning-science.md` §7 & §14).
    pub fn recommended_max_rating(&self) -> ReviewRating {
        match self.max_hint_tier_used {
            0 => ReviewRating::Easy,
            1 => ReviewRating::Good,
            _ => ReviewRating::Again,
        }
    }
}

/// One item in the 24-item stratified Zipf IRT diagnostic probe (`learning-science.md` §12.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticItem {
    pub word: String,
    pub zipf_stratum: f32,
    pub is_foil: bool,
    pub hint: String,
}

/// Interactive state for the 24-item IRT Diagnostic Modal.
#[derive(Debug, Clone)]
pub struct DiagnosticModalState {
    pub open: bool,
    pub items: Vec<DiagnosticItem>,
    pub answers: Vec<Option<bool>>,
    pub current_index: usize,
    pub estimated_theta: Option<f32>,
    pub estimated_cefr: Option<String>,
}

impl Default for DiagnosticModalState {
    fn default() -> Self {
        let items = default_diagnostic_items();
        let len = items.len();
        Self {
            open: false,
            items,
            answers: vec![None; len],
            current_index: 0,
            estimated_theta: None,
            estimated_cefr: None,
        }
    }
}

impl DiagnosticModalState {
    pub fn open_fresh(&mut self) {
        self.open = true;
        self.answers.fill(None);
        self.current_index = 0;
        self.estimated_theta = None;
        self.estimated_cefr = None;
    }

    pub fn answer_current(&mut self, known: bool) {
        if self.current_index < self.items.len() {
            self.answers[self.current_index] = Some(known);
            if self.current_index + 1 < self.items.len() {
                self.current_index += 1;
            } else {
                let (theta, cefr) = self.compute_estimate();
                self.estimated_theta = Some(theta);
                self.estimated_cefr = Some(cefr);
            }
        }
    }

    pub fn is_complete(&self) -> bool {
        self.answers.iter().all(|a| a.is_some())
    }

    pub fn answered_count(&self) -> usize {
        self.answers.iter().filter(|a| a.is_some()).count()
    }

    /// Computes 1PL Zipf IRT estimate with foil false-claim adjustment.
    pub fn compute_estimate(&self) -> (f32, String) {
        let mut foil_claims = 0usize;
        let mut foil_total = 0usize;
        let mut weighted_sum = 0.0_f32;
        let mut count = 0usize;

        for (item, ans) in self.items.iter().zip(self.answers.iter()) {
            let Some(known) = ans else { continue };
            if item.is_foil {
                foil_total += 1;
                if *known {
                    foil_claims += 1;
                }
            } else {
                count += 1;
                if *known {
                    weighted_sum += 1.0;
                }
            }
        }

        if count == 0 {
            return (4.0, "B1".to_string());
        }

        let raw_ratio = weighted_sum / (count as f32);
        let penalty = if foil_total > 0 {
            (foil_claims as f32 / foil_total as f32) * 0.25
        } else {
            0.0
        };
        let adjusted_ratio = (raw_ratio - penalty).clamp(0.0, 1.0);
        // Map [0..1] across Zipf [5.4 .. 2.2]
        let theta = (5.4 - adjusted_ratio * 3.2).clamp(1.5, 6.5);
        let cefr = theta_to_cefr(theta).to_string();
        (theta, cefr)
    }
}

/// Maps `theta_zipf` to an approximate CEFR proficiency band.
pub fn theta_to_cefr(theta: f32) -> &'static str {
    if theta >= 4.6 {
        "A2"
    } else if theta >= 4.0 {
        "B1"
    } else if theta >= 3.4 {
        "B2"
    } else if theta >= 2.8 {
        "C1"
    } else {
        "C2"
    }
}

/// Default 24-item stratified Zipf probe (`6 strata × 3-4 real words + 2 foil non-words`).
pub fn default_diagnostic_items() -> Vec<DiagnosticItem> {
    vec![
        DiagnosticItem {
            word: "guard".into(),
            zipf_stratum: 5.0,
            is_foil: false,
            hint: "n./v.".into(),
        },
        DiagnosticItem {
            word: "trust".into(),
            zipf_stratum: 5.0,
            is_foil: false,
            hint: "n./v.".into(),
        },
        DiagnosticItem {
            word: "arrive".into(),
            zipf_stratum: 5.0,
            is_foil: false,
            hint: "v.".into(),
        },
        DiagnosticItem {
            word: "narrow".into(),
            zipf_stratum: 5.0,
            is_foil: false,
            hint: "adj.".into(),
        },
        DiagnosticItem {
            word: "pledge".into(),
            zipf_stratum: 4.4,
            is_foil: false,
            hint: "n./v.".into(),
        },
        DiagnosticItem {
            word: "summon".into(),
            zipf_stratum: 4.4,
            is_foil: false,
            hint: "v.".into(),
        },
        DiagnosticItem {
            word: "vessel".into(),
            zipf_stratum: 4.4,
            is_foil: false,
            hint: "n.".into(),
        },
        DiagnosticItem {
            word: "ambush".into(),
            zipf_stratum: 4.4,
            is_foil: false,
            hint: "n./v.".into(),
        },
        DiagnosticItem {
            word: "forfeit".into(),
            zipf_stratum: 3.9,
            is_foil: false,
            hint: "v./n.".into(),
        },
        DiagnosticItem {
            word: "reluctant".into(),
            zipf_stratum: 3.9,
            is_foil: false,
            hint: "adj.".into(),
        },
        DiagnosticItem {
            word: "barricade".into(),
            zipf_stratum: 3.9,
            is_foil: false,
            hint: "n./v.".into(),
        },
        DiagnosticItem {
            word: "ward off".into(),
            zipf_stratum: 3.9,
            is_foil: false,
            hint: "phr. v.".into(),
        },
        DiagnosticItem {
            word: "dranvel".into(),
            zipf_stratum: 3.6,
            is_foil: true,
            hint: "probe".into(),
        },
        DiagnosticItem {
            word: "heed".into(),
            zipf_stratum: 3.4,
            is_foil: false,
            hint: "v./n.".into(),
        },
        DiagnosticItem {
            word: "forsake".into(),
            zipf_stratum: 3.4,
            is_foil: false,
            hint: "v.".into(),
        },
        DiagnosticItem {
            word: "covenant".into(),
            zipf_stratum: 3.4,
            is_foil: false,
            hint: "n.".into(),
        },
        DiagnosticItem {
            word: "blight".into(),
            zipf_stratum: 2.9,
            is_foil: false,
            hint: "n./v.".into(),
        },
        DiagnosticItem {
            word: "heresy".into(),
            zipf_stratum: 2.9,
            is_foil: false,
            hint: "n.".into(),
        },
        DiagnosticItem {
            word: "usurp".into(),
            zipf_stratum: 2.9,
            is_foil: false,
            hint: "v.".into(),
        },
        DiagnosticItem {
            word: "stalwart".into(),
            zipf_stratum: 2.9,
            is_foil: false,
            hint: "adj.".into(),
        },
        DiagnosticItem {
            word: "sprellic".into(),
            zipf_stratum: 2.7,
            is_foil: true,
            hint: "probe".into(),
        },
        DiagnosticItem {
            word: "obsequious".into(),
            zipf_stratum: 2.4,
            is_foil: false,
            hint: "adj.".into(),
        },
        DiagnosticItem {
            word: "beseech".into(),
            zipf_stratum: 2.4,
            is_foil: false,
            hint: "v.".into(),
        },
        DiagnosticItem {
            word: "harbinger".into(),
            zipf_stratum: 2.4,
            is_foil: false,
            hint: "n.".into(),
        },
    ]
}
