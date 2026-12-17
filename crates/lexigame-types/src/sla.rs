use serde::{Deserialize, Serialize};

use crate::geometry::NormalizedRect;
use crate::nlp::RegisterTag;
use crate::ocr::FontProfile;

/// Official FSRS-5 19-parameter default vector (`w0..w18`) from `learning-science.md` §6.2.
pub const FSRS5_DEFAULT_WEIGHTS: [f32; 19] = [
    0.40255, 1.18385, 3.173, 15.69105, 7.1949, 0.5345, 1.4604, 0.0046, 1.54575, 0.1192, 1.01925,
    1.9395, 0.11, 0.29605, 2.2698, 0.2315, 2.9898, 0.51655, 0.6621,
];

/// Synchronized gameplay hint disclosure default (`verification-and-synthesis.md` §2.3 & §4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameplayHintMode {
    #[default]
    FlowInstant,
    Scaffolded,
}

/// Flashcard prompt style stored in `fsrs_cards.prompt_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptType {
    #[default]
    Cloze,
    ChunkRecall,
    PatternCloze,
}

/// Lexical item taxonomy stored in `lexical_items.item_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemType {
    Word,
    PhrasalVerb,
    Collocation,
    IdiomFrame,
    GamingSlang,
    Pattern,
}

/// Lore entity category stored in `game_lore_lexicon.entity_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoreEntityType {
    Person,
    Place,
    Item,
    Faction,
    Neologism,
    #[default]
    Unknown,
}

/// Lore override status stored in `game_lore_lexicon.user_status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoreUserStatus {
    #[default]
    AutoFiltered,
    IgnoredLore,
    AcceptedVocab,
}

/// Token encounter interaction type stored in `encounter_tokens.interaction_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionType {
    PassiveSeen,
    ClickedLookup,
    SavedCard,
    MarkedKnown,
    IgnoredLore,
}

/// Discrete FSRS card lifecycle state (`0=New, 1=Learning, 2=Review, 3=Relearning`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum CardState {
    #[default]
    New = 0,
    Learning = 1,
    Review = 2,
    Relearning = 3,
}

impl CardState {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::New),
            1 => Some(Self::Learning),
            2 => Some(Self::Review),
            3 => Some(Self::Relearning),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// FSRS review rating (`1=Again, 2=Hard, 3=Good, 4=Easy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ReviewRating {
    Again = 1,
    Hard = 2,
    Good = 3,
    Easy = 4,
}

impl ReviewRating {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Again),
            2 => Some(Self::Hard),
            3 => Some(Self::Good),
            4 => Some(Self::Easy),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Per-game ROI, typography, debounce, and register profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameProfile {
    pub game_id: String,
    pub game_title: String,
    pub genre: String,
    pub register_hint: RegisterTag,
    #[serde(default)]
    pub window_matchers: Vec<String>,
    pub subtitle_roi_norm: Option<NormalizedRect>,
    pub secondary_roi_norm: Option<NormalizedRect>,
    pub font_profile: FontProfile,
    pub debounce_ms: u32,
    pub max_wait_ms: u32,
    pub default_hint_mode: Option<GameplayHintMode>,
}

impl Default for GameProfile {
    fn default() -> Self {
        Self {
            game_id: "default".to_string(),
            game_title: "Default Game".to_string(),
            genre: "General".to_string(),
            register_hint: RegisterTag::Everyday,
            window_matchers: Vec::new(),
            subtitle_roi_norm: Some(NormalizedRect::new(0.10, 0.72, 0.80, 0.22)),
            secondary_roi_norm: None,
            font_profile: FontProfile::Auto,
            debounce_ms: 250,
            max_wait_ms: 1100,
            default_hint_mode: None,
        }
    }
}

