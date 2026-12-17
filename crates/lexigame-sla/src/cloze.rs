use lexigame_types::{
    byte_range_for_char_span, CardContext, FsrsCard, LexiGameError, LexiGameSentenceAnalysis,
    RegisterTag, Result, WordDefinition, WordLookupResult,
};

use crate::fsrs_engine::HintGradingPolicy;

/// 4-tier progressive hint bundle extracted from `WordLookupResult` + optional `LexiGameSentenceAnalysis`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProgressiveHints {
    pub hint_tier0_struct: String,
    pub hint_tier1_cue: String,
    pub context_sense_zh: String,
    pub literal_gloss_zh: Option<String>,
    pub register_tag: Option<RegisterTag>,
    pub pragmatic_note: Option<String>,
    pub clause_breakdown_json: Option<String>,
}

/// Snapshot of what the Cloze review UI should disclose at the current hint tier.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClozeVisibleState {
    pub cloze_display_text: String,
    pub revealed_tier: u8,
    pub tier0_struct: Option<String>,
    pub tier1_cue: Option<String>,
    pub tier2_sense_zh: Option<String>,
    pub tier2_tts_audio_path: Option<String>,
    pub blur_target_screenshot_bbox: bool,
    pub tier3_clause_breakdown_json: Option<String>,
    pub tier3_literal_gloss_zh: Option<String>,
    pub tier3_pragmatic_note: Option<String>,
    pub grading_policy: HintGradingPolicy,
}

/// Stateful progressive disclosure tracker for one post-session Cloze review attempt.
#[derive(Debug, Clone)]
pub struct ClozeHintSession {
    pub card: FsrsCard,
    pub context: CardContext,
    revealed_tier: u8,
}

impl ClozeHintSession {
    /// Begins a Cloze review session at Tier 0 (`hint_tier0_struct` + blurred target bbox).
    pub fn new(card: FsrsCard, context: CardContext) -> Self {
        Self {
            card,
            context,
            revealed_tier: 0,
        }
    }

    pub fn revealed_tier(&self) -> u8 {
        self.revealed_tier
    }

    /// Advances hint disclosure by one tier (`0 -> 1 -> 2 -> 3`).
    pub fn request_next_hint(&mut self) -> u8 {
        if self.revealed_tier < 3 {
            self.revealed_tier += 1;
        }
        self.revealed_tier
    }

    /// Jumps to Tier 2 (`Reveal Answer`) if currently below Tier 2.
    pub fn reveal_answer(&mut self) -> u8 {
        if self.revealed_tier < 2 {
            self.revealed_tier = 2;
        }
        self.revealed_tier
    }

    /// Expands Tier 3 (`句式拆解`) breakdown.
    pub fn expand_clause_breakdown(&mut self) -> u8 {
        self.revealed_tier = 3;
        self.revealed_tier
    }

    pub fn should_blur_target_bbox(&self) -> bool {
        self.revealed_tier < 2
    }

    pub fn grading_policy(&self) -> HintGradingPolicy {
        HintGradingPolicy::for_hint_tier(self.revealed_tier)
    }

    pub fn visible_state(&self) -> ClozeVisibleState {
        let tier = self.revealed_tier;
        ClozeVisibleState {
            cloze_display_text: if tier >= 2 {
                self.context.sentence_text.clone()
            } else {
                render_cloze_display_blank(&self.context.cloze_masked_text)
            },
            revealed_tier: tier,
            tier0_struct: self.context.hint_tier0_struct.clone(),
            tier1_cue: if tier >= 1 {
                self.context.hint_tier1_cue.clone()
            } else {
                None
            },
            tier2_sense_zh: if tier >= 2 {
                Some(self.context.context_sense_zh.clone())
            } else {
                None
            },
            tier2_tts_audio_path: if tier >= 2 {
                self.context.tts_audio_path.clone()
            } else {
                None
            },
            blur_target_screenshot_bbox: self.should_blur_target_bbox(),
            tier3_clause_breakdown_json: if tier >= 3 {
                self.context.clause_breakdown_json.clone()
            } else {
                None
            },
            tier3_literal_gloss_zh: if tier >= 3 {
                self.context.literal_gloss_zh.clone()
            } else {
                None
            },
            tier3_pragmatic_note: if tier >= 3 {
                self.context.pragmatic_note.clone()
            } else {
                None
            },
            grading_policy: self.grading_policy(),
        }
    }
}

