use std::path::Path;

use lexigame_types::{LexiGameError, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

const DEFAULT_GRAMMAR_PATTERNS_JSON: &str = include_str!("../../../data/grammar_patterns.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubordinatorRule {
    pub trigger: String,
    pub clause_type: String,
    pub semantic_role: String,
    pub function_zh: String,
    pub priority: i32,
    #[serde(default)]
    pub implies_mood: Option<String>,
    #[serde(default)]
    pub is_archaic: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelativeMarkerRule {
    pub trigger: String,
    pub clause_type: String,
    pub antecedent: String,
    pub function_zh: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InversionTriggerRule {
    pub id: String,
    pub kind: String,
    pub clause_type: Option<String>,
    pub leading_tokens: Vec<String>,
    pub pattern_hint: String,
    #[serde(default)]
    pub requires_sentence_or_clause_initial: Option<bool>,
    #[serde(default)]
    pub requires_not_question_mark: Option<bool>,
    pub explanation_zh: String,
    pub example: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixedFrameRule {
    pub frame: String,
    pub kind: String,
    pub clause_type: String,
    pub meaning_zh: String,
    pub skeleton: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParticipialLeadRule {
    pub pattern: String,
    pub clause_type: String,
    pub construction: String,
    pub function_zh: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PassiveParticipialConfig {
    pub passive_auxiliaries: Vec<String>,
    pub perfect_auxiliaries: Vec<String>,
    pub modal_auxiliaries: Vec<String>,
    pub infinitive_markers: Vec<String>,
    pub participial_leads: Vec<ParticipialLeadRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchaicSyntaxConfig {
    pub pronouns: Vec<String>,
    pub archaic_auxiliaries: Vec<String>,
    pub archaic_verbal_suffixes: Vec<String>,
    pub archaic_perfect_be_verbs: Vec<String>,
    pub explanation_zh: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhrasalParticleConfig {
    pub particles: Vec<String>,
    pub separable_window_max_tokens: usize,
    pub blocked_intervening_pos: Vec<String>,
    pub example: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenseAspectTemplate {
    pub key: String,
    pub tense: String,
    pub aspect: String,
    pub explanation_zh: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GrammarPatternsDocument {
    pub subordinators: Vec<SubordinatorRule>,
    pub relative_markers: Vec<RelativeMarkerRule>,
    pub inversion_triggers: Vec<InversionTriggerRule>,
    pub conditional_and_fixed_frames: Vec<FixedFrameRule>,
    pub passive_and_participial_markers: PassiveParticipialConfig,
    pub archaic_syntax_markers: ArchaicSyntaxConfig,
    pub phrasal_verb_particles: PhrasalParticleConfig,
    pub tense_aspect_templates: Vec<TenseAspectTemplate>,
}

/// Deterministic Mode B syntactic pattern lexicon loaded from `lexicon.db` (`grammar_patterns`)
/// or `data/grammar_patterns.json`.
#[derive(Debug, Clone)]
pub struct GrammarLexicon {
    pub subordinators: Vec<SubordinatorRule>,
    pub relative_markers: Vec<RelativeMarkerRule>,
    pub inversion_triggers: Vec<InversionTriggerRule>,
    pub conditional_and_fixed_frames: Vec<FixedFrameRule>,
    pub passive_and_participial_markers: PassiveParticipialConfig,
    pub archaic_syntax_markers: ArchaicSyntaxConfig,
    pub phrasal_verb_particles: PhrasalParticleConfig,
    pub tense_aspect_templates: Vec<TenseAspectTemplate>,
}

impl GrammarLexicon {
    /// Loads the embedded default `data/grammar_patterns.json` rules (zero filesystem I/O).
    pub fn builtin_default() -> Result<Self> {
        Self::from_json_str(DEFAULT_GRAMMAR_PATTERNS_JSON)
    }

    pub fn from_json_str(json_str: &str) -> Result<Self> {
        let doc: GrammarPatternsDocument = serde_json::from_str(json_str)?;
        let mut subordinators = doc.subordinators;
        // Sort multi-word / higher priority triggers first for longest-match scanning.
        subordinators.sort_by(|a, b| {
            let len_cmp = b
                .trigger
                .split_whitespace()
                .count()
                .cmp(&a.trigger.split_whitespace().count());
            len_cmp.then_with(|| b.priority.cmp(&a.priority))
        });
        Ok(Self {
            subordinators,
            relative_markers: doc.relative_markers,
            inversion_triggers: doc.inversion_triggers,
            conditional_and_fixed_frames: doc.conditional_and_fixed_frames,
            passive_and_participial_markers: doc.passive_and_participial_markers,
            archaic_syntax_markers: doc.archaic_syntax_markers,
            phrasal_verb_particles: doc.phrasal_verb_particles,
            tense_aspect_templates: doc.tense_aspect_templates,
        })
    }

    pub fn from_json_file(path: impl AsRef<Path>) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::from_json_str(&text)
    }

    /// Loads `grammar_patterns` rows from an open `lexicon.db` SQLite connection, falling back
    /// cleanly to embedded defaults for any missing section.
    pub fn from_sqlite_conn(conn: &Connection) -> Result<Self> {
        let mut base = Self::builtin_default()?;
        let mut stmt = match conn
            .prepare("SELECT section, payload_json FROM grammar_patterns ORDER BY id ASC")
        {
            Ok(s) => s,
            Err(_) => return Ok(base),
        };

        let mut subs = Vec::new();
        let mut rels = Vec::new();
        let mut invs = Vec::new();
        let mut frames = Vec::new();
        let mut tams = Vec::new();

        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| LexiGameError::Database(e.to_string()))?;

        for row in rows {
            let (section, payload) = row.map_err(|e| LexiGameError::Database(e.to_string()))?;
            match section.as_str() {
                "subordinator" => subs.push(serde_json::from_str(&payload)?),
                "relative_marker" => rels.push(serde_json::from_str(&payload)?),
                "inversion_trigger" => invs.push(serde_json::from_str(&payload)?),
                "fixed_frame" => frames.push(serde_json::from_str(&payload)?),
                "passive_and_participial_markers" => {
                    base.passive_and_participial_markers = serde_json::from_str(&payload)?;
                }
                "archaic_syntax_markers" => {
                    base.archaic_syntax_markers = serde_json::from_str(&payload)?;
                }
                "phrasal_verb_particles" => {
                    base.phrasal_verb_particles = serde_json::from_str(&payload)?;
                }
                "tense_aspect" => tams.push(serde_json::from_str(&payload)?),
                _ => {}
            }
        }

        if !subs.is_empty() {
            subs.sort_by(|a: &SubordinatorRule, b: &SubordinatorRule| {
                b.trigger
                    .split_whitespace()
                    .count()
                    .cmp(&a.trigger.split_whitespace().count())
                    .then_with(|| b.priority.cmp(&a.priority))
            });
            base.subordinators = subs;
        }
        if !rels.is_empty() {
            base.relative_markers = rels;
        }
        if !invs.is_empty() {
            base.inversion_triggers = invs;
        }
        if !frames.is_empty() {
            base.conditional_and_fixed_frames = frames;
        }
        if !tams.is_empty() {
            base.tense_aspect_templates = tams;
        }

        Ok(base)
    }

    pub fn tense_aspect_explanation(&self, tense: &str, aspect: &str) -> String {
        self.tense_aspect_templates
            .iter()
            .find(|t| t.tense == tense && t.aspect == aspect)
            .map(|t| t.explanation_zh.clone())
            .unwrap_or_else(|| format!("{tense} {aspect} 时态体貌结构。"))
    }
}
