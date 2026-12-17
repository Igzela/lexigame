use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use lexigame_types::{
    byte_range_for_char_span, slice_char_span, LexiGameError, LexiGameSentenceAnalysis, Result,
    TranslationContext, TranslatorProvider,
};
use parking_lot::Mutex;
use reqwest::Client;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use strsim::jaro_winkler;

use crate::normalize::{normalize_ocr_text, tokenize_with_spans};

const CACHE_SCHEMA_VERSION: &str = "v1";

/// Supported Mode A LLM backends (`nlp-and-translation.md` §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LlmProviderKind {
    OpenAiCompatible,
    Gemini,
    Ollama,
    LlamaCpp,
}

/// Configuration for [`LlmTranslator`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmTranslatorConfig {
    pub kind: LlmProviderKind,
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
    pub timeout_secs: u64,
    pub use_gbnf: bool,
}

impl Default for LlmTranslatorConfig {
    fn default() -> Self {
        Self {
            kind: LlmProviderKind::OpenAiCompatible,
            endpoint: "https://api.openai.com/v1/chat/completions".to_string(),
            model: "gpt-4o-mini".to_string(),
            api_key: String::new(),
            timeout_secs: 30,
            use_gbnf: false,
        }
    }
}

/// Returns the canonical OpenAI `strict: true` JSON Schema for `LexiGameSentenceAnalysis`
/// (`nlp-and-translation.md` §3.3).
pub fn lexigame_analysis_json_schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "LexiGameSentenceAnalysis",
        "type": "object",
        "additionalProperties": false,
        "required": [
            "source_text",
            "idiomatic_zh",
            "literal_mapping",
            "syntactic_breakdown",
            "collocations_and_chunks",
            "i_plus_1_notes"
        ],
        "properties": {
            "source_text": { "type": "string" },
            "idiomatic_zh": {
                "type": "string",
                "description": "Natural, register-accurate Chinese translation fitting the game context."
            },
            "literal_mapping": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["en_span", "char_range", "literal_zh", "syntactic_role"],
                    "properties": {
                        "en_span": { "type": "string" },
                        "char_range": {
                            "type": "array",
                            "items": { "type": "integer" }
                        },
                        "literal_zh": { "type": "string" },
                        "syntactic_role": {
                            "type": "string",
                            "enum": [
                                "subject", "predicate", "object", "complement",
                                "adverbial", "modifier", "clause_marker", "interjection"
                            ]
                        }
                    }
                }
            },
            "syntactic_breakdown": {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "sentence_pattern_zh",
                    "main_clause",
                    "subordinate_clauses",
                    "tense_aspect_mood",
                    "special_constructions"
                ],
                "properties": {
                    "sentence_pattern_zh": { "type": "string" },
                    "main_clause": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["span", "subject", "verb_phrase", "object_or_complement"],
                        "properties": {
                            "span": { "type": "string" },
                            "subject": { "type": "string" },
                            "verb_phrase": { "type": "string" },
                            "object_or_complement": { "type": ["string", "null"] }
                        }
                    },
                    "subordinate_clauses": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["clause_type", "connector", "span", "modifies", "function_zh"],
                            "properties": {
                                "clause_type": {
                                    "type": "string",
                                    "enum": [
                                        "relative", "adverbial", "noun", "participial",
                                        "infinitive", "appositive", "conditional"
                                    ]
                                },
                                "connector": { "type": ["string", "null"] },
                                "span": { "type": "string" },
                                "modifies": { "type": ["string", "null"] },
                                "function_zh": { "type": "string" }
                            }
                        }
                    },
                    "tense_aspect_mood": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["tense", "aspect", "voice", "mood", "explanation_zh"],
                        "properties": {
                            "tense": { "type": "string" },
                            "aspect": { "type": "string" },
                            "voice": { "type": "string", "enum": ["active", "passive", "mixed"] },
                            "mood": {
                                "type": "string",
                                "enum": [
                                    "indicative", "imperative", "subjunctive",
                                    "conditional", "archaic_modal"
                                ]
                            },
                            "explanation_zh": { "type": "string" }
                        }
                    },
                    "special_constructions": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["kind", "span", "explanation_zh"],
                            "properties": {
                                "kind": {
                                    "type": "string",
                                    "enum": [
                                        "inversion", "ellipsis", "cleft", "subjunctive",
                                        "archaic_syntax", "passive_participle", "fronting", "none"
                                    ]
                                },
                                "span": { "type": "string" },
                                "explanation_zh": { "type": "string" }
                            }
                        }
                    }
                }
            },
            "collocations_and_chunks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["chunk", "lemma_form", "category", "meaning_zh", "usage_note_zh"],
                    "properties": {
                        "chunk": { "type": "string" },
                        "lemma_form": { "type": "string" },
                        "category": {
                            "type": "string",
                            "enum": ["phrasal_verb", "collocation", "idiom", "gaming_slang", "fixed_frame"]
                        },
                        "meaning_zh": { "type": "string" },
                        "usage_note_zh": { "type": "string" }
                    }
                }
            },
            "i_plus_1_notes": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["target_item", "item_type", "why_here_zh", "register_tag", "cloze_hint_en"],
                    "properties": {
                        "target_item": { "type": "string" },
                        "item_type": {
                            "type": "string",
                            "enum": ["vocabulary", "grammar_pattern", "pragmatic_register"]
                        },
                        "why_here_zh": { "type": "string" },
                        "register_tag": {
                            "type": "string",
                            "enum": ["everyday", "literary_archaic", "gaming_slang", "formal", "colloquial"]
                        },
                        "cloze_hint_en": { "type": ["string", "null"] }
                    }
                }
            }
        }
    })
}

