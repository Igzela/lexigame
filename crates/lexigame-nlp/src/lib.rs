//! Offline `<30 ms` dictionary/morphology lookup, POS tagging, Mode A/B clause analysis,
//! and Dual-Coding TTS engine for LexiGame.

pub mod clause_analyzer;
pub mod grammar;
pub mod lexicon;
pub mod normalize;
pub mod pos_tagger;
pub mod translator;
pub mod tts;

pub use clause_analyzer::OfflineClauseAnalyzer;
pub use grammar::{
    ArchaicSyntaxConfig, FixedFrameRule, GrammarLexicon, InversionTriggerRule, ParticipialLeadRule,
    PassiveParticipialConfig, PhrasalParticleConfig, RelativeMarkerRule, SubordinatorRule,
    TenseAspectTemplate,
};
pub use lexicon::{
    ContractionRecord, InflectionRecord, IpaOverrideRecord, LexiconEntry, LexiconStore, MweRecord,
};
pub use lexigame_types::{
    AudioFormat, ChunkCategory, ClauseType, CollocationChunk, GrammaticalMood, GrammaticalVoice,
    IPlus1ItemType, IPlus1Note, LexiGameError, LexiGameSentenceAnalysis, LiteralMappingItem,
    LookupRequest, MainClause, MweCategory, MweMatch, RegisterTag, Result, SpecialConstruction,
    SpecialConstructionKind, StoragePaths, SubordinateClause, SyntacticBreakdown, SyntacticRole,
    TenseAspectMood, TranslationContext, TranslatorProvider, TtsAudioClip, TtsProvider,
    TtsSynthesisRequest, WordClassification, WordDefinition, WordFamiliarityStatus,
    WordFrequencyInfo, WordLookupResult,
};
pub use normalize::{
    find_token_at_char_span, normalize_ocr_text, normalize_word_key, tokenize_with_spans, TokenSpan,
};
pub use pos_tagger::{
    AveragedPerceptron, EmptyLexiconView, PosLexiconView, PosPrior, PosTagger, PtbTag, TaggedToken,
};
pub use translator::{
    build_translation_prompts, compute_translation_cache_key, gemini_response_schema,
    lexigame_analysis_gbnf, lexigame_analysis_json_schema, realign_char_ranges,
    validate_char_ranges, CachedTranslatorProvider, LlmProviderKind, LlmTranslator,
    LlmTranslatorConfig, RollingDialogueContext, TranslationCache,
};
#[cfg(target_os = "windows")]
pub use tts::WinRtTtsProvider;
pub use tts::{
    generate_pcm_wav, is_spd_say_available, normalize_tts_text, parse_wav_duration_ms,
    speak_live_via_spd_say, tts_cache_hash, CachedTtsProvider, EspeakNgTtsProvider,
    LinuxLocalTtsProvider, MockTtsProvider, OpenAiTtsConfig, OpenAiTtsProvider, PiperTtsProvider,
    TtsDiskCache,
};

/// Skeleton marker confirming NLP crate contracts link cleanly.
pub fn nlp_contracts_ready() -> bool {
    true
}