/// Builds Anki-style cloze text `"I'll not allow you to {{c1::usurp}} the throne."`
/// from UTF-8 Unicode scalar (`char`) span `[char_start, char_end)`.
pub fn build_cloze_masked_text(
    sentence: &str,
    target_char_start: usize,
    target_char_end: usize,
) -> Result<String> {
    if target_char_start >= target_char_end {
        return Err(LexiGameError::Config(format!(
            "invalid cloze target span [{target_char_start}, {target_char_end})"
        )));
    }
    let (b_start, b_end) = byte_range_for_char_span(sentence, target_char_start, target_char_end)
        .ok_or_else(|| {
        LexiGameError::Config(format!(
            "cloze span [{target_char_start}, {target_char_end}) out of range for sentence"
        ))
    })?;
    let prefix = &sentence[..b_start];
    let target = &sentence[b_start..b_end];
    let suffix = &sentence[b_end..];
    Ok(format!("{prefix}{{{{c1::{target}}}}}{suffix}"))
}

/// Renders `"{{c1::usurp}}"` into a clean display blank `"[______]"` for Cloze prompts.
pub fn render_cloze_display_blank(cloze_masked_text: &str) -> String {
    let mut out = String::with_capacity(cloze_masked_text.len());
    let mut rest = cloze_masked_text;
    while let Some(start) = rest.find("{{c") {
        out.push_str(&rest[..start]);
        let after_marker = &rest[start..];
        if let Some(colon_rel) = after_marker.find("::") {
            if let Some(end_rel) = after_marker[colon_rel + 2..].find("}}") {
                out.push_str("[______]");
                rest = &after_marker[colon_rel + 2 + end_rel + 2..];
                continue;
            }
        }
        out.push_str("{{c");
        rest = &rest[start + 3..];
    }
    out.push_str(rest);
    out
}

/// Extracts the hidden target span from `"{{c1::usurp}}"`.
pub fn extract_cloze_target(cloze_masked_text: &str) -> Option<&str> {
    let start = cloze_masked_text.find("{{c")?;
    let after_start = &cloze_masked_text[start..];
    let colon_rel = after_start.find("::")?;
    let inner_start = colon_rel + 2;
    let end_rel = after_start[inner_start..].find("}}")?;
    Some(&after_start[inner_start..inner_start + end_rel])
}

/// Extracts Tier 0..3 progressive hints from `WordLookupResult` and optional `LexiGameSentenceAnalysis`.
pub fn extract_4_tier_hints(
    lookup: &WordLookupResult,
    sentence_analysis: Option<&LexiGameSentenceAnalysis>,
    sentence_text: &str,
    target_char_start: usize,
    target_char_end: usize,
) -> ProgressiveHints {
    let target_slice =
        lexigame_types::slice_char_span(sentence_text, target_char_start, target_char_end)
            .unwrap_or(&lookup.surface);

    let best_def = select_contextual_definition(&lookup.definitions, &lookup.contextual_pos);

    // Tier 0: POS + morphological root/affix split + collocation partner
    let mut tier0_parts = Vec::new();
    if !lookup.contextual_pos.trim().is_empty() {
        tier0_parts.push(format!("({})", lookup.contextual_pos.trim()));
    }
    if let Some(morph) = split_morphology(&lookup.surface, &lookup.lemma) {
        tier0_parts.push(morph);
    } else if !lookup.lemma.is_empty() && !lookup.lemma.eq_ignore_ascii_case(&lookup.surface) {
        tier0_parts.push(format!("root: {}", lookup.lemma));
    }
    if let Some(mwe) = lookup.overlapping_mwes.first() {
        tier0_parts.push(format!("chunk: {}", mwe.phrase_lower));
    } else if let Some(analysis) = sentence_analysis {
        if let Some(chunk) = analysis.collocations_and_chunks.first() {
            tier0_parts.push(format!("chunk: {}", chunk.chunk));
        }
    }
    let hint_tier0_struct = if tier0_parts.is_empty() {
        "lexical item".to_string()
    } else {
        tier0_parts.join(" • ")
    };

    // Tier 1: Context-narrowed 1-line English sense cue + first-letter stem cue (never leaks target/L1)
    let first_letter = make_first_letter_cue(target_slice);
    let en_cue = best_def
        .map(|d| d.en.trim())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            sentence_analysis.and_then(|a| {
                a.i_plus_1_notes
                    .iter()
                    .find(|n| n.target_item.eq_ignore_ascii_case(&lookup.lemma))
                    .and_then(|n| n.cloze_hint_en.as_deref())
            })
        });
    let hint_tier1_cue = match en_cue {
        Some(cue) => format!("{cue} • {first_letter}"),
        None => format!("stem cue: {first_letter}"),
    };

    // Tier 2: Contextual Chinese sense
    let context_sense_zh = best_def
        .map(|d| d.zh.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            lookup
                .overlapping_mwes
                .first()
                .map(|m| m.translation_zh.clone())
        })
        .unwrap_or_else(|| "（结合语境理解）".to_string());

    // Tier 3: Clause breakdown JSON, literal gloss, and pragmatic note
    let clause_breakdown_json = sentence_analysis
        .map(serde_json::to_string)
        .transpose()
        .ok()
        .flatten();
    let literal_gloss_zh = sentence_analysis.map(|a| {
        let joined: String = a
            .literal_mapping
            .iter()
            .map(|m| m.literal_zh.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if joined.trim().is_empty() {
            a.idiomatic_zh.clone()
        } else {
            joined
        }
    });
    let pragmatic_note = sentence_analysis.and_then(|a| {
        a.i_plus_1_notes
            .iter()
            .find(|n| {
                n.target_item.eq_ignore_ascii_case(&lookup.lemma)
                    || n.target_item.eq_ignore_ascii_case(target_slice)
            })
            .map(|n| n.why_here_zh.clone())
            .or_else(|| a.i_plus_1_notes.first().map(|n| n.why_here_zh.clone()))
    });

    ProgressiveHints {
        hint_tier0_struct,
        hint_tier1_cue,
        context_sense_zh,
        literal_gloss_zh,
        register_tag: Some(lookup.register_tag),
        pragmatic_note,
        clause_breakdown_json,
    }
}