/// Converts the canonical OpenAI strict JSON Schema into Gemini's OpenAPI-3.0 `responseSchema`
/// subset (`nullable: true` instead of `["T", "null"]`, stripping `additionalProperties`/`$schema`/`title`).
pub fn gemini_response_schema() -> Value {
    normalize_for_gemini(lexigame_analysis_json_schema())
}

fn normalize_for_gemini(val: Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if matches!(k.as_str(), "$schema" | "title" | "additionalProperties") {
                    continue;
                }
                if k == "type" {
                    if let Value::Array(arr) = &v {
                        let non_null: Vec<&str> = arr
                            .iter()
                            .filter_map(|item| item.as_str())
                            .filter(|s| *s != "null")
                            .collect();
                        let has_null = arr.iter().any(|item| item.as_str() == Some("null"));
                        if let Some(primary) = non_null.first() {
                            out.insert("type".to_string(), Value::String((*primary).to_string()));
                            if has_null {
                                out.insert("nullable".to_string(), Value::Bool(true));
                            }
                            continue;
                        }
                    }
                }
                out.insert(k, normalize_for_gemini(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(normalize_for_gemini).collect()),
        other => other,
    }
}

/// Compact `llama.cpp` GBNF grammar constraining JSON output for `LexiGameSentenceAnalysis`.
pub fn lexigame_analysis_gbnf() -> &'static str {
    r#"root ::= "{" ws "\"source_text\":" ws string "," ws "\"idiomatic_zh\":" ws string "," ws "\"literal_mapping\":" ws lit-arr "," ws "\"syntactic_breakdown\":" ws syn-obj "," ws "\"collocations_and_chunks\":" ws col-arr "," ws "\"i_plus_1_notes\":" ws note-arr ws "}" ws
