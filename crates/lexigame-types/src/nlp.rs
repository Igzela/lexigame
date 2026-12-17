use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::ocr::byte_range_for_char_span;
use crate::sla::GameProfile;

/// Situational register classification (`nlp-and-translation.md` §3.3 & `learning-science.md` §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegisterTag {
    #[default]
    Everyday,
    LiteraryArchaic,
    GamingSlang,
    Formal,
    Colloquial,
}

/// Word-level `i+1` / lore classification emitted by Tier 1 lookup + SLA filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WordFamiliarityStatus {
    Known,
    TargetIPlus1,
    RarePlus2,
    ProperNounLore,
    OcrArtifactSuspect,
}

/// Sentence-level `i+1` classification (`learning-science.md` §12.4 & §13.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SentenceIPlus1Status {
    #[serde(rename = "i+0")]
    IPlus0,
    #[serde(rename = "i+1")]
    IPlus1,
    #[serde(rename = "i+2+")]
    IPlus2Plus,
}

/// Category of matched multi-word expression in `mwe_lexicon`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MweCategory {
    GamingSlang,
    PhrasalVerb,
    Idiom,
    Collocation,
}

/// Single POS-scoped definition containing both Tier 1 English cue and Tier 2 Chinese sense.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordDefinition {
    pub pos: String,
    pub zh: String,
    pub en: String,
}

/// Corpus frequency metadata from SUBTLEX-US and ECDICT/BNC/COCA.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WordFrequencyInfo {
    pub subtlex_zipf: Option<f32>,
    pub bnc_rank: u32,
    pub frq_rank: u32,
    pub collins: u8,
    pub oxford_core: bool,
    pub tags: Vec<String>,
}

/// Pedagogical & lore classification metadata for a looked-up token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WordClassification {
    pub is_proper_noun: bool,
    pub is_proper_noun_candidate: bool,
    pub is_gaming_slang: bool,
    pub lore_score: f32,
    pub i_plus_1_status: WordFamiliarityStatus,
}

/// Multi-word expression spanning or overlapping the clicked token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MweMatch {
    pub phrase_lower: String,
    pub category: MweCategory,
    pub separable: bool,
    pub char_start: usize,
    pub char_end: usize,
    pub pos: Option<String>,
    pub ipa_us: Option<String>,
    pub translation_zh: String,
    pub explanation_zh: Option<String>,
}

/// Instant offline `< 30 ms` word & morphology lookup result (Seam 4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WordLookupResult {
    pub latency_ms: f32,
    pub surface: String,
    pub lemma: String,
    pub contextual_pos: String,
    pub morph_tag: String,
    pub morph_note: Option<String>,
    pub ipa_us: Option<String>,
    pub ipa_uk: Option<String>,
    pub lemma_ipa_us: Option<String>,
    pub definitions: Vec<WordDefinition>,
    pub frequency: WordFrequencyInfo,
    pub classification: WordClassification,
    pub overlapping_mwes: Vec<MweMatch>,
    pub register_tag: RegisterTag,
    pub tts_cache_key: String,
}

/// Syntactic role enum matching `LexiGameSentenceAnalysis.literal_mapping[].syntactic_role`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyntacticRole {
    Subject,
    Predicate,
    Object,
    Complement,
    Adverbial,
    Modifier,
    ClauseMarker,
    Interjection,
}

/// Chunk-by-chunk literal structural alignment entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiteralMappingItem {
    pub en_span: String,
    /// `[char_start, char_end]` relative to `source_text`.
    pub char_range: [usize; 2],
    pub literal_zh: String,
    pub syntactic_role: SyntacticRole,
}

/// Main clause skeleton extracted during sentence breakdown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainClause {
    pub span: String,
    pub subject: String,
    pub verb_phrase: String,
    pub object_or_complement: Option<String>,
}

/// Subordinate clause taxonomy matching `LexiGameSentenceAnalysis`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseType {
    Relative,
    Adverbial,
    Noun,
    Participial,
    Infinitive,
    Appositive,
    Conditional,
}

/// Subordinate or modifying clause description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubordinateClause {
    pub clause_type: ClauseType,
    pub connector: Option<String>,
    pub span: String,
    pub modifies: Option<String>,
    pub function_zh: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrammaticalVoice {
    Active,
    Passive,
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrammaticalMood {
    Indicative,
    Imperative,
    Subjunctive,
    Conditional,
    ArchaicModal,
}

/// Tense, aspect, voice, and mood analysis for the sentence predicate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenseAspectMood {
    pub tense: String,
    pub aspect: String,
    pub voice: GrammaticalVoice,
    pub mood: GrammaticalMood,
    pub explanation_zh: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialConstructionKind {
    Inversion,
    Ellipsis,
    Cleft,
    Subjunctive,
    ArchaicSyntax,
    PassiveParticiple,
    Fronting,
    None,
}

/// Notable literary, archaic, or syntactic transformation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecialConstruction {
    pub kind: SpecialConstructionKind,
    pub span: String,
    pub explanation_zh: String,
}

/// Full structured clause & grammar breakdown (`句式拆解`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntacticBreakdown {
    pub sentence_pattern_zh: String,
    pub main_clause: MainClause,
    pub subordinate_clauses: Vec<SubordinateClause>,
    pub tense_aspect_mood: TenseAspectMood,
    pub special_constructions: Vec<SpecialConstruction>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChunkCategory {
    PhrasalVerb,
    Collocation,
    Idiom,
    GamingSlang,
    FixedFrame,
}