fn select_contextual_definition<'a>(
    defs: &'a [WordDefinition],
    contextual_pos: &str,
) -> Option<&'a WordDefinition> {
    let pos_norm = contextual_pos.trim().to_ascii_uppercase();
    if !pos_norm.is_empty() {
        if let Some(exact) = defs.iter().find(|d| {
            let d_pos = d.pos.trim().to_ascii_uppercase();
            d_pos == pos_norm || d_pos.starts_with(&pos_norm) || pos_norm.starts_with(&d_pos)
        }) {
            return Some(exact);
        }
    }
    defs.first()
}

fn split_morphology(surface: &str, lemma: &str) -> Option<String> {
    let s = surface.trim().to_lowercase();
    let l = lemma.trim().to_lowercase();
    if s.is_empty() {
        return None;
    }

    let prefixes = ["un", "dis", "mis", "pre", "fore", "over", "under", "re"];
    let suffixes = [
        "ing", "ed", "ment", "ness", "able", "ible", "ous", "ful", "less", "ly", "es", "s",
    ];

    let mut prefix_found: Option<&str> = None;
    let mut stem = s.as_str();
    for p in prefixes {
        if let Some(rest) = stem.strip_prefix(p) {
            if rest.len() >= 3 && (l.starts_with(rest) || l == s || rest.starts_with(&l)) {
                prefix_found = Some(p);
                stem = rest;
                break;
            }
        }
    }

    let mut suffix_found: Option<&str> = None;
    for suf in suffixes {
        if let Some(rest) = stem.strip_suffix(suf) {
            if rest.len() >= 3 {
                suffix_found = Some(suf);
                stem = rest;
                break;
            }
        }
    }

    if prefix_found.is_some() || suffix_found.is_some() {
        let mut parts = Vec::new();
        if let Some(p) = prefix_found {
            parts.push(format!("{p}-"));
        }
        parts.push(stem.to_string());
        if let Some(suf) = suffix_found {
            parts.push(format!("-{suf}"));
        }
        return Some(format!("morph: {}", parts.join(" + ")));
    }
    None
}

/// Converts `"usurp"` -> `"u____"`, `"ward off"` -> `"w___ o__"`.
pub fn make_first_letter_cue(target: &str) -> String {
    target
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => {
                    let mut masked = String::new();
                    masked.push(first);
                    for c in chars {
                        if c.is_alphanumeric() {
                            masked.push('_');
                        } else {
                            masked.push(c);
                        }
                    }
                    masked
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