lit-arr ::= "[" ws (lit-item ("," ws lit-item)*)? "]" ws
lit-item ::= "{" ws "\"en_span\":" ws string "," ws "\"char_range\":" ws "[" ws integer "," ws integer ws "]" ws "," ws "\"literal_zh\":" ws string "," ws "\"syntactic_role\":" ws role-enum ws "}" ws
role-enum ::= "\"subject\"" | "\"predicate\"" | "\"object\"" | "\"complement\"" | "\"adverbial\"" | "\"modifier\"" | "\"clause_marker\"" | "\"interjection\""
syn-obj ::= "{" ws "\"sentence_pattern_zh\":" ws string "," ws "\"main_clause\":" ws main-obj "," ws "\"subordinate_clauses\":" ws sub-arr "," ws "\"tense_aspect_mood\":" ws tam-obj "," ws "\"special_constructions\":" ws spec-arr ws "}" ws
main-obj ::= "{" ws "\"span\":" ws string "," ws "\"subject\":" ws string "," ws "\"verb_phrase\":" ws string "," ws "\"object_or_complement\":" ws opt-string ws "}" ws
sub-arr ::= "[" ws (sub-item ("," ws sub-item)*)? "]" ws
sub-item ::= "{" ws "\"clause_type\":" ws clause-enum "," ws "\"connector\":" ws opt-string "," ws "\"span\":" ws string "," ws "\"modifies\":" ws opt-string "," ws "\"function_zh\":" ws string ws "}" ws
clause-enum ::= "\"relative\"" | "\"adverbial\"" | "\"noun\"" | "\"participial\"" | "\"infinitive\"" | "\"appositive\"" | "\"conditional\""
tam-obj ::= "{" ws "\"tense\":" ws string "," ws "\"aspect\":" ws string "," ws "\"voice\":" ws voice-enum "," ws "\"mood\":" ws mood-enum "," ws "\"explanation_zh\":" ws string ws "}" ws
voice-enum ::= "\"active\"" | "\"passive\"" | "\"mixed\""
mood-enum ::= "\"indicative\"" | "\"imperative\"" | "\"subjunctive\"" | "\"conditional\"" | "\"archaic_modal\""
spec-arr ::= "[" ws (spec-item ("," ws spec-item)*)? "]" ws
spec-item ::= "{" ws "\"kind\":" ws spec-enum "," ws "\"span\":" ws string "," ws "\"explanation_zh\":" ws string ws "}" ws
spec-enum ::= "\"inversion\"" | "\"ellipsis\"" | "\"cleft\"" | "\"subjunctive\"" | "\"archaic_syntax\"" | "\"passive_participle\"" | "\"fronting\"" | "\"none\""
col-arr ::= "[" ws (col-item ("," ws col-item)*)? "]" ws
col-item ::= "{" ws "\"chunk\":" ws string "," ws "\"lemma_form\":" ws string "," ws "\"category\":" ws cat-enum "," ws "\"meaning_zh\":" ws string "," ws "\"usage_note_zh\":" ws string ws "}" ws
cat-enum ::= "\"phrasal_verb\"" | "\"collocation\"" | "\"idiom\"" | "\"gaming_slang\"" | "\"fixed_frame\""
note-arr ::= "[" ws (note-item ("," ws note-item)*)? "]" ws
note-item ::= "{" ws "\"target_item\":" ws string "," ws "\"item_type\":" ws itype-enum "," ws "\"why_here_zh\":" ws string "," ws "\"register_tag\":" ws reg-enum "," ws "\"cloze_hint_en\":" ws opt-string ws "}" ws
itype-enum ::= "\"vocabulary\"" | "\"grammar_pattern\"" | "\"pragmatic_register\""
reg-enum ::= "\"everyday\"" | "\"literary_archaic\"" | "\"gaming_slang\"" | "\"formal\"" | "\"colloquial\""
opt-string ::= string | "null"
string ::= "\"" ( [^"\\\x00-\x1f] | "\\" (["\\/bfnrt] | "u" [0-9a-fA-F]{4}) )* "\"" ws
integer ::= [0-9]+ ws
ws ::= [ \t\n\r]*
"#
}

/// Mandatory post-alignment guard repairing LLM-generated `literal_mapping[].char_range`
/// so every range slices valid UTF-8 `char` boundaries matching `source_text`
/// (`verification-and-synthesis.md` §2.4 & Seam 4).
///
/// Strategy:
/// 1. Forward monotonic exact / trimmed / ASCII case-insensitive substring scan (`lexigame-types`).
/// 2. Normalized OCR-typography scan (curly quotes, ligatures, whitespace normalization) with char index projection.
/// 3. Fuzzy token-window alignment using `strsim::jaro_winkler` + token overlap when exact matching fails
///    (e.g. minor punctuation drift or paraphrased/typoed `en_span`).
/// 4. Strict boundary clamp guaranteeing `start <= end <= source_text.chars().count()` so
///    `slice_char_span` always succeeds.
pub fn realign_char_ranges(analysis: &mut LexiGameSentenceAnalysis) {
    analysis.realign_char_ranges();

    let total_chars = analysis.source_text.chars().count();
    let tokens = tokenize_with_spans(&analysis.source_text);
    let mut cursor_chars = 0usize;

    for item in &mut analysis.literal_mapping {
        let [cur_start, cur_end] = item.char_range;
        let trimmed = item.en_span.trim();

        let exact_ok = !trimmed.is_empty()
            && cur_start <= cur_end
            && cur_end <= total_chars
            && slice_char_span(&analysis.source_text, cur_start, cur_end).is_some_and(|slice| {
                let s_norm = normalize_compare(slice);
                let e_norm = normalize_compare(trimmed);
                !s_norm.is_empty() && s_norm == e_norm
            });

        if exact_ok {
            cursor_chars = cur_end.max(cursor_chars);
            continue;
        }

        // Try normalized substring match first (handles curly quotes / ligatures / spacing drift).
        if let Some((start_c, end_c)) =
            find_normalized_char_span(&analysis.source_text, trimmed, cursor_chars)
                .or_else(|| find_normalized_char_span(&analysis.source_text, trimmed, 0))
        {
            item.char_range = [start_c, end_c];
            cursor_chars = end_c.max(cursor_chars);
            continue;
        }

        // Fuzzy token-window alignment fallback (`strsim::jaro_winkler`).
        if let Some((start_c, end_c)) =
            fuzzy_token_window_align(&analysis.source_text, &tokens, trimmed, cursor_chars)
        {
            item.char_range = [start_c, end_c];
            cursor_chars = end_c.max(cursor_chars);
            continue;
        }

        // Hard safety clamp so UI slicing can never panic or fail on stale LLM integers.
        let safe_start = cur_start.min(total_chars);
        let safe_end = cur_end.clamp(safe_start, total_chars);
        item.char_range = [safe_start, safe_end];
    }
}