/// Singleton user IRT calibration & FSRS-5 global profile (`user_profile` table).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserProfile {
    pub theta_zipf: f32,
    pub theta_sigma: f32,
    pub cefr_estimate: String,
    pub desired_retention: f32,
    pub fsrs_params: Vec<f32>,
    pub fsrs_params_version: u8,
    pub gameplay_hint_mode: GameplayHintMode,
    pub daily_review_cap: u32,
    pub updated_at: i64,
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            theta_zipf: 4.00,
            theta_sigma: 0.85,
            cefr_estimate: "B1".to_string(),
            desired_retention: 0.90,
            fsrs_params: FSRS5_DEFAULT_WEIGHTS.to_vec(),
            fsrs_params_version: 5,
            gameplay_hint_mode: GameplayHintMode::FlowInstant,
            daily_review_cap: 30,
            updated_at: 0,
        }
    }
}

/// Canonical vocabulary word, chunk, or pattern record (`lexical_items` table).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LexicalItem {
    pub item_id: i64,
    pub lemma: String,
    pub surface_display: String,
    pub item_type: ItemType,
    pub pos: String,
    pub ipa: Option<String>,
    pub zipf_score: Option<f32>,
    pub bnc_coca_band: Option<u32>,
    pub cefr_level: Option<String>,
    pub is_oxford_3k: bool,
    pub is_oxford_5k: bool,
    pub dict_payload_json: Option<String>,
    pub user_known_override: bool,
    pub seen_count: u32,
    pub lookup_count: u32,
    pub distinct_games_cnt: u32,
    pub first_seen_at: Option<i64>,
    pub last_seen_at: Option<i64>,
}

/// Game-scoped proper-noun & fantasy-lore filter entry (`game_lore_lexicon` table).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameLoreEntry {
    pub lore_id: i64,
    pub game_id: String,
    pub surface_norm: String,
    pub entity_type: LoreEntityType,
    pub auto_flag_score: f32,
    pub user_status: LoreUserStatus,
    pub seen_count: u32,
    pub updated_at: i64,
}

/// FSRS-5 memory state record (`fsrs_cards` table).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsrsCard {
    pub card_id: i64,
    pub item_id: i64,
    pub sense_id: String,
    pub prompt_type: PromptType,
    pub state: CardState,
    pub step: u32,
    pub stability: f64,
    pub difficulty: f64,
    pub elapsed_days: u32,
    pub scheduled_days: u32,
    pub reps: u32,
    pub lapses: u32,
    pub due_at: i64,
    pub last_review_at: Option<i64>,
    pub suspended: bool,
    pub created_at: i64,
}

/// Multimodal Dual-Coding context anchored to an FSRS card (`card_contexts` table).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardContext {
    pub context_id: i64,
    pub card_id: i64,
    pub encounter_id: Option<i64>,
    pub game_id: String,
    pub sentence_text: String,
    pub cloze_masked_text: String,
    pub target_span_start: usize,
    pub target_span_end: usize,
    pub target_bbox_rel_json: Option<String>,
    pub hint_tier0_struct: Option<String>,
    pub hint_tier1_cue: Option<String>,
    pub context_sense_zh: String,
    pub literal_gloss_zh: Option<String>,
    pub register_tag: Option<RegisterTag>,
    pub pragmatic_note: Option<String>,
    pub clause_breakdown_json: Option<String>,
    pub screenshot_crop_path: Option<String>,
    pub tts_audio_path: Option<String>,
    pub tts_voice_key: Option<String>,
    pub is_primary: bool,
    pub times_shown_in_review: u32,
    pub created_at: i64,
}

/// Immutable FSRS review event log (`fsrs_review_logs` table).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsrsReviewLog {
    pub log_id: i64,
    pub card_id: i64,
    pub context_id_shown: Option<i64>,
    pub rating: ReviewRating,
    pub state_before: CardState,
    pub stability_before: f64,
    pub difficulty_before: f64,
    pub elapsed_days: u32,
    pub scheduled_days: u32,
    pub review_duration_ms: Option<u32>,
    pub max_hint_tier_used: u8,
    pub reviewed_at: i64,
}