/// High-value lexical chunk or collocation highlighted in the sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollocationChunk {
    pub chunk: String,
    pub lemma_form: String,
    pub category: ChunkCategory,
    pub meaning_zh: String,
    pub usage_note_zh: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IPlus1ItemType {
    Vocabulary,
    GrammarPattern,
    PragmaticRegister,
}

/// Targeted pedagogical insight aligned with `i+1` and Cloze generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IPlus1Note {
    pub target_item: String,
    pub item_type: IPlus1ItemType,
    pub why_here_zh: String,
    pub register_tag: RegisterTag,
    pub cloze_hint_en: Option<String>,
}

/// Canonical strict-JSON sentence analysis payload shared between NLP providers,
/// UI Learning Drawer, and SQLite persistence (Seam 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LexiGameSentenceAnalysis {
    pub source_text: String,
    pub idiomatic_zh: String,
    pub literal_mapping: Vec<LiteralMappingItem>,
    pub syntactic_breakdown: SyntacticBreakdown,
    pub collocations_and_chunks: Vec<CollocationChunk>,
    pub i_plus_1_notes: Vec<IPlus1Note>,
}

impl LexiGameSentenceAnalysis {
    /// Recomputes `literal_mapping[].char_range` deterministically against `source_text`
    /// so integer-counting mistakes from LLM responses never break UI span highlighting (Seam 4).
    pub fn realign_char_ranges(&mut self) {
        let mut cursor_chars = 0usize;
        let total_chars = self.source_text.chars().count();

        for item in &mut self.literal_mapping {
            let trimmed = item.en_span.trim();
            if trimmed.is_empty() {
                continue;
            }

            // Prefer exact match starting at or after cursor_chars to preserve reading order.
            let search_byte_start =
                byte_range_for_char_span(&self.source_text, cursor_chars, total_chars)
                    .map(|(b, _)| b)
                    .unwrap_or(self.source_text.len());

            let found_byte = self.source_text[search_byte_start..]
                .find(&item.en_span)
                .map(|rel| search_byte_start + rel)
                .or_else(|| {
                    self.source_text[search_byte_start..]
                        .find(trimmed)
                        .map(|rel| search_byte_start + rel)
                })
                .or_else(|| self.source_text.find(&item.en_span))
                .or_else(|| self.source_text.find(trimmed))
                .or_else(|| {
                    find_case_insensitive(&self.source_text[search_byte_start..], trimmed)
                        .map(|rel| search_byte_start + rel)
                })
                .or_else(|| find_case_insensitive(&self.source_text, trimmed));

            if let Some(byte_start) = found_byte {
                let matched_len = if self.source_text[byte_start..].starts_with(&item.en_span) {
                    item.en_span.len()
                } else {
                    trimmed.len()
                };
                let char_start = self.source_text[..byte_start].chars().count();
                let char_len = self.source_text[byte_start..byte_start + matched_len]
                    .chars()
                    .count();
                let char_end = char_start + char_len;
                item.char_range = [char_start, char_end];
                if char_end >= cursor_chars {
                    cursor_chars = char_end;
                }
            }
        }
    }
}

fn find_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() || !haystack.is_ascii() || !needle.is_ascii() {
        return None;
    }
    let hay = haystack.as_bytes();
    let ned = needle.as_bytes();
    hay.windows(ned.len())
        .position(|w| w.eq_ignore_ascii_case(ned))
}

/// Context passed into `TranslatorProvider::analyze_sentence` (`nlp-and-translation.md` §3.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationContext {
    pub game_profile: GameProfile,
    pub preceding_lines: Vec<String>,
    pub known_gaming_terms: Vec<String>,
    pub proper_nouns_do_not_translate: Vec<String>,
    pub target_i_plus_1_words: Vec<String>,
    pub user_cefr_band: String,
}

/// Encoded audio clip format stored in Seam 5 cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioFormat {
    #[default]
    Wav,
    Opus,
}

/// Parameters for TTS audio generation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TtsSynthesisRequest {
    pub text: String,
    pub voice_key: String,
    pub speech_rate: f32,
}

/// Output clip produced by a `TtsProvider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtsAudioClip {
    pub cache_key: String,
    pub format: AudioFormat,
    pub bytes: Vec<u8>,
    pub duration_ms: Option<u32>,
}

/// Sentence translation and syntactic breakdown provider (Mode A LLM or Mode B Offline).
#[async_trait]
pub trait TranslatorProvider: Send + Sync {
    fn provider_id(&self) -> &str;

    fn supports_clause_breakdown(&self) -> bool;

    async fn analyze_sentence(
        &self,
        sentence: &str,
        ctx: &TranslationContext,
    ) -> Result<LexiGameSentenceAnalysis>;
}

/// TTS audio synthesis provider (Kokoro/Piper/WinRT/CLI fallback).
#[async_trait]
pub trait TtsProvider: Send + Sync {
    fn provider_id(&self) -> &str;

    fn voice_key(&self) -> &str;

    async fn synthesize(&self, req: &TtsSynthesisRequest) -> Result<TtsAudioClip>;
}