fn normalize_compare(s: &str) -> String {
    normalize_ocr_text(s)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn find_normalized_char_span(
    source_text: &str,
    needle: &str,
    min_char_offset: usize,
) -> Option<(usize, usize)> {
    let needle_norm = normalize_compare(needle);
    if needle_norm.is_empty() {
        return None;
    }

    let mut hay_norm = String::with_capacity(source_text.len());
    let mut byte_to_orig_char = Vec::with_capacity(source_text.len());
    let mut prev_space = false;

    for (orig_c_idx, ch) in source_text.chars().enumerate() {
        if ch.is_whitespace() {
            if !prev_space && !hay_norm.is_empty() {
                hay_norm.push(' ');
                byte_to_orig_char.push(orig_c_idx);
                prev_space = true;
            }
            continue;
        }
        prev_space = false;
        let expanded = normalize_ocr_text(&ch.to_string()).to_lowercase();
        for b in expanded.as_bytes() {
            hay_norm.push(*b as char);
            byte_to_orig_char.push(orig_c_idx);
        }
    }

    let min_norm_byte = byte_to_orig_char
        .iter()
        .position(|&orig_c| orig_c >= min_char_offset)
        .unwrap_or(hay_norm.len());

    let rel_pos = hay_norm[min_norm_byte..].find(&needle_norm)?;
    let start_b = min_norm_byte + rel_pos;
    let end_b = start_b + needle_norm.len();
    let orig_start = *byte_to_orig_char.get(start_b)?;
    let orig_last = *byte_to_orig_char.get(end_b.saturating_sub(1))?;
    Some((orig_start, orig_last + 1))
}

fn fuzzy_token_window_align(
    source_text: &str,
    tokens: &[crate::normalize::TokenSpan],
    en_span: &str,
    cursor_chars: usize,
) -> Option<(usize, usize)> {
    if tokens.is_empty() || en_span.trim().is_empty() {
        return None;
    }
    let needle_norm = normalize_compare(en_span);
    let needle_tokens: Vec<String> = tokenize_with_spans(en_span)
        .into_iter()
        .map(|t| t.clean_lower)
        .collect();
    let target_len = needle_tokens.len().max(1);
    let min_tok_idx = tokens
        .iter()
        .position(|t| t.char_start >= cursor_chars)
        .unwrap_or(0);

    let mut best_score = 0.0_f64;
    let mut best_range = None;

    for pass_start in [min_tok_idx, 0] {
        for i in pass_start..tokens.len() {
            let max_j = (i + target_len + 2).min(tokens.len());
            for j in i..max_j {
                let start_c = tokens[i].char_start;
                let end_c = if en_span
                    .trim_end()
                    .chars()
                    .last()
                    .is_some_and(|c| matches!(c, ',' | '.' | '!' | '?' | ';' | ':'))
                {
                    tokens[j].char_end
                } else {
                    tokens[j].clean_char_end
                };
                let Some(cand_slice) = slice_char_span(source_text, start_c, end_c) else {
                    continue;
                };
                let cand_norm = normalize_compare(cand_slice);
                let sim = jaro_winkler(&cand_norm, &needle_norm);

                let window_toks = j - i + 1;
                let overlap_cnt = needle_tokens
                    .iter()
                    .filter(|nt| {
                        tokens[i..=j].iter().any(|t| {
                            t.clean_lower == **nt || jaro_winkler(&t.clean_lower, nt) >= 0.88
                        })
                    })
                    .count();
                let tok_f1 = (2.0 * overlap_cnt as f64)
                    / ((needle_tokens.len() + window_toks) as f64).max(1.0);
                let combined = 0.65 * sim + 0.35 * tok_f1;

                if combined > best_score {
                    best_score = combined;
                    best_range = Some((start_c, end_c));
                }
            }
        }
        if best_score >= 0.72 {
            break;
        }
    }

    if best_score >= 0.62 {
        best_range
    } else {
        None
    }
}

/// Builds the system + user prompts for Mode A LLM sentence breakdown (`nlp-and-translation.md` §3.4).
pub fn build_translation_prompts(sentence: &str, ctx: &TranslationContext) -> (String, String) {
    let system_prompt = "You are LexiGame's bilingual English-to-Chinese SLA linguist. \
Analyze the English game sentence into strict JSON matching LexiGameSentenceAnalysis. \
Preserve proper nouns listed in proper_nouns_do_not_translate (transliterate naturally in idiomatic_zh if needed, never mistranslate as common nouns). \
Use natural register matching the game genre and register_hint, accurate Chinese grammatical terminology for syntactic_breakdown, and concise cloze_hint_en with '____' masking target_item.";

    let payload = json!({
        "sentence": sentence,
        "game_profile": {
            "game_id": ctx.game_profile.game_id,
            "game_title": ctx.game_profile.game_title,
            "genre": ctx.game_profile.genre,
            "register_hint": ctx.game_profile.register_hint,
        },
        "preceding_lines": ctx.preceding_lines,
        "tier1_anchors": {
            "known_gaming_terms": ctx.known_gaming_terms,
            "proper_nouns_do_not_translate": ctx.proper_nouns_do_not_translate,
            "target_i_plus_1_words": ctx.target_i_plus_1_words,
        },
        "user_cefr_band": ctx.user_cefr_band,
    });

    (system_prompt.to_string(), payload.to_string())
}

/// Mode A online / local LLM `TranslatorProvider` over `reqwest 0.12` (`rustls-tls`).
pub struct LlmTranslator {
    config: LlmTranslatorConfig,
    client: Client,
    provider_id: String,
}

impl LlmTranslator {
    pub fn new(config: LlmTranslatorConfig) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs.max(1)))
            .build()
            .map_err(|e| LexiGameError::Translation(format!("failed to build HTTP client: {e}")))?;
        let kind_label = match config.kind {
            LlmProviderKind::OpenAiCompatible => "openai",
            LlmProviderKind::Gemini => "gemini",
            LlmProviderKind::Ollama => "ollama",
            LlmProviderKind::LlamaCpp => "llamacpp",
        };
        let provider_id = format!("{kind_label}:{}", config.model);
        Ok(Self {
            config,
            client,
            provider_id,
        })
    }

    pub fn config(&self) -> &LlmTranslatorConfig {
        &self.config
    }

    /// Resolves the HTTP target URL for the configured backend.
    pub fn resolved_endpoint_url(&self) -> String {
        let trimmed = self.config.endpoint.trim().trim_end_matches('/');
        match self.config.kind {
            LlmProviderKind::OpenAiCompatible => {
                if trimmed.ends_with("/chat/completions") {
                    trimmed.to_string()
                } else if trimmed.ends_with("/v1") {
                    format!("{trimmed}/chat/completions")
                } else {
                    format!("{trimmed}/v1/chat/completions")
                }
            }
            LlmProviderKind::Gemini => {
                if trimmed.contains(":generateContent") {
                    trimmed.to_string()
                } else {
                    format!(
                        "{trimmed}/models/{}:generateContent",
                        self.config.model.trim()
                    )
                }
            }
            LlmProviderKind::Ollama => {
                if trimmed.ends_with("/api/chat") || trimmed.ends_with("/api/generate") {
                    trimmed.to_string()
                } else {
                    format!("{trimmed}/api/chat")
                }
            }
            LlmProviderKind::LlamaCpp => {
                if trimmed.ends_with("/v1/chat/completions") || trimmed.ends_with("/completion") {
                    trimmed.to_string()
                } else {
                    format!("{trimmed}/v1/chat/completions")
                }
            }
        }
    }

    /// Constructs the backend-specific JSON request body (pure, testable offline).
    pub fn build_request_body(&self, sentence: &str, ctx: &TranslationContext) -> Value {
        let (sys_prompt, user_prompt) = build_translation_prompts(sentence, ctx);
        match self.config.kind {
            LlmProviderKind::OpenAiCompatible => json!({
                "model": self.config.model,
                "temperature": 0.2,
                "messages": [
                    { "role": "system", "content": sys_prompt },
                    { "role": "user", "content": user_prompt }
                ],
                "response_format": {
                    "type": "json_schema",
                    "json_schema": {
                        "name": "LexiGameSentenceAnalysis",
                        "strict": true,
                        "schema": lexigame_analysis_json_schema()
                    }
                }
            }),
            LlmProviderKind::Gemini => json!({
                "systemInstruction": {
                    "parts": [{ "text": sys_prompt }]
                },
                "contents": [{
                    "role": "user",
                    "parts": [{ "text": user_prompt }]
                }],
                "generationConfig": {
                    "temperature": 0.2,
                    "responseMimeType": "application/json",
                    "responseSchema": gemini_response_schema()
                }
            }),
            LlmProviderKind::Ollama => json!({
                "model": self.config.model,
                "stream": false,
                "format": lexigame_analysis_json_schema(),
                "options": { "temperature": 0.1 },
                "messages": [
                    { "role": "system", "content": sys_prompt },
                    { "role": "user", "content": user_prompt }
                ]
            }),
            LlmProviderKind::LlamaCpp => {
                if self
                    .config
                    .endpoint
                    .trim_end_matches('/')
                    .ends_with("/completion")
                    || self.config.use_gbnf
                {
                    json!({
                        "prompt": format!("{sys_prompt}\n\nInput:\n{user_prompt}\n\nJSON:\n"),
                        "temperature": 0.1,
                        "n_predict": 512,
                        "grammar": lexigame_analysis_gbnf()
                    })
                } else {
                    json!({
                        "model": self.config.model,
                        "temperature": 0.1,
                        "messages": [
                            { "role": "system", "content": sys_prompt },
                            { "role": "user", "content": user_prompt }
                        ],
                        "response_format": {
                            "type": "json_schema",
                            "json_schema": {
                                "name": "LexiGameSentenceAnalysis",
                                "strict": true,
                                "schema": lexigame_analysis_json_schema()
                            }
                        }
                    })
                }
            }
        }
    }

    /// Parses either a raw API response envelope or direct `LexiGameSentenceAnalysis` JSON,
    /// ensures `source_text` matches `sentence`, and applies mandatory [`realign_char_ranges`].
    pub fn parse_and_realign_response(
        &self,
        sentence: &str,
        response_body: &str,
    ) -> Result<LexiGameSentenceAnalysis> {
        let json_payload = extract_model_json_text(self.config.kind, response_body)?;
        let stripped = strip_markdown_json_fence(&json_payload);
        let mut analysis: LexiGameSentenceAnalysis =
            serde_json::from_str(stripped).map_err(|e| {
                LexiGameError::Translation(format!(
                    "invalid LexiGameSentenceAnalysis JSON from {}: {e}",
                    self.provider_id
                ))
            })?;
        if analysis.source_text.trim().is_empty() || analysis.source_text != sentence {
            analysis.source_text = sentence.to_string();
        }
        realign_char_ranges(&mut analysis);
        Ok(analysis)
    }
}

