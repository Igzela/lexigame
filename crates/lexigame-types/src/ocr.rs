use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::Result;
use crate::geometry::{CaptureFrame, NormalizedRect, SourceMode};

/// OCR backend identifier emitted in `OcrSnapshot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrEngineKind {
    OnnxPpOcrV4,
    OnnxPpOcrV5,
    OnnxPpOcrV6,
    WinrtOcr,
    Tesseract5,
    VlmFallback,
}

/// Typography scaling strategy (`ocr-and-selection.md` §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontProfile {
    #[default]
    Auto,
    AntiAliased,
    Pixel,
}

/// Selection granularity from interactive stream or frozen snip canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionMode {
    Word,
    Phrase,
    Sentence,
}

/// Pixel dimensions of the source ROI image used for an OCR snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OcrDimensions {
    pub w: u32,
    pub h: u32,
}

/// Single word token produced by OCR with normalized bounding box and
/// exact 0-based Unicode scalar (`char`) offsets into its enclosing `OcrSentence::text` (Seam 3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrWord {
    pub reading_index: usize,
    pub line_index: usize,
    pub sentence_id: usize,
    pub raw_text: String,
    pub clean_text: String,
    /// 0-based Unicode scalar (`char`) start offset within `OcrSentence::text`.
    pub char_start: usize,
    /// 0-based exclusive Unicode scalar (`char`) end offset within `OcrSentence::text`.
    pub char_end: usize,
    pub confidence: f32,
    pub bbox_norm: NormalizedRect,
    pub joined_from_hyphen: bool,
}

/// Grouped sentence span over reading-order OCR words (Seam 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrSentence {
    pub sentence_id: usize,
    pub text: String,
    /// `[first_reading_index, last_reading_index]` range within `OcrSnapshot::words`.
    pub word_range: [usize; 2],
}

impl OcrSentence {
    /// Safely slices `self.text` by Unicode scalar (`char`) offsets `[start, end)`.
    pub fn slice_char_span(&self, start: usize, end: usize) -> Option<&str> {
        slice_char_span(&self.text, start, end)
    }
}

/// Converts 0-based Unicode scalar `[char_start, char_end)` indices into UTF-8 byte offsets.
pub fn byte_range_for_char_span(
    text: &str,
    char_start: usize,
    char_end: usize,
) -> Option<(usize, usize)> {
    if char_start > char_end {
        return None;
    }
    let total_chars = text.chars().count();
    if char_end > total_chars {
        return None;
    }
    let byte_start = if char_start == total_chars {
        text.len()
    } else {
        text.char_indices()
            .nth(char_start)
            .map(|(idx, _)| idx)
            .unwrap_or(text.len())
    };
    let byte_end = if char_end == total_chars {
        text.len()
    } else {
        text.char_indices()
            .nth(char_end)
            .map(|(idx, _)| idx)
            .unwrap_or(text.len())
    };
    Some((byte_start, byte_end))
}

/// Safely slices `text` using 0-based Unicode scalar `[char_start, char_end)` offsets.
pub fn slice_char_span(text: &str, char_start: usize, char_end: usize) -> Option<&str> {
    let (b_start, b_end) = byte_range_for_char_span(text, char_start, char_end)?;
    text.get(b_start..b_end)
}

/// Stabilized OCR recognition snapshot emitted to Companion UI (Seam 3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrSnapshot {
    pub snapshot_id: Uuid,
    pub frame_id: u64,
    pub timestamp_ms: u64,
    pub source_mode: SourceMode,
    pub engine: OcrEngineKind,
    pub latency_ms: u32,
    pub is_stream_update: bool,
    pub replaces_snapshot_id: Option<Uuid>,
    pub mean_confidence: f32,
    pub low_confidence_flag: bool,
    pub image_dimensions: OcrDimensions,
    pub crop_artifact_id: Option<String>,
    pub sentences: Vec<OcrSentence>,
    pub words: Vec<OcrWord>,
}

/// Payload emitted when a user clicks a token or drags a span across tokens (Seam 3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LookupRequest {
    pub snapshot_id: Uuid,
    pub selection_mode: SelectionMode,
    pub enclosing_sentence: String,
    pub selected_text: String,
    /// `[char_start, char_end]` relative to `enclosing_sentence`.
    pub clicked_char_span: [usize; 2],
    #[serde(default)]
    pub selected_word_indices: Vec<usize>,
    pub mean_ocr_confidence: f32,
    pub crop_artifact_id: Option<String>,
    pub line_bbox_norm: Option<NormalizedRect>,
    pub game_profile_id: String,
    pub trigger_vlm_refine: bool,
}

/// OCR recognition provider trait implemented in `lexigame-ocr` (Seam 1/3).
#[async_trait]
pub trait OcrEngine: Send + Sync {
    fn kind(&self) -> OcrEngineKind;

    async fn recognize(
        &self,
        frame: &CaptureFrame,
        font_profile: FontProfile,
    ) -> Result<OcrSnapshot>;

    fn warm_up(&self) -> Result<()>;
}
