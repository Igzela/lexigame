//! Tier 3 On-Demand Vision-LLM Fallback (`reqwest` with `rustls-tls`, zero `openssl-sys`)
//! for ornate, gothic, handwritten, or illegible game typography.

use std::io::Cursor;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use image::{DynamicImage, ImageFormat};
use lexigame_types::{
    CaptureFrame, FontProfile, LexiGameError, OcrDimensions, OcrEngine, OcrEngineKind, OcrSnapshot,
    Result,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::layout::{build_ocr_snapshot, LayoutConfig, RawWordDetection};
use crate::preprocess::{bgra_frame_to_rgb, guard_frame};

/// Supported HTTP Vision-LLM endpoint dialects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VlmProviderKind {
    #[default]
    OpenAiCompatible,
    Gemini,
}

/// Configuration for Tier 3 on-demand Vision-LLM OCR escalation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VlmConfig {
    pub provider: VlmProviderKind,
    pub endpoint_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub timeout_ms: u64,
}

impl Default for VlmConfig {
    fn default() -> Self {
        Self {
            provider: VlmProviderKind::OpenAiCompatible,
            endpoint_url: "http://127.0.0.1:11434/v1/chat/completions".to_owned(),
            model: "qwen2.5-vl:3b".to_owned(),
            api_key: None,
            timeout_ms: 15_000,
        }
    }
}

/// Tier 3 on-demand VLM OCR client built on `reqwest` (`rustls-tls`).
pub struct VlmOcrEngine {
    config: VlmConfig,
    client: reqwest::Client,
    layout_config: LayoutConfig,
}

impl VlmOcrEngine {
    pub fn new(config: VlmConfig) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(config.timeout_ms.max(1000)))
            .build()
            .map_err(|e| LexiGameError::Ocr(format!("failed to build VLM HTTP client: {e}")))?;
        Ok(Self {
            config,
            client,
            layout_config: LayoutConfig::default(),
        })
    }

    pub fn config(&self) -> &VlmConfig {
        &self.config
    }

    /// Encodes a `CaptureFrame` into base64 PNG bytes for VLM vision inference.
    pub fn encode_frame_png_base64(frame: &CaptureFrame) -> Result<String> {
        let (rgb, _) = bgra_frame_to_rgb(frame, None)?;
        let mut buf = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(rgb)
            .write_to(&mut buf, ImageFormat::Png)
            .map_err(|e| LexiGameError::Ocr(format!("failed to encode PNG for VLM: {e}")))?;
        Ok(encode_base64(buf.get_ref()))
    }

    /// Builds the JSON payload expected by OpenAI-compatible or Gemini vision endpoints.
    pub fn build_request_payload(&self, image_base64_png: &str) -> Value {
        const PROMPT: &str = "Transcribe all visible English game text verbatim, preserving line breaks. Return JSON: {\"lines\": [\"line1\", ...]} with no extra commentary.";

        match self.config.provider {
            VlmProviderKind::OpenAiCompatible => json!({
                "model": self.config.model,
                "temperature": 0.0,
                "messages": [{
                    "role": "user",
                    "content": [
                        { "type": "text", "text": PROMPT },
                        {
                            "type": "image_url",
                            "image_url": {
                                "url": format!("data:image/png;base64,{image_base64_png}")
                            }
                        }
                    ]
                }]
            }),
            VlmProviderKind::Gemini => json!({
                "contents": [{
                    "parts": [
                        { "text": PROMPT },
                        {
                            "inline_data": {
                                "mime_type": "image/png",
                                "data": image_base64_png
                            }
                        }
                    ]
                }],
                "generationConfig": { "temperature": 0.0 }
            }),
        }
    }
}

#[async_trait]
impl OcrEngine for VlmOcrEngine {
    fn kind(&self) -> OcrEngineKind {
        OcrEngineKind::VlmFallback
    }