#[async_trait]
impl TranslatorProvider for LlmTranslator {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn supports_clause_breakdown(&self) -> bool {
        true
    }

    async fn analyze_sentence(
        &self,
        sentence: &str,
        ctx: &TranslationContext,
    ) -> Result<LexiGameSentenceAnalysis> {
        let url = self.resolved_endpoint_url();
        let body = self.build_request_body(sentence, ctx);

        let mut req = self.client.post(&url).json(&body);
        if !self.config.api_key.trim().is_empty() {
            match self.config.kind {
                LlmProviderKind::Gemini => {
                    req = req.header("x-goog-api-key", self.config.api_key.trim());
                }
                _ => {
                    req = req.bearer_auth(self.config.api_key.trim());
                }
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| LexiGameError::Translation(format!("HTTP request failed: {e}")))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| LexiGameError::Translation(format!("response body read failed: {e}")))?;

        if !status.is_success() {
            return Err(LexiGameError::Translation(format!(
                "{} returned HTTP {}: {}",
                self.provider_id, status, text
            )));
        }

        self.parse_and_realign_response(sentence, &text)
    }
}

fn extract_model_json_text(kind: LlmProviderKind, body: &str) -> Result<String> {
    let val: Value = serde_json::from_str(body.trim())
        .map_err(|e| LexiGameError::Translation(format!("invalid JSON response: {e}")))?;

    if val.get("idiomatic_zh").is_some() && val.get("syntactic_breakdown").is_some() {
        return Ok(body.to_string());
    }

    let extracted = match kind {
        LlmProviderKind::OpenAiCompatible => val
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c0| c0.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str),
        LlmProviderKind::Gemini => val
            .get("candidates")
            .and_then(|c| c.get(0))
            .and_then(|c0| c0.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.get(0))
            .and_then(|p0| p0.get("text"))
            .and_then(Value::as_str),
        LlmProviderKind::Ollama => val
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .or_else(|| val.get("response").and_then(Value::as_str)),
        LlmProviderKind::LlamaCpp => val
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c0| c0.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .or_else(|| val.get("content").and_then(Value::as_str)),
    };

    extracted.map(ToString::to_string).ok_or_else(|| {
        LexiGameError::Translation("missing content field in LLM response".to_string())
    })
}

