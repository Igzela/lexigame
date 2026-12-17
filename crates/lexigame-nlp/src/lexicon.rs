use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use aho_corasick::{AhoCorasick, MatchKind};
use fst::{Map, MapBuilder};
use lexigame_types::{
    LexiGameError, LookupRequest, MweCategory, MweMatch, RegisterTag, Result, StoragePaths,
    WordClassification, WordDefinition, WordFamiliarityStatus, WordFrequencyInfo, WordLookupResult,
};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::grammar::GrammarLexicon;
use crate::normalize::{
    find_token_at_char_span, normalize_ocr_text, normalize_word_key, tokenize_with_spans, TokenSpan,
};
use crate::pos_tagger::{PosLexiconView, PosPrior, PosTagger, PtbTag, TaggedToken};

const LEXICON_MMAP_BYTES: i64 = 268_435_456;

/// Full dictionary entry row read from `lexicon.db` (`entries` table).
#[derive(Debug, Clone, PartialEq)]
pub struct LexiconEntry {
    pub id: i64,
    pub word: String,
    pub word_lower: String,
    pub ipa_us: Option<String>,
    pub ipa_uk: Option<String>,
    pub pos_dist: Option<String>,
    pub definition_en: Option<String>,
    pub translation_zh: String,
    pub collins: u8,
    pub oxford: bool,
    pub tags: Vec<String>,
    pub bnc_rank: u32,
    pub frq_rank: u32,
    pub subtlex_zipf: Option<f32>,
    pub exchange: Option<String>,
    pub is_gaming_slang: bool,
    pub source_flags: u32,
    pub cefr: Option<String>,
    pub is_archaic_real: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InflectionRecord {
    pub surface_lower: String,
    pub coarse_pos: String,
    pub lemma_lower: String,
    pub morph_tag: String,
    pub morph_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractionRecord {
    pub surface_lower: String,
    pub expansion: String,
    pub lemma_lower: String,
    pub coarse_pos: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpaOverrideRecord {
    pub word_lower: String,
    pub coarse_pos: String,
    pub ipa_us: Option<String>,
    pub ipa_uk: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MweRecord {
    pub id: i64,
    pub phrase_lower: String,
    pub phrase_tokens: Vec<String>,
    pub category: MweCategory,
    pub separable: bool,
    pub pos: Option<String>,
    pub ipa_us: Option<String>,
    pub english_cue: Option<String>,
    pub translation_zh: String,
    pub explanation_zh: Option<String>,
    pub example_en: Option<String>,
    pub tags: Vec<String>,
    pub register_tag: RegisterTag,
    pub subtlex_zipf: Option<f32>,
}

/// High-speed (`< 30 ms` offline) read-only dictionary, inflection FST, MWE Aho-Corasick,
/// and contextual POS lookup engine backed by `data/lexicon.db`.
pub struct LexiconStore {
    db_path: PathBuf,
    conn: Mutex<Connection>,
    known_words_fst: Map<Vec<u8>>,
    entries_fst: Map<Vec<u8>>,
    pos_priors: Vec<PosPrior>,
    inflections_fst: Map<Vec<u8>>,
    inflection_groups: Vec<Vec<InflectionRecord>>,
    contractions_fst: Map<Vec<u8>>,
    contractions: Vec<ContractionRecord>,
    ipa_overrides: HashMap<String, Vec<IpaOverrideRecord>>,
    mwe_records: Vec<MweRecord>,
    mwe_automaton: AhoCorasick,
    separable_mwe_index: HashMap<String, Vec<usize>>,
    grammar_lexicon: GrammarLexicon,
    tagger: PosTagger,
}

impl LexiconStore {
    /// Resolves `lexicon.db` location via `$LEXIGAME_LEXICON_DB`, Seam 5 `StoragePaths`,
    /// or standard workspace relative paths (`data/lexicon.db`).
    pub fn resolve_lexicon_db_path() -> PathBuf {
        if let Some(override_path) = std::env::var_os("LEXIGAME_LEXICON_DB") {
            if !override_path.is_empty() {
                return PathBuf::from(override_path);
            }
        }
        let seam5 = StoragePaths::resolve_default().lexicon_db_path();
        if seam5.exists() {
            return seam5;
        }
        for candidate in [
            Path::new("data/lexicon.db"),
            Path::new("../data/lexicon.db"),
            Path::new("../../data/lexicon.db"),
        ] {
            if candidate.exists() {
                return candidate.to_path_buf();
            }
        }
        seam5
    }

    /// Opens `lexicon.db` from the resolved default path.
    pub fn open_default() -> Result<Self> {
        let path = Self::resolve_lexicon_db_path();
        Self::open(path)
    }

    /// Opens `lexicon.db` read-only with `mmap_size`, building in-memory `fst` and `aho-corasick`
    /// indexes for sub-millisecond word/MWE/morphology queries.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let db_path = path.as_ref().to_path_buf();
        if !db_path.exists() {
            return Err(LexiGameError::Database(format!(
                "lexicon database not found at {}",
                db_path.display()
            )));
        }

        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(map_db_err)?;

        conn.execute_batch(&format!(
            "PRAGMA mmap_size = {LEXICON_MMAP_BYTES};
             PRAGMA query_only = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -16384;"
        ))
        .map_err(map_db_err)?;

        let known_words_fst = load_known_words_fst(&conn)?;
        let (entries_fst, pos_priors) = load_entries_fst(&conn)?;
        let (inflections_fst, inflection_groups) = load_inflections_fst(&conn)?;
        let (contractions_fst, contractions) = load_contractions_fst(&conn)?;
        let ipa_overrides = load_ipa_overrides(&conn)?;
        let (mwe_records, mwe_automaton, separable_mwe_index) = load_mwes(&conn)?;
        let grammar_lexicon = GrammarLexicon::from_sqlite_conn(&conn)?;

        Ok(Self {
            db_path,
            conn: Mutex::new(conn),
            known_words_fst,
            entries_fst,
            pos_priors,
            inflections_fst,
            inflection_groups,
            contractions_fst,
            contractions,
            ipa_overrides,
            mwe_records,
            mwe_automaton,
            separable_mwe_index,
            grammar_lexicon,
            tagger: PosTagger::new(),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn known_words_count(&self) -> usize {
        self.known_words_fst.len()
    }

    pub fn entries_count(&self) -> usize {
        self.entries_fst.len()
    }

    pub fn mwe_count(&self) -> usize {
        self.mwe_records.len()
    }

    pub fn grammar_lexicon(&self) -> &GrammarLexicon {
        &self.grammar_lexicon
    }

    /// O(1) FST check returning `true` when `word` is a real English word in `known_words`,
    /// `entries`, `inflections`, or `contractions` (stripping outer punctuation and possessive `'s`).
    pub fn known_word_check(&self, word: &str) -> bool {
        self.known_word_source_flags(word).is_some()
    }

    /// Returns bitmask flags for a known English word (`known_words.source_flags`) or synthesized
    /// non-zero flag if present in `entries`/`inflections`/`contractions`.
    pub fn known_word_source_flags(&self, word: &str) -> Option<u32> {
        let cleaned = clean_single_token(word);
        if cleaned.is_empty() {
            return None;
        }
        if let Some(flags) = self.known_words_fst.get(cleaned.as_bytes()) {
            return Some(flags as u32);
        }
        if self.entries_fst.get(cleaned.as_bytes()).is_some()
            || self.inflections_fst.get(cleaned.as_bytes()).is_some()
            || self.contractions_fst.get(cleaned.as_bytes()).is_some()
        {
            return Some(1);
        }
        if let Some(stem) = cleaned.strip_suffix("'s") {
            if !stem.is_empty() {
                if let Some(flags) = self.known_words_fst.get(stem.as_bytes()) {
                    return Some(flags as u32);
                }
                if self.entries_fst.get(stem.as_bytes()).is_some()
                    || self.inflections_fst.get(stem.as_bytes()).is_some()
                {
                    return Some(1);
                }
            }
        }
        None
    }

    /// Returns `true` if `word` (or its resolved lemma) is marked `is_archaic_real` in `entries`
    /// or maps to an `ARCHAIC` inflection.
    pub fn is_archaic_real(&self, word: &str) -> bool {
        let cleaned = clean_single_token(word);
        if cleaned.is_empty() {
            return false;
        }
        if let Ok(Some(entry)) = self.entry_by_word(&cleaned) {
            if entry.is_archaic_real {
                return true;
            }
        }
        for infl in self.inflections_for(&cleaned) {
            if infl.morph_tag == "ARCHAIC" {
                return true;
            }
            if let Ok(Some(lemma_entry)) = self.entry_by_word(&infl.lemma_lower) {
                if lemma_entry.is_archaic_real {
                    return true;
                }
            }
        }
        false
    }

    /// Returns `subtlex_zipf` for `word` or its resolved lemma from `entries`.
    pub fn subtlex_zipf(&self, word: &str) -> Option<f32> {
        let cleaned = clean_single_token(word);
        if cleaned.is_empty() {
            return None;
        }
        if let Ok(Some(entry)) = self.entry_by_word(&cleaned) {
            if entry.subtlex_zipf.is_some() {
                return entry.subtlex_zipf;
            }
        }
        for infl in self.inflections_for(&cleaned) {
            if let Ok(Some(lemma_entry)) = self.entry_by_word(&infl.lemma_lower) {
                if lemma_entry.subtlex_zipf.is_some() {
                    return lemma_entry.subtlex_zipf;
                }
            }
        }
        if let Some(lemma) = self.regular_lemma_candidate(&cleaned, None) {
            if let Ok(Some(lemma_entry)) = self.entry_by_word(&lemma) {
                return lemma_entry.subtlex_zipf;
            }
        }
        None
    }

    /// Queries full `entries` row using FST ID index + SQLite `mmap` `PRIMARY KEY` lookup.
    pub fn entry_by_word(&self, word_lower: &str) -> Result<Option<LexiconEntry>> {
        let key = normalize_word_key(word_lower);
        let Some(packed) = self.entries_fst.get(key.as_bytes()) else {
            return Ok(None);
        };
        let entry_id = (packed & 0xffff_ffff) as i64;
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, word, word_lower, ipa_us, ipa_uk, pos_dist, definition_en,
                        translation_zh, collins, oxford, tags, bnc_rank, frq_rank,
                        subtlex_zipf, exchange, is_gaming_slang, source_flags, cefr, is_archaic_real
                 FROM entries WHERE id = ?1",
            )
            .map_err(map_db_err)?;

        stmt.query_row(params![entry_id], row_to_entry)
            .optional()
            .map_err(map_db_err)
    }

    /// Returns inflection candidates for `surface_lower` from the in-memory FST index.
    pub fn inflections_for(&self, surface_lower: &str) -> &[InflectionRecord] {
        let key = normalize_word_key(surface_lower);
        let Some(idx) = self.inflections_fst.get(key.as_bytes()) else {
            return &[];
        };
        self.inflection_groups
            .get(idx as usize)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Returns contraction expansion/lemma record for `surface_lower` from FST.
    pub fn contraction_for(&self, surface_lower: &str) -> Option<&ContractionRecord> {
        let key = normalize_word_key(surface_lower);
        let idx = self.contractions_fst.get(key.as_bytes())?;
        self.contractions.get(idx as usize)
    }

    /// Resolves `(ipa_us, ipa_uk)` override for `(word_lower, morph_tag, coarse_pos)` supporting
    /// heteronyms (`bow/NOUN` vs `bow/VERB`, `read/VBD` vs `read/VERB`, `slain/VERB`, etc.).
    pub fn ipa_override(
        &self,
        word_lower: &str,
        morph_tag: &str,
        coarse_pos: &str,
    ) -> Option<(Option<String>, Option<String>)> {
        let recs = self.ipa_overrides.get(word_lower)?;
        let pick = recs
            .iter()
            .find(|r| r.coarse_pos.eq_ignore_ascii_case(morph_tag))
            .or_else(|| {
                recs.iter()
                    .find(|r| r.coarse_pos.eq_ignore_ascii_case(coarse_pos))
            })
            .or_else(|| recs.iter().find(|r| r.coarse_pos == "ANY"))
            .or_else(|| recs.first())?;
        Some((pick.ipa_us.clone(), pick.ipa_uk.clone()))
    }

    /// Contextually POS-tags every token in `sentence`.
    pub fn tag_sentence(&self, sentence: &str) -> Vec<TaggedToken> {
        let tokens = tokenize_with_spans(sentence);
        self.tagger.tag_tokens(&tokens, self)
    }

    /// Scans `sentence` using the `aho-corasick` MWE automaton AND separable phrasal-verb
    /// windowing (up to `separable_window_max_tokens = 3` intervening tokens).
    pub fn find_mwes(&self, sentence: &str) -> Vec<MweMatch> {
        if sentence.trim().is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        let (norm, norm_byte_to_orig_char) = normalize_for_mwe_scan(sentence);
        let norm_bytes = norm.as_bytes();

        // 1. Contiguous Aho-Corasick scan with strict word-boundary validation.
        for mat in self.mwe_automaton.find_overlapping_iter(&norm) {
            let start = mat.start();
            let end = mat.end();
            if !is_word_boundary(norm_bytes, start, end) {
                continue;
            }
            let Some(&orig_start) = norm_byte_to_orig_char.get(start) else {
                continue;
            };
            let Some(&last_orig_char) = norm_byte_to_orig_char.get(end.saturating_sub(1)) else {
                continue;
            };
            let orig_end = last_orig_char + 1;
            let rec = &self.mwe_records[mat.pattern().as_usize()];
            matches.push(MweMatch {
                phrase_lower: rec.phrase_lower.clone(),
                category: rec.category,
                separable: rec.separable,
                char_start: orig_start,
                char_end: orig_end,
                pos: rec.pos.clone(),
                ipa_us: rec.ipa_us.clone(),
                translation_zh: rec.translation_zh.clone(),
                explanation_zh: rec.explanation_zh.clone(),
            });
        }

        // 2. Separable phrasal verb & idiom windowing (1..=max_gap intervening tokens).
        let tokens = tokenize_with_spans(sentence);
        let max_gap = self
            .grammar_lexicon
            .phrasal_verb_particles
            .separable_window_max_tokens
            .max(3);
        let mut seen: HashSet<(String, usize, usize)> = matches
            .iter()
            .map(|m| (m.phrase_lower.clone(), m.char_start, m.char_end))
            .collect();

        for i in 0..tokens.len() {
            let tok = &tokens[i];
            let head_candidates = self.verb_head_candidates(tok);
            for head in head_candidates {
                let Some(mwe_indices) = self.separable_mwe_index.get(&head) else {
                    continue;
                };
                for &mwe_idx in mwe_indices {
                    let rec = &self.mwe_records[mwe_idx];
                    if rec.phrase_tokens.len() < 2 {
                        continue;
                    }
                    let tail = &rec.phrase_tokens[1..];
                    for gap in 1..=max_gap {
                        let tail_start = i + 1 + gap;
                        if tail_start + tail.len() > tokens.len() {
                            break;
                        }
                        if has_blocked_intervening(&tokens, i + 1, tail_start) {
                            break;
                        }
                        let tail_matches = tail.iter().enumerate().all(|(t_off, expected)| {
                            let tt = &tokens[tail_start + t_off];
                            if t_off > 0
                                && (tt.preceded_by_comma
                                    || tt.preceded_by_clause_break
                                    || tt.preceded_by_sentence_break)
                            {
                                return false;
                            }
                            tt.clean_lower == *expected
                        });
                        if tail_matches {
                            let c_start = tok.clean_char_start;
                            let c_end = tokens[tail_start + tail.len() - 1].clean_char_end;
                            let key = (rec.phrase_lower.clone(), c_start, c_end);
                            if seen.insert(key) {
                                matches.push(MweMatch {
                                    phrase_lower: rec.phrase_lower.clone(),
                                    category: rec.category,
                                    separable: true,
                                    char_start: c_start,
                                    char_end: c_end,
                                    pos: rec.pos.clone(),
                                    ipa_us: rec.ipa_us.clone(),
                                    translation_zh: rec.translation_zh.clone(),
                                    explanation_zh: rec.explanation_zh.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }

        // Sort longest-first at earliest start offset, preserving non-redundant overlaps.
        matches.sort_by(|a, b| {
            a.char_start
                .cmp(&b.char_start)
                .then_with(|| (b.char_end - b.char_start).cmp(&(a.char_end - a.char_start)))
                .then_with(|| a.separable.cmp(&b.separable))
        });
        matches
    }

    /// Resolves a Seam 3 `LookupRequest` in `< 30 ms` completely offline.
    pub fn lookup_request(
        &self,
        req: &LookupRequest,
        user_vocab_zipf_threshold: f32,
    ) -> Result<WordLookupResult> {
        self.lookup_in_sentence(
            &req.enclosing_sentence,
            req.clicked_char_span,
            user_vocab_zipf_threshold,
            Some(&req.game_profile_id),
        )
    }

    /// Convenience single-word lookup (`clicked_char_span = [0, word.chars().count()]`).
    pub fn lookup_word(&self, word: &str) -> Result<WordLookupResult> {
        let len = word.chars().count();
        self.lookup_in_sentence(word, [0, len], 4.2, None)
    }

    /// Performs `< 30 ms` offline contextual word, morphology, IPA, MWE, and `i+1`/lore lookup
    /// on `sentence` at `clicked_char_span`.
    pub fn lookup_in_sentence(
        &self,
        sentence: &str,
        clicked_char_span: [usize; 2],
        user_vocab_zipf_threshold: f32,
        _game_profile_id: Option<&str>,
    ) -> Result<WordLookupResult> {
        let t0 = Instant::now();
        let tokens = tokenize_with_spans(sentence);
        if tokens.is_empty() {
            return Err(LexiGameError::Nlp(
                "cannot lookup empty sentence".to_string(),
            ));
        }

        let tagged = self.tagger.tag_tokens(&tokens, self);
        let tok_idx = find_token_at_char_span(&tokens, clicked_char_span).unwrap_or(0);
        let tok = &tokens[tok_idx];
        let ptb_tag = tagged[tok_idx].ptb_tag;
        let contextual_pos = ptb_tag.coarse_pos().to_string();

        // Find all MWEs in the sentence and filter those spanning/overlapping the clicked span.
        let all_mwes = self.find_mwes(sentence);
        let q_start = tok.clean_char_start.min(clicked_char_span[0]);
        let q_end = tok
            .clean_char_end
            .max(clicked_char_span[1].max(q_start + 1));
        let mut overlapping_mwes: Vec<MweMatch> = all_mwes
            .into_iter()
            .filter(|m| m.char_start < q_end && q_start < m.char_end)
            .collect();

        // Sort MWEs directly touching the clicked head/tail token ahead of broader spans.
        overlapping_mwes.sort_by_key(|m| {
            let direct_touch = !m.separable
                || (tok.clean_char_start == m.char_start || tok.clean_char_end == m.char_end);
            (
                !direct_touch,
                m.char_start,
                usize::MAX - (m.char_end - m.char_start),
            )
        });

        let resolved = self.resolve_morphology(tok, ptb_tag);

        let surface_entry = self.entry_by_word(tok.base_lower())?;
        let lemma_entry = if resolved.lemma != tok.base_lower() {
            self.entry_by_word(&resolved.lemma)?
        } else {
            surface_entry.clone()
        };

        let primary_entry = lemma_entry.as_ref().or(surface_entry.as_ref());

        // Resolve heteronym & surface/lemma IPA.
        let morph_tag_str = resolved.morph_tag.as_str();
        let override_surface = self.ipa_override(tok.base_lower(), morph_tag_str, &contextual_pos);
        let override_lemma = if resolved.lemma != tok.base_lower() {
            self.ipa_override(&resolved.lemma, morph_tag_str, &contextual_pos)
        } else {
            None
        };

        let ipa_us = override_surface
            .as_ref()
            .and_then(|(us, _)| us.clone())
            .or_else(|| surface_entry.as_ref().and_then(|e| e.ipa_us.clone()))
            .or_else(|| override_lemma.as_ref().and_then(|(us, _)| us.clone()))
            .or_else(|| lemma_entry.as_ref().and_then(|e| e.ipa_us.clone()));

        let ipa_uk = override_surface
            .as_ref()
            .and_then(|(_, uk)| uk.clone())
            .or_else(|| surface_entry.as_ref().and_then(|e| e.ipa_uk.clone()))
            .or_else(|| override_lemma.as_ref().and_then(|(_, uk)| uk.clone()))
            .or_else(|| lemma_entry.as_ref().and_then(|e| e.ipa_uk.clone()));

        let lemma_ipa_us = override_lemma
            .as_ref()
            .and_then(|(us, _)| us.clone())
            .or_else(|| lemma_entry.as_ref().and_then(|e| e.ipa_us.clone()))
            .or_else(|| ipa_us.clone());

        // Build POS-ranked bilingual definitions (Tier 1 EN cue + Tier 2 ZH gloss).
        let definitions = build_definitions(
            &contextual_pos,
            surface_entry.as_ref(),
            lemma_entry.as_ref(),
            &overlapping_mwes,
        );

        let mut tags: Vec<String> = primary_entry.map(|e| e.tags.clone()).unwrap_or_default();
        if let Some(se) = surface_entry.as_ref() {
            for t in &se.tags {
                if !tags.contains(t) {
                    tags.push(t.clone());
                }
            }
        }

        let is_archaic_real = surface_entry.as_ref().is_some_and(|e| e.is_archaic_real)
            || lemma_entry.as_ref().is_some_and(|e| e.is_archaic_real)
            || resolved.morph_tag == "ARCHAIC"
            || tags
                .iter()
                .any(|t| t == "archaic" || t == "literary_archaic");
        if is_archaic_real && !tags.iter().any(|t| t == "archaic") {
            tags.push("archaic".to_string());
        }

        let is_gaming_slang = surface_entry.as_ref().is_some_and(|e| e.is_gaming_slang)
            || lemma_entry.as_ref().is_some_and(|e| e.is_gaming_slang)
            || overlapping_mwes
                .iter()
                .any(|m| m.category == MweCategory::GamingSlang)
            || tags.iter().any(|t| t == "gaming_slang");

        let subtlex_zipf = lemma_entry
            .as_ref()
            .and_then(|e| e.subtlex_zipf)
            .or_else(|| surface_entry.as_ref().and_then(|e| e.subtlex_zipf))
            .or_else(|| {
                overlapping_mwes.first().and_then(|m| {
                    self.mwe_records
                        .iter()
                        .find(|r| r.phrase_lower == m.phrase_lower)
                        .and_then(|r| r.subtlex_zipf)
                })
            });

        let frequency = WordFrequencyInfo {
            subtlex_zipf,
            bnc_rank: primary_entry.map_or(0, |e| e.bnc_rank),
            frq_rank: primary_entry.map_or(0, |e| e.frq_rank),
            collins: primary_entry.map_or(0, |e| e.collins),
            oxford_core: primary_entry.is_some_and(|e| e.oxford),
            tags: tags.clone(),
        };

        let register_tag =
            determine_register_tag(is_gaming_slang, is_archaic_real, &tags, &overlapping_mwes);

        // 4-signal proper-noun & lore candidate check (`nlp-and-translation.md` §2.2).
        let is_known_any = self.known_word_check(tok.base_lower())
            || self.known_word_check(&resolved.lemma)
            || primary_entry.is_some();
        let preceded_by_honorific =
            tok_idx > 0 && is_honorific_or_title(&tokens[tok_idx - 1].clean_lower);
        let is_proper_noun_candidate = !is_known_any
            && ((tok.is_capitalized && !tok.preceded_by_sentence_break && tok.clean_lower != "i")
                || matches!(ptb_tag, PtbTag::Nnp | PtbTag::Nnps)
                || preceded_by_honorific
                || tok.possessive_stem.is_some());

        let lore_score = if is_proper_noun_candidate {
            let mut score = 0.65_f32;
            if tok.possessive_stem.is_some() {
                score += 0.15;
            }
            if preceded_by_honorific {
                score += 0.15;
            }
            if !tok.preceded_by_sentence_break {
                score += 0.10;
            }
            score.min(1.0)
        } else {
            0.0
        };

        let i_plus_1_status = if is_proper_noun_candidate {
            WordFamiliarityStatus::ProperNounLore
        } else if let Some(zipf) = subtlex_zipf {
            if zipf >= user_vocab_zipf_threshold + 0.45 {
                WordFamiliarityStatus::Known
            } else if zipf >= user_vocab_zipf_threshold - 1.4 {
                WordFamiliarityStatus::TargetIPlus1
            } else {
                WordFamiliarityStatus::RarePlus2
            }
        } else if is_gaming_slang || is_archaic_real {
            WordFamiliarityStatus::TargetIPlus1
        } else if is_known_any {
            WordFamiliarityStatus::Known
        } else {
            WordFamiliarityStatus::OcrArtifactSuspect
        };

        let classification = WordClassification {
            is_proper_noun: is_proper_noun_candidate && lore_score >= 0.70,
            is_proper_noun_candidate,
            is_gaming_slang,
            lore_score,
            i_plus_1_status,
        };

        let tts_cache_key = StoragePaths::tts_content_hash(&tok.clean, 1.0);
        let latency_ms = t0.elapsed().as_secs_f32() * 1000.0;

        Ok(WordLookupResult {
            latency_ms,
            surface: tok.clean.clone(),
            lemma: resolved.lemma,
            contextual_pos,
            morph_tag: resolved.morph_tag,
            morph_note: resolved.morph_note,
            ipa_us,
            ipa_uk,
            lemma_ipa_us,
            definitions,
            frequency,
            classification,
            overlapping_mwes,
            register_tag,
            tts_cache_key,
        })
    }

    pub fn mwe_records(&self) -> &[MweRecord] {
        &self.mwe_records
    }

    fn verb_head_candidates(&self, tok: &TokenSpan) -> Vec<String> {
        let mut out = Vec::new();
        let base = tok.base_lower().to_string();
        out.push(base.clone());
        for infl in self.inflections_for(&base) {
            if infl.coarse_pos == "VERB" && !out.contains(&infl.lemma_lower) {
                out.push(infl.lemma_lower.clone());
            }
        }
        if let Some(reg) = self.regular_lemma_candidate(&base, Some(PtbTag::Vbd)) {
            if !out.contains(&reg) {
                out.push(reg);
            }
        }
        out
    }

    pub(crate) fn resolve_morphology(&self, tok: &TokenSpan, ptb_tag: PtbTag) -> ResolvedMorph {
        let base = tok.base_lower();

        // 1. Contractions (`you've`, `aren't`, `'tis`).
        if let Some(contr) = self.contraction_for(&tok.clean_lower) {
            return ResolvedMorph {
                lemma: contr.lemma_lower.clone(),
                morph_tag: ptb_tag.as_str().to_string(),
                morph_note: contr
                    .note
                    .clone()
                    .or_else(|| Some(format!("Contraction of '{}'", contr.expansion))),
            };
        }

        // 2. Keep modal `should` on its own modal entry rather than mapping to `shall`.
        if ptb_tag == PtbTag::Md && base == "should" {
            return ResolvedMorph {
                lemma: "should".to_string(),
                morph_tag: "MD".to_string(),
                morph_note: Some("Modal auxiliary (also past/conditional of 'shall')".to_string()),
            };
        }

        // 3. Explicit `inflections` table lookup guided by contextual `ptb_tag`.
        let infls = self.inflections_for(base);
        if !infls.is_empty() {
            // If word is contextually ADJ and has a dedicated ADJ entry (e.g. "a wrought iron gate",
            // "the creeping blight"), keep the ADJ headword unless tagged VERB.
            if ptb_tag.is_adj() {
                if let Some(prior) = self.pos_prior(base) {
                    if prior.adj > 0.4 {
                        return ResolvedMorph {
                            lemma: base.to_string(),
                            morph_tag: ptb_tag.as_str().to_string(),
                            morph_note: infls.first().and_then(|r| r.morph_note.clone()),
                        };
                    }
                }
            }

            // When a zero-change irregular (`read`, `cast`, `beset`) is tagged base/present `VB`/`VBP`,
            // do not overwrite it with past-tense `VBD` from `inflections`.
            if matches!(ptb_tag, PtbTag::Vb | PtbTag::Vbp)
                && infls.iter().any(|r| r.lemma_lower == base)
            {
                return ResolvedMorph {
                    lemma: base.to_string(),
                    morph_tag: ptb_tag.as_str().to_string(),
                    morph_note: None,
                };
            }

            let target_coarse = ptb_tag.coarse_pos();
            let target_mtag = ptb_tag.as_str();
            let chosen = infls
                .iter()
                .find(|r| r.morph_tag.eq_ignore_ascii_case(target_mtag))
                .or_else(|| {
                    infls
                        .iter()
                        .find(|r| r.coarse_pos.eq_ignore_ascii_case(target_coarse))
                })
                .or_else(|| {
                    if ptb_tag.is_verb() {
                        infls.iter().find(|r| r.coarse_pos == "VERB")
                    } else {
                        None
                    }
                })
                .unwrap_or(&infls[0]);

            return ResolvedMorph {
                lemma: chosen.lemma_lower.clone(),
                morph_tag: if matches!(
                    ptb_tag,
                    PtbTag::Vbd | PtbTag::Vbn | PtbTag::Vbg | PtbTag::Vbz | PtbTag::Nns
                ) {
                    ptb_tag.as_str().to_string()
                } else {
                    chosen.morph_tag.clone()
                },
                morph_note: chosen.morph_note.clone(),
            };
        }

        // 4. Lexicon-verified regular suffix morphology (never invents non-words).
        if let Some(lemma) = self.regular_lemma_candidate(base, Some(ptb_tag)) {
            if lemma != base {
                let note = format!("{} form of '{}'", ptb_tag.as_str(), lemma);
                return ResolvedMorph {
                    lemma,
                    morph_tag: ptb_tag.as_str().to_string(),
                    morph_note: Some(note),
                };
            }
        }

        ResolvedMorph {
            lemma: base.to_string(),
            morph_tag: ptb_tag.as_str().to_string(),
            morph_note: None,
        }
    }

    fn regular_lemma_candidate(
        &self,
        surface_lower: &str,
        ptb_tag: Option<PtbTag>,
    ) -> Option<String> {
        let len = surface_lower.len();
        if len < 3 || !surface_lower.is_ascii() {
            return None;
        }
        // If `entries` already contains `surface_lower` matching the contextual POS, prefer keeping it
        // (e.g. `tarnished` adj, `warning` noun, `creeping` adj) unless explicitly tagged as inflected verb.
        if let Some(prior) = self.pos_prior(surface_lower) {
            if let Some(tag) = ptb_tag {
                let matches_entry = (tag.is_adj() && prior.adj >= 0.4)
                    || (tag.is_noun() && prior.noun >= 0.4 && tag != PtbTag::Nns)
                    || (tag == PtbTag::Vb && prior.verb >= 0.4);
                if matches_entry {
                    return Some(surface_lower.to_string());
                }
            }
        }

        let is_valid_base = |cand: &str| -> bool {
            cand.len() >= 2
                && (self.entries_fst.get(cand.as_bytes()).is_some()
                    || self.known_words_fst.get(cand.as_bytes()).is_some())
        };
        let pick_best = |candidates: Vec<String>| -> Option<String> {
            candidates
                .iter()
                .find(|c| self.entries_fst.get(c.as_bytes()).is_some())
                .cloned()
                .or_else(|| candidates.into_iter().find(|c| is_valid_base(c)))
        };

        let mut cands = Vec::new();
        let prefer_noun = matches!(ptb_tag, Some(PtbTag::Nns))
            || (matches!(ptb_tag, Some(PtbTag::Nn))
                && self.entries_fst.get(surface_lower.as_bytes()).is_none()
                && !surface_lower.ends_with("us")
                && !surface_lower.ends_with("is"));
        let prefer_verb_s = matches!(ptb_tag, Some(PtbTag::Vbz));
        let prefer_ed = matches!(ptb_tag, Some(PtbTag::Vbd | PtbTag::Vbn | PtbTag::Jj));
        let prefer_ing = matches!(ptb_tag, Some(PtbTag::Vbg));
        let prefer_comp = matches!(ptb_tag, Some(PtbTag::Jjr | PtbTag::Jjs));

        if (prefer_ed || ptb_tag.is_none()) && surface_lower.ends_with("ed") && len > 4 {
            if let Some(stem) = surface_lower.strip_suffix("ied") {
                cands.push(format!("{stem}y"));
            }
            if let Some(stem) = surface_lower.strip_suffix("ed") {
                cands.push(format!("{stem}e"));
                cands.push(stem.to_string());
                if stem.len() >= 3 {
                    let bytes = stem.as_bytes();
                    if bytes[bytes.len() - 1] == bytes[bytes.len() - 2] {
                        cands.push(stem[..stem.len() - 1].to_string());
                    }
                }
            }
        }

        if (prefer_ing || ptb_tag.is_none()) && surface_lower.ends_with("ing") && len > 5 {
            if let Some(stem) = surface_lower.strip_suffix("ying") {
                cands.push(format!("{stem}ie"));
            }
            if let Some(stem) = surface_lower.strip_suffix("ing") {
                cands.push(format!("{stem}e"));
                cands.push(stem.to_string());
                if stem.len() >= 3 {
                    let bytes = stem.as_bytes();
                    if bytes[bytes.len() - 1] == bytes[bytes.len() - 2] {
                        cands.push(stem[..stem.len() - 1].to_string());
                    }
                }
            }
        }

        if (prefer_noun || prefer_verb_s || ptb_tag.is_none())
            && surface_lower.ends_with('s')
            && !surface_lower.ends_with("ss")
            && len > 3
        {
            if let Some(stem) = surface_lower.strip_suffix("ies") {
                cands.push(format!("{stem}y"));
            }
            if prefer_noun {
                if let Some(stem) = surface_lower.strip_suffix("ves") {
                    cands.push(format!("{stem}f"));
                    cands.push(format!("{stem}fe"));
                }
            }
            if let Some(stem) = surface_lower.strip_suffix("es") {
                if stem.ends_with('s')
                    || stem.ends_with('x')
                    || stem.ends_with('z')
                    || stem.ends_with("ch")
                    || stem.ends_with("sh")
                {
                    cands.push(stem.to_string());
                }
                cands.push(format!("{stem}e"));
            }
            if let Some(stem) = surface_lower.strip_suffix('s') {
                cands.push(stem.to_string());
            }
        }

        if prefer_comp {
            if let Some(stem) = surface_lower.strip_suffix("ier") {
                cands.push(format!("{stem}y"));
            } else if let Some(stem) = surface_lower.strip_suffix("iest") {
                cands.push(format!("{stem}y"));
            } else if let Some(stem) = surface_lower.strip_suffix("er") {
                cands.push(format!("{stem}e"));
                cands.push(stem.to_string());
            } else if let Some(stem) = surface_lower.strip_suffix("est") {
                cands.push(format!("{stem}e"));
                cands.push(stem.to_string());
            }
        }

        // Archaic `-eth` / `-est` verb endings (`seeketh`, `heedest`).
        if let Some(stem) = surface_lower.strip_suffix("eth") {
            if stem.len() >= 3 {
                cands.push(format!("{stem}e"));
                cands.push(stem.to_string());
            }
        }
        if let Some(stem) = surface_lower.strip_suffix("est") {
            if stem.len() >= 3 && matches!(ptb_tag, Some(PtbTag::Vbp | PtbTag::Vb | PtbTag::Vbz)) {
                cands.push(format!("{stem}e"));
                cands.push(stem.to_string());
            }
        }

        pick_best(cands)
    }
}

impl PosLexiconView for LexiconStore {
    fn pos_prior(&self, word_lower: &str) -> Option<PosPrior> {
        let packed = self.entries_fst.get(word_lower.as_bytes())?;
        let dense_idx = (packed >> 32) as usize;
        self.pos_priors.get(dense_idx).copied()
    }

    fn inflection_tags(&self, surface_lower: &str) -> Vec<(&'static str, &'static str)> {
        self.inflections_for(surface_lower)
            .iter()
            .map(|r| {
                (
                    leak_coarse_pos_str(&r.coarse_pos),
                    leak_morph_tag_str(&r.morph_tag),
                )
            })
            .collect()
    }

    fn contraction_coarse_pos(&self, surface_lower: &str) -> Option<&'static str> {
        self.contraction_for(surface_lower)
            .map(|c| leak_coarse_pos_str(&c.coarse_pos))
    }

    fn is_known_word(&self, word_lower: &str) -> bool {
        self.known_word_check(word_lower)
    }

    fn is_separable_phrasal_pair(&self, head_lower: &str, particle_lower: &str) -> bool {
        let candidates = self
            .separable_mwe_index
            .get(head_lower)
            .into_iter()
            .flatten();
        for &idx in candidates {
            let rec = &self.mwe_records[idx];
            if rec
                .phrase_tokens
                .get(1)
                .is_some_and(|p| p == particle_lower)
            {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedMorph {
    pub lemma: String,
    pub morph_tag: String,
    pub morph_note: Option<String>,
}

fn leak_coarse_pos_str(s: &str) -> &'static str {
    match s {
        "VERB" => "VERB",
        "NOUN" => "NOUN",
        "ADJ" => "ADJ",
        "ADV" => "ADV",
        "PRON" => "PRON",
        "PROPN" => "PROPN",
        "DET" => "DET",
        "ADP" => "ADP",
        "CONJ" => "CONJ",
        "PART" => "PART",
        _ => "X",
    }
}

fn leak_morph_tag_str(s: &str) -> &'static str {
    match s {
        "VBD" => "VBD",
        "VBN" => "VBN",
        "VBG" => "VBG",
        "VBZ" => "VBZ",
        "VBP" => "VBP",
        "VB" => "VB",
        "NNS" => "NNS",
        "NN" => "NN",
        "JJR" => "JJR",
        "JJS" => "JJS",
        "JJ" => "JJ",
        "CONTR" => "CONTR",
        "ARCHAIC" => "ARCHAIC",
        _ => "X",
    }
}

fn clean_single_token(word: &str) -> String {
    let norm = normalize_ocr_text(word);
    let trimmed = norm
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-');
    trimmed.to_lowercase()
}

fn is_honorific_or_title(w: &str) -> bool {
    matches!(
        w,
        "lord"
            | "lady"
            | "sir"
            | "dame"
            | "king"
            | "queen"
            | "prince"
            | "princess"
            | "saint"
            | "elder"
            | "master"
            | "warden"
            | "captain"
            | "general"
            | "archmage"
            | "magister"
            | "duke"
            | "duchess"
            | "baron"
            | "count"
            | "emperor"
            | "empress"
            | "commander"
    )
}

fn has_blocked_intervening(tokens: &[TokenSpan], start: usize, end: usize) -> bool {
    for tok in &tokens[start..end] {
        if tok.preceded_by_sentence_break || tok.preceded_by_clause_break || tok.preceded_by_comma {
            return true;
        }
        if matches!(
            tok.clean_lower.as_str(),
            "and"
                | "but"
                | "or"
                | "nor"
                | "if"
                | "unless"
                | "although"
                | "though"
                | "because"
                | "since"
                | "while"
                | "whilst"
                | "when"
                | "where"
                | "which"
                | "who"
                | "whom"
                | "that"
                | "until"
                | "ere"
                | "lest"
        ) {
            return true;
        }
    }
    false
}

fn normalize_for_mwe_scan(sentence: &str) -> (String, Vec<usize>) {
    let mut norm = String::with_capacity(sentence.len());
    let mut byte_to_orig_char = Vec::with_capacity(sentence.len());
    let mut prev_space = false;

    for (orig_c_idx, ch) in sentence.chars().enumerate() {
        if ch.is_whitespace() {
            if !prev_space {
                norm.push(' ');
                byte_to_orig_char.push(orig_c_idx);
                prev_space = true;
            }
            continue;
        }
        prev_space = false;
        let replacement = match ch {
            '\u{2018}' | '\u{2019}' | '\u{02BC}' | '\u{02B9}' | '`' => "'",
            '\u{201C}' | '\u{201D}' => "\"",
            '\u{2013}' | '\u{2014}' | '\u{2212}' => "-",
            '\u{FB00}' => "ff",
            '\u{FB01}' => "fi",
            '\u{FB02}' => "fl",
            '\u{FB03}' => "ffi",
            '\u{FB04}' => "ffl",
            _ => {
                let start_len = norm.len();
                norm.push(ch);
                for _ in start_len..norm.len() {
                    byte_to_orig_char.push(orig_c_idx);
                }
                continue;
            }
        };
        for b in replacement.as_bytes() {
            norm.push(*b as char);
            byte_to_orig_char.push(orig_c_idx);
        }
    }
    (norm, byte_to_orig_char)
}

fn is_word_boundary(bytes: &[u8], start: usize, end: usize) -> bool {
    let left_ok = start == 0 || !is_word_byte(bytes[start - 1]);
    let right_ok = end >= bytes.len() || !is_word_byte(bytes[end]);
    left_ok && right_ok
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn build_definitions(
    contextual_pos: &str,
    surface_entry: Option<&LexiconEntry>,
    lemma_entry: Option<&LexiconEntry>,
    overlapping_mwes: &[MweMatch],
) -> Vec<WordDefinition> {
    let mut defs = Vec::new();
    let target_letter = match contextual_pos {
        "VERB" => "v",
        "NOUN" | "PROPN" => "n",
        "ADJ" => "a",
        "ADV" => "r",
        "PRON" => "pron",
        "ADP" => "prep",
        "CONJ" => "c",
        "DET" => "art",
        _ => "",
    };

    let push_entry = |entry: &LexiconEntry, out: &mut Vec<WordDefinition>| {
        let pos_letter = entry_primary_pos_letter(entry);
        let en = entry.definition_en.clone().unwrap_or_default();
        let zh = entry.translation_zh.clone();
        if (!en.is_empty() || !zh.is_empty()) && !out.iter().any(|d| d.zh == zh && d.en == en) {
            out.push(WordDefinition {
                pos: pos_letter,
                zh,
                en,
            });
        }
    };

    if let Some(le) = lemma_entry {
        push_entry(le, &mut defs);
    }
    if let Some(se) = surface_entry {
        if lemma_entry.is_none_or(|le| le.word_lower != se.word_lower) {
            push_entry(se, &mut defs);
        }
    }

    // If contextual POS is VERB (e.g. `ward` in `ward off`) while `entries` only carried noun,
    // supplement with matching MWE sense so Tier 1 cue & Tier 2 gloss reflect verb usage cleanly.
    if !target_letter.is_empty() && !defs.iter().any(|d| d.pos == target_letter) {
        for mwe in overlapping_mwes {
            let mwe_matches_pos = mwe
                .pos
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(contextual_pos))
                || (contextual_pos == "VERB" && mwe.category == MweCategory::PhrasalVerb);
            if mwe_matches_pos {
                defs.insert(
                    0,
                    WordDefinition {
                        pos: target_letter.to_string(),
                        zh: mwe.translation_zh.clone(),
                        en: mwe
                            .explanation_zh
                            .clone()
                            .unwrap_or_else(|| format!("phrasal unit: {}", mwe.phrase_lower)),
                    },
                );
                break;
            }
        }
    }

    // Rank definition matching `contextual_pos` first.
    if !target_letter.is_empty() {
        defs.sort_by_key(|d| usize::from(d.pos != target_letter));
    }

    defs
}

fn entry_primary_pos_letter(entry: &LexiconEntry) -> String {
    let prior = PosPrior::parse_pos_dist(entry.pos_dist.as_deref());
    match prior.dominant_coarse() {
        Some("VERB") => "v".to_string(),
        Some("NOUN") => "n".to_string(),
        Some("ADJ") => "a".to_string(),
        Some("ADV") => "r".to_string(),
        Some("PRON") => "pron".to_string(),
        Some("ADP") => "prep".to_string(),
        Some("CONJ") => "c".to_string(),
        Some("DET") => "art".to_string(),
        _ => entry
            .pos_dist
            .as_deref()
            .and_then(|s| s.split(':').next())
            .unwrap_or("n")
            .to_string(),
    }
}

fn determine_register_tag(
    is_gaming_slang: bool,
    is_archaic_real: bool,
    tags: &[String],
    overlapping_mwes: &[MweMatch],
) -> RegisterTag {
    if is_gaming_slang {
        return RegisterTag::GamingSlang;
    }
    if is_archaic_real
        || tags
            .iter()
            .any(|t| matches!(t.as_str(), "archaic" | "literary_archaic" | "literary"))
    {
        return RegisterTag::LiteraryArchaic;
    }
    if tags.iter().any(|t| t == "formal") {
        return RegisterTag::Formal;
    }
    if tags.iter().any(|t| t == "colloquial") {
        return RegisterTag::Colloquial;
    }
    if overlapping_mwes
        .iter()
        .any(|m| m.category == MweCategory::GamingSlang)
    {
        return RegisterTag::GamingSlang;
    }
    RegisterTag::Everyday
}

fn load_known_words_fst(conn: &Connection) -> Result<Map<Vec<u8>>> {
    let mut stmt = conn
        .prepare(
            "SELECT word_lower, source_flags FROM known_words ORDER BY word_lower COLLATE BINARY",
        )
        .map_err(map_db_err)?;
    let mut rows = stmt.query([]).map_err(map_db_err)?;

    let mut builder = MapBuilder::memory();
    let mut prev_key = Vec::<u8>::new();
    let mut has_prev = false;
    let mut fallback_items: Option<Vec<(Vec<u8>, u64)>> = None;

    while let Some(row) = rows.next().map_err(map_db_err)? {
        let word = row
            .get_ref(0)
            .map_err(map_db_err)?
            .as_str()
            .map_err(map_db_err)?;
        let flags = row
            .get_ref(1)
            .map_err(map_db_err)?
            .as_i64()
            .map_err(map_db_err)?
            .max(0) as u64;
        let bytes = word.as_bytes();

        if let Some(ref mut items) = fallback_items {
            items.push((bytes.to_vec(), flags));
            continue;
        }

        if !has_prev || prev_key.as_slice() < bytes {
            if has_prev && prev_key.as_slice() == bytes {
                continue;
            }
            if builder.insert(bytes, flags).is_ok() {
                prev_key.clear();
                prev_key.extend_from_slice(bytes);
                has_prev = true;
                continue;
            }
        }

        // Unlikely fallback if collation wasn't strict binary ascending.
        let items = vec![(bytes.to_vec(), flags)];
        fallback_items = Some(items);
    }

    if let Some(mut items) = fallback_items {
        // Re-scan completely to avoid losing previously inserted items.
        items.clear();
        let mut stmt2 = conn
            .prepare("SELECT word_lower, source_flags FROM known_words")
            .map_err(map_db_err)?;
        let mut rows2 = stmt2.query([]).map_err(map_db_err)?;
        while let Some(row) = rows2.next().map_err(map_db_err)? {
            let w = row
                .get_ref(0)
                .map_err(map_db_err)?
                .as_str()
                .map_err(map_db_err)?;
            let f = row
                .get_ref(1)
                .map_err(map_db_err)?
                .as_i64()
                .map_err(map_db_err)?
                .max(0) as u64;
            items.push((w.as_bytes().to_vec(), f));
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items.dedup_by(|a, b| a.0 == b.0);
        let mut b2 = MapBuilder::memory();
        for (k, v) in items {
            b2.insert(&k, v)
                .map_err(|e| LexiGameError::Nlp(format!("fst build error: {e}")))?;
        }
        return Ok(b2.into_map());
    }

    Ok(builder.into_map())
}

fn load_entries_fst(conn: &Connection) -> Result<(Map<Vec<u8>>, Vec<PosPrior>)> {
    let mut stmt = conn
        .prepare("SELECT word_lower, id, pos_dist FROM entries ORDER BY word_lower COLLATE BINARY")
        .map_err(map_db_err)?;
    let mut rows = stmt.query([]).map_err(map_db_err)?;

    let mut pairs: Vec<(Vec<u8>, u64)> = Vec::new();
    let mut priors: Vec<PosPrior> = Vec::new();

    while let Some(row) = rows.next().map_err(map_db_err)? {
        let wl = row
            .get_ref(0)
            .map_err(map_db_err)?
            .as_str()
            .map_err(map_db_err)?;
        let id = row
            .get_ref(1)
            .map_err(map_db_err)?
            .as_i64()
            .map_err(map_db_err)?
            .max(0) as u64;
        let pos_dist: Option<String> = row.get(2).map_err(map_db_err)?;
        let dense_idx = priors.len() as u64;
        priors.push(PosPrior::parse_pos_dist(pos_dist.as_deref()));
        let packed = (dense_idx << 32) | (id & 0xffff_ffff);
        pairs.push((wl.as_bytes().to_vec(), packed));
    }

    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs.dedup_by(|a, b| a.0 == b.0);

    let mut builder = MapBuilder::memory();
    for (k, v) in pairs {
        builder
            .insert(&k, v)
            .map_err(|e| LexiGameError::Nlp(format!("entries fst error: {e}")))?;
    }
    Ok((builder.into_map(), priors))
}

type InflectionFstData = (Map<Vec<u8>>, Vec<Vec<InflectionRecord>>);
type MweIndexData = (Vec<MweRecord>, AhoCorasick, HashMap<String, Vec<usize>>);

fn load_inflections_fst(conn: &Connection) -> Result<InflectionFstData> {
    let mut stmt = conn
        .prepare(
            "SELECT surface_lower, coarse_pos, lemma_lower, morph_tag, morph_note
             FROM inflections
             ORDER BY surface_lower COLLATE BINARY, coarse_pos, lemma_lower, morph_tag",
        )
        .map_err(map_db_err)?;
    let mut rows = stmt.query([]).map_err(map_db_err)?;

    let mut groups: Vec<(Vec<u8>, Vec<InflectionRecord>)> = Vec::new();
    while let Some(row) = rows.next().map_err(map_db_err)? {
        let surf: String = row.get(0).map_err(map_db_err)?;
        let rec = InflectionRecord {
            surface_lower: surf.clone(),
            coarse_pos: row.get(1).map_err(map_db_err)?,
            lemma_lower: row.get(2).map_err(map_db_err)?,
            morph_tag: row.get(3).map_err(map_db_err)?,
            morph_note: row.get(4).map_err(map_db_err)?,
        };
        if let Some((last_key, list)) = groups.last_mut() {
            if last_key.as_slice() == surf.as_bytes() {
                list.push(rec);
                continue;
            }
        }
        groups.push((surf.into_bytes(), vec![rec]));
    }

    groups.sort_by(|a, b| a.0.cmp(&b.0));
    let mut builder = MapBuilder::memory();
    let mut out_groups = Vec::with_capacity(groups.len());
    for (idx, (k, list)) in groups.into_iter().enumerate() {
        builder
            .insert(&k, idx as u64)
            .map_err(|e| LexiGameError::Nlp(format!("inflections fst error: {e}")))?;
        out_groups.push(list);
    }
    Ok((builder.into_map(), out_groups))
}

fn load_contractions_fst(conn: &Connection) -> Result<(Map<Vec<u8>>, Vec<ContractionRecord>)> {
    let mut stmt = conn
        .prepare(
            "SELECT surface_lower, expansion, lemma_lower, coarse_pos, note
             FROM contractions
             ORDER BY surface_lower COLLATE BINARY",
        )
        .map_err(map_db_err)?;
    let mut rows = stmt.query([]).map_err(map_db_err)?;

    let mut records = Vec::new();
    while let Some(row) = rows.next().map_err(map_db_err)? {
        records.push(ContractionRecord {
            surface_lower: row.get(0).map_err(map_db_err)?,
            expansion: row.get(1).map_err(map_db_err)?,
            lemma_lower: row.get(2).map_err(map_db_err)?,
            coarse_pos: row.get(3).map_err(map_db_err)?,
            note: row.get(4).map_err(map_db_err)?,
        });
    }
    records.sort_by(|a, b| a.surface_lower.as_bytes().cmp(b.surface_lower.as_bytes()));
    records.dedup_by(|a, b| a.surface_lower == b.surface_lower);

    let mut builder = MapBuilder::memory();
    for (idx, rec) in records.iter().enumerate() {
        builder
            .insert(rec.surface_lower.as_bytes(), idx as u64)
            .map_err(|e| LexiGameError::Nlp(format!("contractions fst error: {e}")))?;
    }
    Ok((builder.into_map(), records))
}

fn load_ipa_overrides(conn: &Connection) -> Result<HashMap<String, Vec<IpaOverrideRecord>>> {
    let mut stmt = conn
        .prepare("SELECT word_lower, coarse_pos, ipa_us, ipa_uk FROM ipa_overrides")
        .map_err(map_db_err)?;
    let mut rows = stmt.query([]).map_err(map_db_err)?;
    let mut map: HashMap<String, Vec<IpaOverrideRecord>> = HashMap::new();
    while let Some(row) = rows.next().map_err(map_db_err)? {
        let rec = IpaOverrideRecord {
            word_lower: row.get(0).map_err(map_db_err)?,
            coarse_pos: row.get(1).map_err(map_db_err)?,
            ipa_us: row.get(2).map_err(map_db_err)?,
            ipa_uk: row.get(3).map_err(map_db_err)?,
        };
        map.entry(rec.word_lower.clone()).or_default().push(rec);
    }
    Ok(map)
}

fn load_mwes(conn: &Connection) -> Result<MweIndexData> {
    let mut stmt = conn
        .prepare(
            "SELECT id, phrase_lower, category, separable, pos, ipa_us, english_cue,
                    translation_zh, explanation_zh, example_en, tags, register_tag, subtlex_zipf
             FROM mwe_lexicon
             ORDER BY id ASC",
        )
        .map_err(map_db_err)?;
    let mut rows = stmt.query([]).map_err(map_db_err)?;
    let mut records = Vec::new();
    let mut sep_index: HashMap<String, Vec<usize>> = HashMap::new();

    while let Some(row) = rows.next().map_err(map_db_err)? {
        let phrase_lower: String = row.get(1).map_err(map_db_err)?;
        let cat_str: String = row.get(2).map_err(map_db_err)?;
        let sep_int: i64 = row.get(3).map_err(map_db_err)?;
        let separable = sep_int != 0;
        let tags_raw: Option<String> = row.get(10).map_err(map_db_err)?;
        let reg_raw: Option<String> = row.get(11).map_err(map_db_err)?;
        let phrase_tokens: Vec<String> = phrase_lower
            .split_whitespace()
            .map(ToString::to_string)
            .collect();

        let idx = records.len();
        if separable && phrase_tokens.len() >= 2 {
            sep_index
                .entry(phrase_tokens[0].clone())
                .or_default()
                .push(idx);
        }

        records.push(MweRecord {
            id: row.get(0).map_err(map_db_err)?,
            phrase_lower,
            phrase_tokens,
            category: parse_mwe_category(&cat_str),
            separable,
            pos: row.get(4).map_err(map_db_err)?,
            ipa_us: row.get(5).map_err(map_db_err)?,
            english_cue: row.get(6).map_err(map_db_err)?,
            translation_zh: row.get(7).map_err(map_db_err)?,
            explanation_zh: row.get(8).map_err(map_db_err)?,
            example_en: row.get(9).map_err(map_db_err)?,
            tags: tags_raw
                .unwrap_or_default()
                .split_whitespace()
                .map(ToString::to_string)
                .collect(),
            register_tag: parse_register_tag(reg_raw.as_deref()),
            subtlex_zipf: row
                .get::<_, Option<f64>>(12)
                .map_err(map_db_err)?
                .map(|v| v as f32),
        });
    }

    let automaton = AhoCorasick::builder()
        .match_kind(MatchKind::Standard)
        .ascii_case_insensitive(true)
        .build(records.iter().map(|r| r.phrase_lower.as_str()))
        .map_err(|e| LexiGameError::Nlp(format!("aho-corasick build error: {e}")))?;

    Ok((records, automaton, sep_index))
}

fn parse_mwe_category(s: &str) -> MweCategory {
    match s {
        "gaming_slang" => MweCategory::GamingSlang,
        "phrasal_verb" => MweCategory::PhrasalVerb,
        "idiom" => MweCategory::Idiom,
        _ => MweCategory::Collocation,
    }
}

fn parse_register_tag(s: Option<&str>) -> RegisterTag {
    match s.unwrap_or("everyday") {
        "literary_archaic" => RegisterTag::LiteraryArchaic,
        "gaming_slang" => RegisterTag::GamingSlang,
        "formal" => RegisterTag::Formal,
        "colloquial" => RegisterTag::Colloquial,
        _ => RegisterTag::Everyday,
    }
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<LexiconEntry> {
    let tags_raw: Option<String> = row.get(10)?;
    Ok(LexiconEntry {
        id: row.get(0)?,
        word: row.get(1)?,
        word_lower: row.get(2)?,
        ipa_us: row.get(3)?,
        ipa_uk: row.get(4)?,
        pos_dist: row.get(5)?,
        definition_en: row.get(6)?,
        translation_zh: row.get(7)?,
        collins: row.get::<_, i64>(8)?.clamp(0, 255) as u8,
        oxford: row.get::<_, i64>(9)? != 0,
        tags: tags_raw
            .unwrap_or_default()
            .split_whitespace()
            .map(ToString::to_string)
            .collect(),
        bnc_rank: row.get::<_, i64>(11)?.max(0) as u32,
        frq_rank: row.get::<_, i64>(12)?.max(0) as u32,
        subtlex_zipf: row.get::<_, Option<f64>>(13)?.map(|v| v as f32),
        exchange: row.get(14)?,
        is_gaming_slang: row.get::<_, i64>(15)? != 0,
        source_flags: row.get::<_, i64>(16)?.max(0) as u32,
        cefr: row.get(17)?,
        is_archaic_real: row.get::<_, i64>(18)? != 0,
    })
}

fn map_db_err<E: std::fmt::Display>(e: E) -> LexiGameError {
    LexiGameError::Database(e.to_string())
}