    async fn recognize(
        &self,
        frame: &CaptureFrame,
        _font_profile: FontProfile,
    ) -> Result<OcrSnapshot> {
        guard_frame(frame)?;
        let started = Instant::now();
        let b64 = Self::encode_frame_png_base64(frame)?;
        let payload = self.build_request_payload(&b64);

        let mut req = self.client.post(&self.config.endpoint_url).json(&payload);
        if let Some(key) = self.config.api_key.as_deref().filter(|k| !k.is_empty()) {
            match self.config.provider {
                VlmProviderKind::OpenAiCompatible => {
                    req = req.bearer_auth(key);
                }
                VlmProviderKind::Gemini => {
                    req = req.header("x-goog-api-key", key);
                }
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| LexiGameError::Ocr(format!("VLM HTTP request failed: {e}")))?;

        let status = resp.status();
        let body_text = resp
            .text()
            .await
            .map_err(|e| LexiGameError::Ocr(format!("failed reading VLM response body: {e}")))?;

        if !status.is_success() {
            return Err(LexiGameError::Ocr(format!(
                "VLM endpoint returned HTTP {status}: {body_text}"
            )));
        }

        let content = extract_vlm_text_from_response(&body_text, self.config.provider)?;
        let latency_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
        Ok(parse_vlm_content_to_snapshot(
            &content,
            frame,
            latency_ms,
            &self.layout_config,
        ))
    }

    fn warm_up(&self) -> Result<()> {
        if self.config.endpoint_url.trim().is_empty() {
            return Err(LexiGameError::Config(
                "VLM endpoint_url cannot be empty".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Extracts model text content from OpenAI-compatible or Gemini JSON responses.
pub fn extract_vlm_text_from_response(raw_json: &str, provider: VlmProviderKind) -> Result<String> {
    let val: Value = serde_json::from_str(raw_json)?;
    match provider {
        VlmProviderKind::OpenAiCompatible => val
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                LexiGameError::Ocr("missing choices[0].message.content in VLM response".to_owned())
            }),
        VlmProviderKind::Gemini => val
            .pointer("/candidates/0/content/parts/0/text")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                LexiGameError::Ocr(
                    "missing candidates[0].content.parts[0].text in Gemini VLM response".to_owned(),
                )
            }),
    }
}

/// Parses VLM transcription text (either JSON `{"lines":[...]}` or raw lines) into a full
/// Seam-3 `OcrSnapshot` with synthetic proportional word bounding boxes and UTF-8 offsets.
pub fn parse_vlm_content_to_snapshot(
    content: &str,
    frame: &CaptureFrame,
    latency_ms: u32,
    layout_config: &LayoutConfig,
) -> OcrSnapshot {
    let lines = parse_lines_from_vlm_text(content);
    let w = frame.width.max(1) as f32;
    let h = frame.height.max(1) as f32;

    let mut dets = Vec::new();
    let num_lines = lines.len().max(1);
    let line_slot_h = (h * 0.8 / num_lines as f32).clamp(12.0, h * 0.4);
    let top_margin = h * 0.1;

    for (line_idx, line) in lines.iter().enumerate() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let total_chars: usize = tokens.iter().map(|t| t.chars().count().max(1)).sum();
        let usable_w = w * 0.88;
        let mut cursor_x = w * 0.06;
        let y = top_margin + (line_idx as f32) * line_slot_h;
        let box_h = (line_slot_h * 0.72).max(10.0);

        for tok in tokens {
            let frac = (tok.chars().count().max(1) as f32) / (total_chars.max(1) as f32);
            let box_w = (usable_w * frac * 0.92).max(6.0);
            dets.push(RawWordDetection {
                raw_text: tok.to_owned(),
                confidence: 0.90,
                bbox_px: (cursor_x, y, box_w, box_h),
            });
            cursor_x += usable_w * frac;
        }
    }

    build_ocr_snapshot(
        frame.frame_id,
        frame.timestamp_ms,
        frame.source_mode,
        OcrEngineKind::VlmFallback,
        latency_ms,
        OcrDimensions {
            w: frame.width,
            h: frame.height,
        },
        &dets,
        layout_config,
    )
}

fn parse_lines_from_vlm_text(content: &str) -> Vec<String> {
    let trimmed = content.trim();
    let cleaned = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|s| s.trim_end_matches("```").trim())
        .unwrap_or(trimmed);

    if let Ok(val) = serde_json::from_str::<Value>(cleaned) {
        if let Some(arr) = val.get("lines").and_then(Value::as_array) {
            let parsed: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if !parsed.is_empty() {
                return parsed;
            }
        }
        if let Some(txt) = val.get("text").and_then(Value::as_str) {
            return txt
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
        }
    }

    cleaned
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Minimal standard Base64 encoder (RFC 4648) avoiding extra crate dependencies.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