fn strip_markdown_json_fence(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        rest.trim().strip_suffix("```").unwrap_or(rest).trim()
    } else if let Some(rest) = trimmed.strip_prefix("```") {
        rest.trim().strip_suffix("```").unwrap_or(rest).trim()
    } else {
        trimmed
    }
}

/// Rolling ring buffer holding recent stabilized subtitle lines (last 3–5 lines within 60s)
/// to inject anaphora context into [`TranslationContext::preceding_lines`].
#[derive(Debug, Clone)]
pub struct RollingDialogueContext {
    max_lines: usize,
    max_age_ms: u64,
    lines: VecDeque<(u64, String)>,
}

impl Default for RollingDialogueContext {
    fn default() -> Self {
        Self::new(5, 60_000)
    }
}

impl RollingDialogueContext {
    pub fn new(max_lines: usize, max_age_ms: u64) -> Self {
        Self {
            max_lines: max_lines.max(1),
            max_age_ms,
            lines: VecDeque::new(),
        }
    }

    pub fn push_line(&mut self, timestamp_ms: u64, text: impl Into<String>) {
        self.prune(timestamp_ms);
        let line = text.into().trim().to_string();
        if line.is_empty() {
            return;
        }
        if self.lines.back().is_some_and(|(_, prev)| prev == &line) {
            return;
        }
        self.lines.push_back((timestamp_ms, line));
        while self.lines.len() > self.max_lines {
            self.lines.pop_front();
        }
    }

