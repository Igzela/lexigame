use thiserror::Error;

/// Unified error enum shared across LexiGame crates.
#[derive(Debug, Error)]
pub enum LexiGameError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("database error: {0}")]
    Database(String),

    #[error("OS platform error: {0}")]
    OsPlatform(String),

    #[error("screen capture error: {0}")]
    Capture(String),

    #[error("protected/DRM or black frame detected")]
    DrmProtected,

    #[error("global hotkey error: {0}")]
    Hotkey(String),

    #[error("audio playback error: {0}")]
    Audio(String),

    #[error("OCR error: {0}")]
    Ocr(String),

    #[error("NLP error: {0}")]
    Nlp(String),

    #[error("translation provider error: {0}")]
    Translation(String),

    #[error("TTS synthesis error: {0}")]
    Tts(String),

    #[error("invalid configuration: {0}")]
    Config(String),

    #[error("unsupported operation on current platform: {0}")]
    Unsupported(String),
}

pub type Result<T> = std::result::Result<T, LexiGameError>;
