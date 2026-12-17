//! Shared cross-module contracts (Seams 1-5) for LexiGame.
//!
//! All workspace crates communicate strictly through the strongly-typed structs,
//! enums, errors, storage layout helpers, and traits defined here.

pub mod error;
pub mod geometry;
pub mod nlp;
pub mod ocr;
pub mod platform;
pub mod sla;
pub mod storage;

pub use error::{LexiGameError, Result};
pub use geometry::{
    logical_extent_to_physical, logical_to_physical, CaptureFrame, NormalizedRect, PixelFormat,
    ScreenRectPx, SourceMode,
};
pub use nlp::{
    AudioFormat, ChunkCategory, ClauseType, CollocationChunk, GrammaticalMood, GrammaticalVoice,
    IPlus1ItemType, IPlus1Note, LexiGameSentenceAnalysis, LiteralMappingItem, MainClause,
    MweCategory, MweMatch, RegisterTag, SentenceIPlus1Status, SpecialConstruction,
    SpecialConstructionKind, SubordinateClause, SyntacticBreakdown, SyntacticRole, TenseAspectMood,
    TranslationContext, TranslatorProvider, TtsAudioClip, TtsProvider, TtsSynthesisRequest,
    WordClassification, WordDefinition, WordFamiliarityStatus, WordFrequencyInfo, WordLookupResult,
};
pub use ocr::{
    byte_range_for_char_span, slice_char_span, FontProfile, LookupRequest, OcrDimensions,
    OcrEngine, OcrEngineKind, OcrSentence, OcrSnapshot, OcrWord, SelectionMode,
};
pub use platform::{
    AudioSink, CaptureBackend, CaptureStatus, CtlAck, CtlCommand, CtlWireMessage, DockEdge,
    DockState, HotkeyAction, HotkeyRouter, OverlayConfig, OverlayInputEvent, OverlayMode,
    PlatformCapabilities, PlatformOverlay, SessionType,
};
pub use sla::{
    CardContext, CardState, FsrsCard, FsrsReviewLog, GameLoreEntry, GameProfile, GameplayHintMode,
    InteractionType, ItemType, LexicalItem, LoreEntityType, LoreUserStatus, PromptType,
    ReviewRating, UserProfile, FSRS5_DEFAULT_WEIGHTS,
};
pub use storage::StoragePaths;

/// Canonical reverse-DNS application ID used for Wayland `app_id`,
/// `.desktop` entry (`io.lexigame.LexiGame.desktop`), and XDG GlobalShortcuts portal.
pub const APP_ID: &str = "io.lexigame.LexiGame";