    pub fn preceding_lines(&mut self, now_ms: u64) -> Vec<String> {
        self.prune(now_ms);
        self.lines.iter().map(|(_, s)| s.clone()).collect()
    }

    fn prune(&mut self, now_ms: u64) {
        while let Some((ts, _)) = self.lines.front() {
            if now_ms.saturating_sub(*ts) > self.max_age_ms {
                self.lines.pop_front();
            } else {
                break;
            }
        }
    }
}

/// Computes canonical SHA-256 translation cache key:
/// `sha256(norm_text | prev_3_hash | game_id | register | user_cefr_band | provider_id | schema_v)`.
pub fn compute_translation_cache_key(
    sentence: &str,
    ctx: &TranslationContext,
    provider_id: &str,
) -> String {
    let norm_sentence = normalize_compare(sentence);

    let mut prev_hasher = Sha256::new();
    let tail_start = ctx.preceding_lines.len().saturating_sub(3);
    for line in &ctx.preceding_lines[tail_start..] {
        prev_hasher.update(normalize_compare(line).as_bytes());
        prev_hasher.update(b"\n");
    }
    let prev_3_hex = hex_lower(&prev_hasher.finalize());

    let reg = serde_json::to_string(&ctx.game_profile.register_hint)
        .unwrap_or_else(|_| "\"everyday\"".to_string());

    let mut hasher = Sha256::new();
    hasher.update(norm_sentence.as_bytes());
    hasher.update(b"|");
    hasher.update(prev_3_hex.as_bytes());
    hasher.update(b"|");
    hasher.update(ctx.game_profile.game_id.as_bytes());
    hasher.update(b"|");
    hasher.update(reg.as_bytes());
    hasher.update(b"|");
    hasher.update(ctx.user_cefr_band.as_bytes());
    hasher.update(b"|");
    hasher.update(provider_id.as_bytes());
    hasher.update(b"|");
    hasher.update(CACHE_SCHEMA_VERSION.as_bytes());
    hex_lower(&hasher.finalize())
}

const TRANSLATION_CACHE_DDL: &str = "
CREATE TABLE IF NOT EXISTS translation_cache (
    cache_key       TEXT PRIMARY KEY,
    source_text     TEXT NOT NULL,
    provider_id     TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    created_at      INTEGER NOT NULL,
    hit_count       INTEGER DEFAULT 1
);
";

/// SQLite-backed rolling-context translation cache (`nlp-and-translation.md` §3.4).
pub struct TranslationCache {
    conn: Mutex<Connection>,
}

impl TranslationCache {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path).map_err(|e| LexiGameError::Database(e.to_string()))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
            .map_err(|e| LexiGameError::Database(e.to_string()))?;
        conn.execute_batch(TRANSLATION_CACHE_DDL)
            .map_err(|e| LexiGameError::Database(e.to_string()))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn =
            Connection::open_in_memory().map_err(|e| LexiGameError::Database(e.to_string()))?;
        conn.execute_batch(TRANSLATION_CACHE_DDL)
            .map_err(|e| LexiGameError::Database(e.to_string()))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Looks up a cached `LexiGameSentenceAnalysis` and increments `hit_count` on hit.
    pub fn get(&self, cache_key: &str) -> Result<Option<LexiGameSentenceAnalysis>> {
        let conn = self.conn.lock();
        let payload: Option<String> = conn
            .query_row(
                "SELECT payload_json FROM translation_cache WHERE cache_key = ?1",
                params![cache_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| LexiGameError::Database(e.to_string()))?;

        let Some(json_str) = payload else {
            return Ok(None);
        };

        conn.execute(
            "UPDATE translation_cache SET hit_count = hit_count + 1 WHERE cache_key = ?1",
            params![cache_key],
        )
        .map_err(|e| LexiGameError::Database(e.to_string()))?;

        let mut analysis: LexiGameSentenceAnalysis = serde_json::from_str(&json_str)?;
        realign_char_ranges(&mut analysis);
        Ok(Some(analysis))
    }

    /// Inserts or updates a `translation_cache` entry.
    pub fn put(
        &self,
        cache_key: &str,
        source_text: &str,
        provider_id: &str,
        analysis: &LexiGameSentenceAnalysis,
        created_at: i64,
    ) -> Result<()> {
        let payload_json = serde_json::to_string(analysis)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO translation_cache (cache_key, source_text, provider_id, payload_json, created_at, hit_count)
             VALUES (?1, ?2, ?3, ?4, ?5, 1)
             ON CONFLICT(cache_key) DO UPDATE SET
                 payload_json = excluded.payload_json,
                 created_at = excluded.created_at,
                 hit_count = translation_cache.hit_count + 1",
            params![cache_key, source_text, provider_id, payload_json, created_at],
        )
        .map_err(|e| LexiGameError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn hit_count(&self, cache_key: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT hit_count FROM translation_cache WHERE cache_key = ?1",
            params![cache_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| LexiGameError::Database(e.to_string()))
    }
}

/// Caching decorator wrapping any [`TranslatorProvider`] with [`TranslationCache`].
pub struct CachedTranslatorProvider<P: TranslatorProvider> {
    inner: P,
    cache: Arc<TranslationCache>,
}

impl<P: TranslatorProvider> CachedTranslatorProvider<P> {
    pub fn new(inner: P, cache: Arc<TranslationCache>) -> Self {
        Self { inner, cache }
    }

    pub fn inner(&self) -> &P {
        &self.inner
    }
}

#[async_trait]
impl<P: TranslatorProvider> TranslatorProvider for CachedTranslatorProvider<P> {
    fn provider_id(&self) -> &str {
        self.inner.provider_id()
    }

    fn supports_clause_breakdown(&self) -> bool {
        self.inner.supports_clause_breakdown()
    }

    async fn analyze_sentence(
        &self,
        sentence: &str,
        ctx: &TranslationContext,
    ) -> Result<LexiGameSentenceAnalysis> {
        let key = compute_translation_cache_key(sentence, ctx, self.inner.provider_id());
        if let Some(hit) = self.cache.get(&key)? {
            return Ok(hit);
        }
        let mut analysis = self.inner.analyze_sentence(sentence, ctx).await?;
        realign_char_ranges(&mut analysis);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        self.cache
            .put(&key, sentence, self.inner.provider_id(), &analysis, now_ms)?;
        Ok(analysis)
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Helper verifying that every `literal_mapping[].char_range` slices cleanly without errors.
pub fn validate_char_ranges(analysis: &LexiGameSentenceAnalysis) -> bool {
    let _ = byte_range_for_char_span(&analysis.source_text, 0, 0);
    analysis.literal_mapping.iter().all(|item| {
        slice_char_span(
            &analysis.source_text,
            item.char_range[0],
            item.char_range[1],
        )
        .is_some()
    })
}
