use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::normalize::TokenSpan;

/// Penn Treebank Part-of-Speech tagset used by the Pure-Rust Averaged Perceptron tagger
/// and Mode B deterministic clause analyzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PtbTag {
    Nn = 0,
    Nns,
    Nnp,
    Nnps,
    Vb,
    Vbd,
    Vbg,
    Vbn,
    Vbp,
    Vbz,
    Md,
    Jj,
    Jjr,
    Jjs,
    Rb,
    Rbr,
    Rbs,
    Wrb,
    Prp,
    PrpS,
    Wp,
    WpS,
    Dt,
    Wdt,
    In,
    Cc,
    Rp,
    To,
    Cd,
    Uh,
    Ex,
    Pdt,
    Fw,
    Sym,
}

impl PtbTag {
    pub const COUNT: usize = 34;

    pub const ALL: [PtbTag; Self::COUNT] = [
        Self::Nn,
        Self::Nns,
        Self::Nnp,
        Self::Nnps,
        Self::Vb,
        Self::Vbd,
        Self::Vbg,
        Self::Vbn,
        Self::Vbp,
        Self::Vbz,
        Self::Md,
        Self::Jj,
        Self::Jjr,
        Self::Jjs,
        Self::Rb,
        Self::Rbr,
        Self::Rbs,
        Self::Wrb,
        Self::Prp,
        Self::PrpS,
        Self::Wp,
        Self::WpS,
        Self::Dt,
        Self::Wdt,
        Self::In,
        Self::Cc,
        Self::Rp,
        Self::To,
        Self::Cd,
        Self::Uh,
        Self::Ex,
        Self::Pdt,
        Self::Fw,
        Self::Sym,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Nn => "NN",
            Self::Nns => "NNS",
            Self::Nnp => "NNP",
            Self::Nnps => "NNPS",
            Self::Vb => "VB",
            Self::Vbd => "VBD",
            Self::Vbg => "VBG",
            Self::Vbn => "VBN",
            Self::Vbp => "VBP",
            Self::Vbz => "VBZ",
            Self::Md => "MD",
            Self::Jj => "JJ",
            Self::Jjr => "JJR",
            Self::Jjs => "JJS",
            Self::Rb => "RB",
            Self::Rbr => "RBR",
            Self::Rbs => "RBS",
            Self::Wrb => "WRB",
            Self::Prp => "PRP",
            Self::PrpS => "PRP$",
            Self::Wp => "WP",
            Self::WpS => "WP$",
            Self::Dt => "DT",
            Self::Wdt => "WDT",
            Self::In => "IN",
            Self::Cc => "CC",
            Self::Rp => "RP",
            Self::To => "TO",
            Self::Cd => "CD",
            Self::Uh => "UH",
            Self::Ex => "EX",
            Self::Pdt => "PDT",
            Self::Fw => "FW",
            Self::Sym => "SYM",
        }
    }

    pub const fn coarse_pos(self) -> &'static str {
        match self {
            Self::Nn | Self::Nns => "NOUN",
            Self::Nnp | Self::Nnps => "PROPN",
            Self::Vb | Self::Vbd | Self::Vbg | Self::Vbn | Self::Vbp | Self::Vbz | Self::Md => {
                "VERB"
            }
            Self::Jj | Self::Jjr | Self::Jjs => "ADJ",
            Self::Rb | Self::Rbr | Self::Rbs | Self::Wrb => "ADV",
            Self::Prp | Self::PrpS | Self::Wp | Self::WpS | Self::Ex => "PRON",
            Self::Dt | Self::Wdt | Self::Pdt => "DET",
            Self::In => "ADP",
            Self::Cc => "CONJ",
            Self::Rp | Self::To => "PART",
            Self::Cd => "NUM",
            Self::Uh => "INTJ",
            Self::Fw | Self::Sym => "X",
        }
    }

    pub const fn is_verb(self) -> bool {
        matches!(
            self,
            Self::Vb | Self::Vbd | Self::Vbg | Self::Vbn | Self::Vbp | Self::Vbz | Self::Md
        )
    }

    pub const fn is_finite_verb(self) -> bool {
        matches!(self, Self::Vbd | Self::Vbp | Self::Vbz | Self::Md)
    }

    pub const fn is_noun(self) -> bool {
        matches!(self, Self::Nn | Self::Nns | Self::Nnp | Self::Nnps)
    }

    pub const fn is_adj(self) -> bool {
        matches!(self, Self::Jj | Self::Jjr | Self::Jjs)
    }

    pub const fn is_adv(self) -> bool {
        matches!(self, Self::Rb | Self::Rbr | Self::Rbs | Self::Wrb)
    }
}

/// Compact POS distribution parsed from `entries.pos_dist` (e.g., `"v:75/n:25"`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PosPrior {
    pub verb: f32,
    pub noun: f32,
    pub adj: f32,
    pub adv: f32,
    pub pron: f32,
    pub adp: f32,
    pub conj: f32,
    pub det: f32,
    pub num: f32,
    pub intj: f32,
}

impl PosPrior {
    pub fn parse_pos_dist(pos_dist: Option<&str>) -> Self {
        let mut prior = Self::default();
        let Some(raw) = pos_dist else {
            return prior;
        };
        for seg in raw.split('/') {
            let Some((k, v)) = seg.split_once(':') else {
                continue;
            };
            let w = v.trim().parse::<f32>().unwrap_or(0.0) / 100.0;
            match k.trim().to_ascii_lowercase().as_str() {
                "v" | "verb" => prior.verb += w,
                "n" | "noun" => prior.noun += w,
                "a" | "j" | "adj" => prior.adj += w,
                "r" | "adv" => prior.adv += w,
                "pron" => prior.pron += w,
                "prep" | "adp" => prior.adp += w,
                "c" | "conj" => prior.conj += w,
                "art" | "det" => prior.det += w,
                "num" => prior.num += w,
                "i" | "intj" => prior.intj += w,
                _ => {}
            }
        }
        prior
    }

    pub fn dominant_coarse(&self) -> Option<&'static str> {
        let candidates = [
            ("VERB", self.verb),
            ("NOUN", self.noun),
            ("ADJ", self.adj),
            ("ADV", self.adv),
            ("PRON", self.pron),
            ("ADP", self.adp),
            ("CONJ", self.conj),
            ("DET", self.det),
            ("NUM", self.num),
            ("INTJ", self.intj),
        ];
        candidates
            .into_iter()
            .filter(|(_, w)| *w > 0.0)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(tag, _)| tag)
    }

    pub fn is_ambiguous_nv(&self) -> bool {
        self.verb > 0.15 && self.noun > 0.15
    }
}

/// Trait decoupling the POS tagger from concrete storage so unit tests and standalone
/// Mode B analyzers work with or without a live `LexiconStore`.
pub trait PosLexiconView {
    fn pos_prior(&self, word_lower: &str) -> Option<PosPrior>;
    fn inflection_tags(&self, surface_lower: &str) -> Vec<(&'static str, &'static str)>;
    fn contraction_coarse_pos(&self, surface_lower: &str) -> Option<&'static str>;
    fn is_known_word(&self, word_lower: &str) -> bool;
    fn is_separable_phrasal_pair(&self, head_lower: &str, particle_lower: &str) -> bool;
}

/// Empty lexicon view used when running the tagger standalone without `lexicon.db`.
#[derive(Debug, Default, Clone, Copy)]
pub struct EmptyLexiconView;

impl PosLexiconView for EmptyLexiconView {
    fn pos_prior(&self, _word_lower: &str) -> Option<PosPrior> {
        None
    }
    fn inflection_tags(&self, _surface_lower: &str) -> Vec<(&'static str, &'static str)> {
        Vec::new()
    }
    fn contraction_coarse_pos(&self, _surface_lower: &str) -> Option<&'static str> {
        None
    }
    fn is_known_word(&self, _word_lower: &str) -> bool {
        false
    }
    fn is_separable_phrasal_pair(&self, _head_lower: &str, _particle_lower: &str) -> bool {
        false
    }
}

/// Output of contextual POS tagging + morphology resolution per token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedToken {
    pub token: TokenSpan,
    pub ptb_tag: PtbTag,
    pub coarse_pos: &'static str,
}

/// Pure-Rust Averaged Perceptron model over Penn Treebank tags (`nlp-and-translation.md` §2.2 &
/// `crate-contracts.md` §3.2).
#[derive(Debug, Clone)]
pub struct AveragedPerceptron {
    weights: HashMap<String, [f32; PtbTag::COUNT]>,
    totals: HashMap<String, [f32; PtbTag::COUNT]>,
    timestamps: HashMap<String, [u32; PtbTag::COUNT]>,
    updates: u32,
}

impl Default for AveragedPerceptron {
    fn default() -> Self {
        Self::new()
    }
}

impl AveragedPerceptron {
    pub fn new() -> Self {
        Self {
            weights: HashMap::new(),
            totals: HashMap::new(),
            timestamps: HashMap::new(),
            updates: 0,
        }
    }

    pub fn score(&self, features: &[String]) -> [f32; PtbTag::COUNT] {
        let mut scores = [0.0_f32; PtbTag::COUNT];
        for feat in features {
            if let Some(w_arr) = self.weights.get(feat) {
                for (i, w) in w_arr.iter().enumerate() {
                    scores[i] += *w;
                }
            }
        }
        scores
    }

    pub fn predict(&self, features: &[String]) -> PtbTag {
        let scores = self.score(features);
        let mut best_idx = 0usize;
        let mut best_score = f32::NEG_INFINITY;
        for (idx, &val) in scores.iter().enumerate() {
            if val > best_score {
                best_score = val;
                best_idx = idx;
            }
        }
        PtbTag::ALL[best_idx]
    }

    pub fn update(&mut self, truth: PtbTag, guess: PtbTag, features: &[String]) {
        self.updates += 1;
        if truth == guess {
            return;
        }
        let t_idx = truth as usize;
        let g_idx = guess as usize;
        for feat in features {
            let w_arr = self
                .weights
                .entry(feat.clone())
                .or_insert([0.0; PtbTag::COUNT]);
            let tot_arr = self
                .totals
                .entry(feat.clone())
                .or_insert([0.0; PtbTag::COUNT]);
            let ts_arr = self
                .timestamps
                .entry(feat.clone())
                .or_insert([0; PtbTag::COUNT]);

            for &cls_idx in &[t_idx, g_idx] {
                let elapsed = self.updates - ts_arr[cls_idx];
                tot_arr[cls_idx] += (elapsed as f32) * w_arr[cls_idx];
                ts_arr[cls_idx] = self.updates;
            }
            w_arr[t_idx] += 1.0;
            w_arr[g_idx] -= 1.0;
        }
    }

    pub fn average_weights(&mut self) {
        let total_updates = self.updates.max(1) as f32;
        for (feat, w_arr) in &mut self.weights {
            let tot_arr = self.totals.get(feat);
            let ts_arr = self.timestamps.get(feat);
            for (idx, w) in w_arr.iter_mut().enumerate() {
                let total = tot_arr.map_or(0.0, |t| t[idx]);
                let ts = ts_arr.map_or(0, |t| t[idx]);
                let elapsed = self.updates.saturating_sub(ts) as f32;
                let final_tot = total + elapsed * (*w);
                *w = final_tot / total_updates;
            }
        }
        self.totals.clear();
        self.timestamps.clear();
    }

    pub fn add_bias(&mut self, feat: &str, tag: PtbTag, weight: f32) {
        let entry = self
            .weights
            .entry(feat.to_string())
            .or_insert([0.0; PtbTag::COUNT]);
        entry[tag as usize] += weight;
    }

    pub fn feature_count(&self) -> usize {
        self.weights.len()
    }
}

/// Pure-Rust contextual POS tagger combining closed-class rules, lexicon priors
/// (`entries.pos_dist` & `inflections.coarse_pos`), and an Averaged Perceptron sequence model.
#[derive(Debug, Clone)]
pub struct PosTagger {
    model: Arc<AveragedPerceptron>,
}

impl Default for PosTagger {
    fn default() -> Self {
        Self::new()
    }
}

impl PosTagger {
    pub fn new() -> Self {
        Self {
            model: Arc::clone(calibrated_perceptron()),
        }
    }

    pub fn with_model(model: Arc<AveragedPerceptron>) -> Self {
        Self { model }
    }

    /// Contextually tags every token in `tokens` using `lexicon` priors + Averaged Perceptron.
    pub fn tag_tokens(
        &self,
        tokens: &[TokenSpan],
        lexicon: &dyn PosLexiconView,
    ) -> Vec<TaggedToken> {
        let mut out = Vec::with_capacity(tokens.len());
        let mut prev_tag = "START";
        let mut prev2_tag = "START";

        for i in 0..tokens.len() {
            let tok = &tokens[i];
            let ptb_tag = if let Some(fixed) = closed_class_tag(tokens, i, prev_tag) {
                fixed
            } else {
                let feats = extract_features(tokens, i, prev_tag, prev2_tag, lexicon);
                self.model.predict(&feats)
            };

            prev2_tag = prev_tag;
            prev_tag = ptb_tag.as_str();
            out.push(TaggedToken {
                token: tok.clone(),
                ptb_tag,
                coarse_pos: ptb_tag.coarse_pos(),
            });
        }

        post_disambiguate_sequence(&mut out, lexicon);
        out
    }
}

fn post_disambiguate_sequence(tagged: &mut [TaggedToken], lexicon: &dyn PosLexiconView) {
    let n = tagged.len();
    for i in 0..n {
        let lower = tagged[i].token.clean_lower.as_str();
        let prev_tag = if i > 0 {
            Some(tagged[i - 1].ptb_tag)
        } else {
            None
        };
        let next_tag = if i + 1 < n {
            Some(tagged[i + 1].ptb_tag)
        } else {
            None
        };
        let next_lower = if i + 1 < n {
            Some(tagged[i + 1].token.clean_lower.as_str())
        } else {
            None
        };

        // `ward` followed by particle (`off`, etc.) or separable object + particle -> VERB.
        if !tagged[i].ptb_tag.is_verb() {
            let mut has_particle = false;
            let limit = (i + 4).min(n - 1);
            for tok_j in tagged.iter().take(limit + 1).skip(i + 1) {
                if tok_j.token.preceded_by_sentence_break || tok_j.token.preceded_by_comma {
                    break;
                }
                let cand_p = tok_j.token.clean_lower.as_str();
                if lexicon.is_separable_phrasal_pair(lower, cand_p)
                    || is_common_phrasal_pair(lower, cand_p)
                {
                    has_particle = true;
                    break;
                }
            }
            if has_particle && !matches!(prev_tag, Some(PtbTag::Dt | PtbTag::PrpS | PtbTag::Jj)) {
                tagged[i].ptb_tag = infer_verb_subtag(lower, prev_tag);
                tagged[i].coarse_pos = tagged[i].ptb_tag.coarse_pos();
            }
        }

        // Particle tagging: `off`, `aside`, `out`, `down`, `up`, `back`, `away`, `forth` after verb.
        if is_particle_word(lower) {
            let preceded_by_verb = (i > 0 && tagged[i - 1].ptb_tag.is_verb())
                || (1..=4).any(|d| {
                    i >= d
                        && !tagged[i - d + 1].token.preceded_by_comma
                        && tagged[i - d].ptb_tag.is_verb()
                        && (lexicon
                            .is_separable_phrasal_pair(&tagged[i - d].token.clean_lower, lower)
                            || is_common_phrasal_pair(&tagged[i - d].token.clean_lower, lower))
                });
            if preceded_by_verb {
                tagged[i].ptb_tag = PtbTag::Rp;
                tagged[i].coarse_pos = "PART";
            }
        }

        // `have/had/has/'ve` + `VBD`/`JJ`/`NN` ending in `-ed` or irregulars (`slain`, `wrought`, `beset`, `read`, `heeded`, `Had he not forfeited`) -> `VBN`.
        if matches!(tagged[i].ptb_tag, PtbTag::Vbd | PtbTag::Jj | PtbTag::Nn) {
            let after_have_or_be = (1..=3).any(|d| {
                i >= d
                    && !tagged[i - d + 1..=i]
                        .iter()
                        .any(|t| t.token.preceded_by_comma || t.token.preceded_by_clause_break)
                    && matches!(
                        tagged[i - d].token.clean_lower.as_str(),
                        "have"
                            | "has"
                            | "had"
                            | "hath"
                            | "hast"
                            | "is"
                            | "are"
                            | "was"
                            | "were"
                            | "be"
                            | "been"
                            | "art"
                            | "wert"
                            | "you've"
                            | "i've"
                            | "we've"
                            | "they've"
                            | "haven't"
                            | "hasn't"
                            | "hadn't"
                            | "aren't"
                            | "isn't"
                            | "wasn't"
                            | "weren't"
                            | "they're"
                            | "we're"
                            | "you're"
                    )
            });
            let is_ed_or_past_verb = lower.ends_with("ed")
                || tagged[i].ptb_tag == PtbTag::Vbd
                || lexicon
                    .inflection_tags(lower)
                    .iter()
                    .any(|(_, m)| *m == "VBN");
            if after_have_or_be && is_ed_or_past_verb {
                tagged[i].ptb_tag = PtbTag::Vbn;
                tagged[i].coarse_pos = "VERB";
            }
        }

        // `creeping` in `the creeping blight` (DT + VBG + NN) -> JJ.
        if tagged[i].ptb_tag == PtbTag::Vbg
            && matches!(prev_tag, Some(PtbTag::Dt | PtbTag::PrpS | PtbTag::Jj))
            && matches!(next_tag, Some(PtbTag::Nn | PtbTag::Nns | PtbTag::Nnp))
        {
            tagged[i].ptb_tag = PtbTag::Jj;
            tagged[i].coarse_pos = "ADJ";
        }

        // `cast` after `sprawling` / `a` and before `of` / `iron` -> NN or JJ.
        if lower == "cast" {
            if matches!(prev_tag, Some(PtbTag::Dt | PtbTag::Jj | PtbTag::PrpS))
                && matches!(next_lower, Some("of"))
            {
                tagged[i].ptb_tag = PtbTag::Nn;
                tagged[i].coarse_pos = "NOUN";
            } else if matches!(prev_tag, Some(PtbTag::Dt))
                && matches!(next_tag, Some(PtbTag::Nn | PtbTag::Nns))
                && !matches!(next_lower, Some("a" | "the" | "spell" | "magic"))
            {
                tagged[i].ptb_tag = PtbTag::Jj;
                tagged[i].coarse_pos = "ADJ";
            }
        }

        // `wrought` in `a wrought iron gate` (DT + wrought + NN) vs `hath wrought` / `they wrought`.
        if lower == "wrought"
            && matches!(prev_tag, Some(PtbTag::Dt | PtbTag::Rb))
            && matches!(next_tag, Some(PtbTag::Nn | PtbTag::Nns))
        {
            tagged[i].ptb_tag = PtbTag::Jj;
            tagged[i].coarse_pos = "ADJ";
        }

        // Ambiguous noun/verb homograph inside a determiner NP (`DT/PRP$ [+ JJ] + X` not taking an object)
        // or non-past bare verb (`lead`, `bow`, `tear`, `wind`, `use`, ...) after singular `NN`/`JJ`.
        let is_nv_homograph = lexicon
            .pos_prior(lower)
            .is_some_and(|p| p.is_ambiguous_nv())
            || matches!(
                lower,
                "bow"
                    | "lead"
                    | "tear"
                    | "wind"
                    | "wound"
                    | "cast"
                    | "use"
                    | "record"
                    | "rebel"
                    | "suspect"
                    | "present"
                    | "ward"
            );
        let prev2_tag = if i >= 2 {
            Some(tagged[i - 2].ptb_tag)
        } else {
            None
        };
        let earlier_verb_in_clause = i >= 3
            && tagged[..i - 2]
                .iter()
                .rev()
                .take_while(|t| {
                    !t.token.has_clause_ending_punct()
                        && !matches!(
                            t.ptb_tag,
                            PtbTag::Cc | PtbTag::In | PtbTag::Wdt | PtbTag::Wp | PtbTag::Wrb
                        )
                })
                .any(|t| t.ptb_tag.is_verb());
        let inside_det_np = matches!(prev_tag, Some(PtbTag::Dt | PtbTag::PrpS))
            || (matches!(prev_tag, Some(PtbTag::Jj))
                && matches!(prev2_tag, Some(PtbTag::Dt | PtbTag::PrpS)))
            || (matches!(prev_tag, Some(PtbTag::Nn))
                && matches!(prev2_tag, Some(PtbTag::Dt | PtbTag::PrpS))
                && (earlier_verb_in_clause
                    || matches!(
                        next_tag,
                        None | Some(
                            PtbTag::Rb
                                | PtbTag::Vbd
                                | PtbTag::Vbz
                                | PtbTag::Md
                                | PtbTag::In
                                | PtbTag::Cc
                        )
                    )));
        let has_past_form = lexicon
            .inflection_tags(lower)
            .iter()
            .any(|(_, m)| matches!(*m, "VBD" | "VBN"));
        if is_nv_homograph
            && tagged[i].ptb_tag.is_verb()
            && ((inside_det_np
                && !matches!(
                    next_tag,
                    Some(PtbTag::Dt | PtbTag::Prp | PtbTag::PrpS | PtbTag::Rp)
                )
                && !matches!(
                    next_lower,
                    Some("off" | "out" | "up" | "down" | "aside" | "away")
                ))
                || (!has_past_form
                    && !matches!(
                        tagged[i].ptb_tag,
                        PtbTag::Vbd | PtbTag::Vbn | PtbTag::Vbg | PtbTag::Vbz
                    )
                    && matches!(prev_tag, Some(PtbTag::Nn | PtbTag::Nnp | PtbTag::Jj))
                    && matches!(next_tag, Some(PtbTag::Nn | PtbTag::Nns | PtbTag::In))))
        {
            tagged[i].ptb_tag = PtbTag::Nn;
            tagged[i].coarse_pos = "NOUN";
        }

        // `read` disambiguation for heteronym IPA (`/riːd/` vs `/red/`).
        if lower == "read" {
            let has_have_or_be_aux = (1..=2).any(|d| {
                i >= d
                    && matches!(
                        tagged[i - d].token.clean_lower.as_str(),
                        "have"
                            | "has"
                            | "had"
                            | "hath"
                            | "hast"
                            | "was"
                            | "were"
                            | "is"
                            | "are"
                            | "been"
                    )
            });
            let has_past_time_cue = tagged.iter().any(|t| {
                matches!(
                    t.token.clean_lower.as_str(),
                    "yesterday" | "ago" | "previously" | "earlier" | "last"
                )
            });
            let has_habitual_present_cue = tagged.iter().any(|t| {
                matches!(
                    t.token.clean_lower.as_str(),
                    "always" | "often" | "usually" | "daily" | "every" | "never" | "seldom" | "now"
                )
            });
            let has_modal_or_to = i > 0 && matches!(tagged[i - 1].ptb_tag, PtbTag::Md | PtbTag::To);
            if has_have_or_be_aux {
                tagged[i].ptb_tag = PtbTag::Vbn;
                tagged[i].coarse_pos = "VERB";
            } else if has_modal_or_to || i == 0 {
                tagged[i].ptb_tag = PtbTag::Vb;
                tagged[i].coarse_pos = "VERB";
            } else if has_past_time_cue {
                tagged[i].ptb_tag = PtbTag::Vbd;
                tagged[i].coarse_pos = "VERB";
            } else if has_habitual_present_cue
                || (matches!(tagged[i].ptb_tag, PtbTag::Vbd | PtbTag::Vbn)
                    && !tagged
                        .iter()
                        .enumerate()
                        .any(|(j, t)| j != i && t.ptb_tag == PtbTag::Vbd))
            {
                tagged[i].ptb_tag = PtbTag::Vbp;
                tagged[i].coarse_pos = "VERB";
            }
        }

        // Imperative clause opener after comma/conjunction when word has verb capability
        // (e.g. "heed my warning", "ward off", "seek", "draw aggro").
        if (i == 0
            || tagged[i].token.preceded_by_comma
            || tagged[i].token.preceded_by_clause_break
            || matches!(prev_tag, Some(PtbTag::Cc)))
            && !tagged[i].ptb_tag.is_verb()
            && !matches!(
                tagged[i].ptb_tag,
                PtbTag::Dt
                    | PtbTag::Prp
                    | PtbTag::PrpS
                    | PtbTag::In
                    | PtbTag::Md
                    | PtbTag::Wrb
                    | PtbTag::Wdt
                    | PtbTag::Wp
                    | PtbTag::Rb
                    | PtbTag::Uh
            )
        {
            let prior = lexicon.pos_prior(lower).unwrap_or_default();
            let can_be_imperative_verb = prior.verb > 0.25
                || matches!(
                    lower,
                    "heed"
                        | "ward"
                        | "seek"
                        | "draw"
                        | "parry"
                        | "cast"
                        | "lead"
                        | "bow"
                        | "tear"
                        | "wind"
                        | "keep"
                        | "hold"
                        | "fend"
                        | "fight"
                        | "strike"
                        | "stand"
                        | "yield"
                        | "use"
                        | "stay"
                        | "watch"
                        | "guard"
                );
            let followed_by_obj = matches!(
                next_tag,
                Some(
                    PtbTag::Dt
                        | PtbTag::Prp
                        | PtbTag::PrpS
                        | PtbTag::Rp
                        | PtbTag::Nn
                        | PtbTag::Nns
                        | PtbTag::Nnp
                )
            ) && !matches!(
                next_lower,
                Some("of" | "in" | "on" | "is" | "was" | "are" | "were" | "grants")
            );
            if can_be_imperative_verb
                && followed_by_obj
                && (!tagged[i].token.is_capitalized
                    || i == 0
                    || tagged[i].token.preceded_by_sentence_break)
            {
                tagged[i].ptb_tag = PtbTag::Vb;
                tagged[i].coarse_pos = "VERB";
            }
        }
    }
}

fn infer_verb_subtag(lower: &str, prev_tag: Option<PtbTag>) -> PtbTag {
    if matches!(prev_tag, Some(PtbTag::Md | PtbTag::To | PtbTag::Cc)) {
        PtbTag::Vb
    } else if lower.ends_with("ing") {
        PtbTag::Vbg
    } else if lower.ends_with("ed") {
        PtbTag::Vbd
    } else if lower.ends_with('s') && !lower.ends_with("ss") {
        PtbTag::Vbz
    } else {
        PtbTag::Vb
    }
}

fn is_particle_word(w: &str) -> bool {
    matches!(
        w,
        "off"
            | "out"
            | "up"
            | "down"
            | "away"
            | "back"
            | "aside"
            | "forth"
            | "apart"
            | "along"
            | "together"
            | "around"
            | "about"
    )
}

fn is_common_phrasal_pair(head: &str, particle: &str) -> bool {
    matches!(
        (head, particle),
        ("ward" | "warded" | "wards" | "warding", "off")
            | ("fend" | "fended" | "fends" | "fending", "off")
            | ("stave" | "staved" | "staves", "off")
            | ("hold" | "held" | "holds", "off")
            | ("fight" | "fought" | "fights", "off")
            | ("cast" | "casts" | "casting", "aside" | "out" | "down")
            | ("call" | "called" | "calls", "forth")
            | ("seek" | "sought" | "seeks", "out")
            | ("draw" | "drew" | "drawn" | "draws", "out" | "off")
            | ("cut" | "cuts", "down")
            | ("strike" | "struck" | "strikes", "down")
            | ("bring" | "brought" | "brings", "down")
            | ("wipe" | "wiped" | "wipes", "out")
            | ("take" | "took" | "taken" | "takes", "out")
            | ("pick" | "picked" | "picks", "off")
            | ("hunt" | "hunted" | "hunts", "down")
            | ("track" | "tracked" | "tracks", "down")
            | ("wear" | "wore" | "worn" | "wears", "down")
            | ("beat" | "beaten" | "beats", "back")
            | ("push" | "pushed" | "pushes", "back")
            | ("flush" | "flushed" | "flushes", "out")
    )
}

fn closed_class_tag(tokens: &[TokenSpan], idx: usize, prev_tag: &str) -> Option<PtbTag> {
    let tok = &tokens[idx];
    let w = tok.clean_lower.as_str();
    let next_w = tokens.get(idx + 1).map(|t| t.clean_lower.as_str());

    if tok.has_digit && !tok.clean.chars().any(|c| c.is_alphabetic()) {
        return Some(PtbTag::Cd);
    }

    match w {
        "the" | "a" | "an" | "these" | "those" | "every" | "each" | "another" | "either"
        | "neither" => {
            if w == "neither" && tok.preceded_by_sentence_break {
                return Some(PtbTag::Cc);
            }
            Some(PtbTag::Dt)
        }
        "my" | "your" | "our" | "their" | "thy" | "thine" | "its" => Some(PtbTag::PrpS),
        "his" => {
            if matches!(next_w, Some("is" | "was" | "are" | "were" | "will" | "has")) {
                Some(PtbTag::Prp)
            } else {
                Some(PtbTag::PrpS)
            }
        }
        "i" | "me" | "you" | "he" | "him" | "she" | "it" | "we" | "us" | "they" | "them"
        | "thou" | "thee" | "ye" | "myself" | "yourself" | "himself" | "herself" | "itself"
        | "ourselves" | "themselves" | "'em" => Some(PtbTag::Prp),
        "who" | "whom" | "whoever" | "whomever" => Some(PtbTag::Wp),
        "whose" => Some(PtbTag::WpS),
        "which" | "whatever" | "whichever" => Some(PtbTag::Wdt),
        "where" | "when" | "why" | "how" | "whenever" | "wherever" | "wherein" | "whereby"
        | "whereof" => Some(PtbTag::Wrb),
        "and" | "but" | "or" | "nor" | "yet" => Some(PtbTag::Cc),
        "can" | "could" | "may" | "might" | "must" | "shall" | "should" | "will" | "would"
        | "shalt" | "wilt" | "shouldst" | "wouldst" | "canst" | "couldst" | "mayst" | "mightst" => {
            Some(PtbTag::Md)
        }
        "to" => Some(PtbTag::To),
        "of" | "from" | "with" | "by" | "into" | "onto" | "upon" | "against" | "without"
        | "within" | "among" | "between" | "during" | "amid" | "amidst" | "betwixt" | "if"
        | "unless" | "although" | "though" | "albeit" | "because" | "whereas" | "while"
        | "whilst" | "ere" | "lest" | "whether" => Some(PtbTag::In),
        "not" | "never" | "seldom" | "rarely" | "scarcely" | "hardly" | "barely" | "nowhere"
        | "merely" | "almost" | "always" | "often" => Some(PtbTag::Rb),
        "am" => Some(PtbTag::Vbp),
        "is" | "hath" | "doth" | "has" | "does" => Some(PtbTag::Vbz),
        "are" | "art" | "hast" | "dost" => Some(PtbTag::Vbp),
        "was" | "were" | "wast" | "wert" | "hadst" | "didst" | "did" => Some(PtbTag::Vbd),
        "been" => Some(PtbTag::Vbn),
        "being" | "having" | "doing" => Some(PtbTag::Vbg),
        "be" => Some(PtbTag::Vb),
        "have" | "do" => {
            if matches!(prev_tag, "MD" | "TO") || tok.preceded_by_sentence_break {
                Some(PtbTag::Vb)
            } else {
                Some(PtbTag::Vbp)
            }
        }
        "had" => {
            if matches!(prev_tag, "MD" | "TO") {
                Some(PtbTag::Vb)
            } else {
                Some(PtbTag::Vbd)
            }
        }
        "you've" | "we've" | "they've" | "i've" | "they're" | "we're" | "you're" | "i'm"
        | "don't" | "aren't" | "weren't" | "haven't" | "hasn't" | "hadn't" | "won't"
        | "wouldn't" | "can't" | "couldn't" | "shouldn't" | "didn't" | "doesn't" | "isn't"
        | "wasn't" | "ain't" => Some(PtbTag::Vbp),
        "he's" | "she's" | "it's" | "'tis" | "'twas" | "'twere" | "that's" => Some(PtbTag::Vbz),
        "you'll" | "i'll" | "he'll" | "she'll" | "we'll" | "they'll" | "it'll" | "'twill"
        | "you'd" | "i'd" | "he'd" | "she'd" | "we'd" | "they'd" | "'twould" => Some(PtbTag::Md),
        _ => None,
    }
}

fn suffix_3(w: &str) -> &str {
    let char_count = w.chars().count();
    if char_count <= 3 {
        w
    } else {
        let start = w.char_indices().nth(char_count - 3).map_or(0, |(b, _)| b);
        &w[start..]
    }
}

fn suffix_2(w: &str) -> &str {
    let char_count = w.chars().count();
    if char_count <= 2 {
        w
    } else {
        let start = w.char_indices().nth(char_count - 2).map_or(0, |(b, _)| b);
        &w[start..]
    }
}

/// Extracts Averaged Perceptron context + lexicon + Penn Treebank suffix features for `tokens[idx]`.
pub fn extract_features(
    tokens: &[TokenSpan],
    idx: usize,
    prev_tag: &str,
    prev2_tag: &str,
    lexicon: &dyn PosLexiconView,
) -> Vec<String> {
    let tok = &tokens[idx];
    let w = tok.base_lower();
    let raw_lower = tok.clean_lower.as_str();
    let prev_w = if idx > 0 {
        tokens[idx - 1].base_lower()
    } else {
        "START"
    };
    let next_w = tokens.get(idx + 1).map_or("END", |t| t.base_lower());
    let prev2_w = if idx > 1 {
        tokens[idx - 2].base_lower()
    } else {
        "START2"
    };
    let next2_w = tokens.get(idx + 2).map_or("END2", |t| t.base_lower());

    let mut feats = Vec::with_capacity(28);
    feats.push("bias".to_string());
    feats.push(format!("w={raw_lower}"));
    if w != raw_lower {
        feats.push(format!("base={w}"));
    }
    feats.push(format!("suf3={}", suffix_3(w)));
    feats.push(format!("suf2={}", suffix_2(w)));
    if !tok.has_digit
        && w.len() > 3
        && w.ends_with('s')
        && !w.ends_with("ss")
        && !w.ends_with("us")
        && !w.ends_with("is")
    {
        feats.push("ends_with_s".to_string());
    }
    if let Some(first) = w.chars().next() {
        feats.push(format!("pref1={first}"));
    }
    feats.push(format!("t-1={prev_tag}"));
    feats.push(format!("t-2={prev2_tag}"));
    feats.push(format!("t-2_t-1={prev2_tag}_{prev_tag}"));
    feats.push(format!("t-1_w={prev_tag}_{w}"));
    feats.push(format!("w-1={prev_w}"));
    feats.push(format!("w+1={next_w}"));
    feats.push(format!("w-2={prev2_w}"));
    feats.push(format!("w+2={next2_w}"));
    feats.push(format!("suf3+1={}", suffix_3(next_w)));
    feats.push(format!("suf3-1={}", suffix_3(prev_w)));

    if tok.is_capitalized {
        feats.push("cap".to_string());
        if !tok.preceded_by_sentence_break {
            feats.push("mid_cap".to_string());
        }
    }
    if tok.is_all_caps {
        feats.push("all_caps".to_string());
    }
    if tok.possessive_stem.is_some() {
        feats.push("possessive_s".to_string());
    }
    if tok.has_hyphen {
        feats.push("has_hyphen".to_string());
    }
    if tok.has_digit {
        feats.push("has_digit".to_string());
    }
    if tok.preceded_by_comma || tok.preceded_by_clause_break {
        feats.push("after_clause_punct".to_string());
    }
    if tok.preceded_by_sentence_break {
        feats.push("sent_start".to_string());
    }

    // Lexicon-informed features (from lexicon.db `entries.pos_dist`, `inflections`, `known_words`).
    let known = lexicon.is_known_word(w) || lexicon.is_known_word(raw_lower);
    if known {
        feats.push("lex_known".to_string());
    } else {
        feats.push("lex_oov".to_string());
        if tok.is_capitalized && !tok.preceded_by_sentence_break {
            feats.push("oov_mid_cap".to_string());
        }
    }

    if let Some(prior) = lexicon
        .pos_prior(w)
        .or_else(|| lexicon.pos_prior(raw_lower))
    {
        if let Some(dom) = prior.dominant_coarse() {
            feats.push(format!("lex_dom={dom}"));
        }
        if prior.verb >= 0.25 {
            feats.push("lex_can_verb".to_string());
        }
        if prior.noun >= 0.25 {
            feats.push("lex_can_noun".to_string());
        }
        if prior.adj >= 0.25 {
            feats.push("lex_can_adj".to_string());
        }
        if prior.adv >= 0.25 {
            feats.push("lex_can_adv".to_string());
        }
    }

    for (cpos, mtag) in lexicon.inflection_tags(raw_lower) {
        feats.push(format!("infl_cpos={cpos}"));
        feats.push(format!("infl_mtag={mtag}"));
    }

    if let Some(cpos) = lexicon.contraction_coarse_pos(raw_lower) {
        feats.push(format!("contr_cpos={cpos}"));
    }

    if lexicon.is_separable_phrasal_pair(w, next_w) || is_common_phrasal_pair(w, next_w) {
        feats.push("next_is_particle".to_string());
    }

    feats
}

fn calibrated_perceptron() -> &'static Arc<AveragedPerceptron> {
    static MODEL: OnceLock<Arc<AveragedPerceptron>> = OnceLock::new();
    MODEL.get_or_init(|| {
        let mut ap = build_base_ptb_perceptron();
        let corpus = gold_training_corpus();
        let lex = StaticCalibrationLexicon;
        for _epoch in 0..8 {
            for sent in &corpus {
                let text = sent.iter().map(|(w, _)| *w).collect::<Vec<_>>().join(" ");
                let tokens = crate::normalize::tokenize_with_spans(&text);
                if tokens.len() != sent.len() {
                    continue;
                }
                let mut prev = "START";
                let mut prev2 = "START";
                for (idx, (_, gold)) in sent.iter().enumerate() {
                    if let Some(fixed) = closed_class_tag(&tokens, idx, prev) {
                        prev2 = prev;
                        prev = fixed.as_str();
                        continue;
                    }
                    let feats = extract_features(&tokens, idx, prev, prev2, &lex);
                    let guess = ap.predict(&feats);
                    if guess != *gold {
                        ap.update(*gold, guess, &feats);
                    }
                    prev2 = prev;
                    prev = gold.as_str();
                }
            }
        }
        ap.average_weights();
        // Reinforce generalized structural priors post-averaging for unseen OOV/lexicon tokens.
        apply_structural_priors(&mut ap);
        Arc::new(ap)
    })
}

fn apply_structural_priors(ap: &mut AveragedPerceptron) {
    ap.add_bias("bias", PtbTag::Nn, 0.5);

    // Lexicon priors
    ap.add_bias("lex_dom=NOUN", PtbTag::Nn, 2.2);
    ap.add_bias("lex_dom=NOUN", PtbTag::Nns, 1.0);
    ap.add_bias("lex_dom=VERB", PtbTag::Vb, 1.8);
    ap.add_bias("lex_dom=VERB", PtbTag::Vbp, 1.4);
    ap.add_bias("lex_dom=ADJ", PtbTag::Jj, 2.4);
    ap.add_bias("lex_dom=ADV", PtbTag::Rb, 2.4);
    ap.add_bias("lex_can_verb", PtbTag::Vb, 0.8);
    ap.add_bias("lex_can_verb", PtbTag::Vbd, 0.7);
    ap.add_bias("lex_can_noun", PtbTag::Nn, 0.8);

    // Inflection table priors
    ap.add_bias("infl_mtag=VBD", PtbTag::Vbd, 3.2);
    ap.add_bias("infl_mtag=VBN", PtbTag::Vbn, 3.4);
    ap.add_bias("infl_mtag=VBG", PtbTag::Vbg, 3.2);
    ap.add_bias("infl_mtag=VBZ", PtbTag::Vbz, 3.2);
    ap.add_bias("infl_mtag=NNS", PtbTag::Nns, 3.5);
    ap.add_bias("infl_mtag=JJR", PtbTag::Jjr, 3.2);
    ap.add_bias("infl_mtag=JJS", PtbTag::Jjs, 3.2);
    ap.add_bias("infl_mtag=ARCHAIC", PtbTag::Vbp, 1.2);
    ap.add_bias("infl_cpos=VERB", PtbTag::Vbd, 0.6);
    ap.add_bias("infl_cpos=VERB", PtbTag::Vbn, 0.6);
    ap.add_bias("infl_cpos=NOUN", PtbTag::Nns, 1.2);

    // OOV proper-noun signals
    ap.add_bias("oov_mid_cap", PtbTag::Nnp, 4.8);
    ap.add_bias("possessive_s", PtbTag::Nnp, 1.6);
    ap.add_bias("possessive_s", PtbTag::Nn, 1.0);
    ap.add_bias("mid_cap", PtbTag::Nnp, 2.2);

    // Context transition weights
    ap.add_bias("t-1=MD", PtbTag::Vb, 4.0);
    ap.add_bias("t-1=TO", PtbTag::Vb, 4.0);
    ap.add_bias("t-1=DT", PtbTag::Nn, 2.8);
    ap.add_bias("t-1=DT", PtbTag::Jj, 2.2);
    ap.add_bias("t-1=DT", PtbTag::Vb, -2.5);
    ap.add_bias("t-1=DT", PtbTag::Vbd, -2.5);
    ap.add_bias("t-1=PRP$", PtbTag::Nn, 2.8);
    ap.add_bias("t-1=PRP$", PtbTag::Jj, 2.0);
    ap.add_bias("t-1=PRP$", PtbTag::Vb, -2.5);
    ap.add_bias("t-1=JJ", PtbTag::Nn, 2.6);
    ap.add_bias("t-1=JJ", PtbTag::Nns, 1.8);
    ap.add_bias("t-1=JJ", PtbTag::Vb, -2.0);
    ap.add_bias("t-1=JJ", PtbTag::Vbp, -2.0);
    ap.add_bias("t-1=JJ", PtbTag::Vbd, -2.0);
    ap.add_bias("t-1=PRP", PtbTag::Vbp, 2.2);
    ap.add_bias("t-1=PRP", PtbTag::Vbd, 2.0);
    ap.add_bias("t-1=PRP", PtbTag::Vbz, 1.4);
    ap.add_bias("t-1=VBP", PtbTag::Vbn, 1.8);
    ap.add_bias("t-1=VBZ", PtbTag::Vbn, 1.8);
    ap.add_bias("t-1=VBD", PtbTag::Vbn, 1.8);
    ap.add_bias("t-1=IN", PtbTag::Nn, 1.4);
    ap.add_bias("t-1=IN", PtbTag::Vbg, 0.8);
    ap.add_bias("next_is_particle", PtbTag::Vb, 3.6);
    ap.add_bias("next_is_particle", PtbTag::Vbd, 1.5);

    // Penn Treebank morphology suffixes
    ap.add_bias("suf3=ing", PtbTag::Vbg, 2.6);
    ap.add_bias("suf3=ing", PtbTag::Jj, 1.2);
    for suf in [
        "ion", "ent", "ess", "ity", "dom", "age", "ure", "ism", "ist",
    ] {
        ap.add_bias(&format!("suf3={suf}"), PtbTag::Nn, 2.4);
    }
    for suf in ["ous", "ive", "ful", "ble", "ary", "ory", "ic"] {
        ap.add_bias(&format!("suf3={suf}"), PtbTag::Jj, 2.2);
        ap.add_bias(&format!("suf2={suf}"), PtbTag::Jj, 1.8);
    }
    ap.add_bias("suf2=ly", PtbTag::Rb, 3.0);
    ap.add_bias("suf2=ed", PtbTag::Vbd, 2.2);
    ap.add_bias("suf2=ed", PtbTag::Vbn, 2.0);
    ap.add_bias("suf2=ed", PtbTag::Jj, 1.1);
    ap.add_bias("suf3=eth", PtbTag::Vbz, 3.2);
    ap.add_bias("suf3=est", PtbTag::Jjs, 1.6);
    ap.add_bias("suf3=ies", PtbTag::Nns, 1.8);
    ap.add_bias("suf3=ies", PtbTag::Vbz, 1.8);
    ap.add_bias("suf2=es", PtbTag::Nns, 1.4);
    ap.add_bias("suf2=es", PtbTag::Vbz, 1.4);
    ap.add_bias("ends_with_s", PtbTag::Nns, 2.2);
    ap.add_bias("ends_with_s", PtbTag::Vbz, 1.0);
}

fn build_base_ptb_perceptron() -> AveragedPerceptron {
    let mut ap = AveragedPerceptron::new();
    apply_structural_priors(&mut ap);
    ap
}

struct StaticCalibrationLexicon;

impl PosLexiconView for StaticCalibrationLexicon {
    fn pos_prior(&self, word_lower: &str) -> Option<PosPrior> {
        let pd = match word_lower {
            "cast" => "v:75/n:25",
            "ward" => "n:100",
            "slay" => "v:100",
            "wrought" => "a:100",
            "work" => "n:55/v:45",
            "beset" => "v:100",
            "heed" => "v:70/n:30",
            "warning" => "n:85/adj:15",
            "seek" => "v:100",
            "creeping" => "adj:100",
            "blight" => "n:100",
            "bow" => "n:60/v:40",
            "lead" => "v:70/n:30",
            "tear" => "v:60/n:40",
            "wind" => "n:75/v:25",
            "read" => "v:90/n:10",
            "use" => "v:65/n:35",
            "close" => "v:55/adj:45",
            "live" => "v:70/adj:30",
            "record" => "n:60/v:40",
            "present" => "n:40/adj:35/v:25",
            "rebel" => "n:55/v:45",
            "suspect" => "v:50/n:35/adj:15",
            "parry" => "v:100",
            "poise" => "n:100",
            "cooldown" => "n:100",
            "aggro" => "n:100",
            "mage" | "spell" | "key" | "shield" | "sword" | "blade" | "knight" | "beast"
            | "curse" | "threshold" | "grace" | "oath" | "vanguard" | "blow" => "n:100",
            "foul" | "ancient" | "tarnished" => "a:100",
            "heal" | "draw" | "falter" | "shed" | "equip" => "v:100",
            _ => return None,
        };
        Some(PosPrior::parse_pos_dist(Some(pd)))
    }

    fn inflection_tags(&self, surface_lower: &str) -> Vec<(&'static str, &'static str)> {
        match surface_lower {
            "slain" | "spoken" | "forfeited" => vec![("VERB", "VBN")],
            "wrought" | "beset" | "cast" | "read" | "wound" | "held" => {
                vec![("VERB", "VBD"), ("VERB", "VBN")]
            }
            "creeping" | "sprawling" => vec![("VERB", "VBG")],
            "oaths" | "ashes" | "wraiths" | "characters" => vec![("NOUN", "NNS")],
            "grants" => vec![("VERB", "VBZ")],
            _ => Vec::new(),
        }
    }

    fn contraction_coarse_pos(&self, surface_lower: &str) -> Option<&'static str> {
        match surface_lower {
            "you've" | "they're" | "aren't" | "don't" => Some("VERB"),
            _ => None,
        }
    }

    fn is_known_word(&self, word_lower: &str) -> bool {
        !matches!(word_lower, "malenia" | "elphael" | "novigrad" | "artorias")
    }

    fn is_separable_phrasal_pair(&self, head_lower: &str, particle_lower: &str) -> bool {
        is_common_phrasal_pair(head_lower, particle_lower)
    }
}

fn gold_training_corpus() -> Vec<Vec<(&'static str, PtbTag)>> {
    use PtbTag::*;
    vec![
        vec![
            ("The", Dt),
            ("mage", Nn),
            ("cast", Vbd),
            ("a", Dt),
            ("spell.", Nn),
        ],
        vec![
            ("A", Dt),
            ("cast", Jj),
            ("iron", Nn),
            ("key", Nn),
            ("lay", Vbd),
            ("here.", Rb),
        ],
        vec![
            ("A", Dt),
            ("sprawling", Jj),
            ("cast", Nn),
            ("of", In),
            ("characters", Nns),
            ("waits.", Vbz),
        ],
        vec![
            ("Should", Md),
            ("you", Prp),
            ("seek", Vb),
            ("Malenia's", Nnp),
            ("Blade,", Nnp),
            ("heed", Vb),
            ("my", PrpS),
            ("warning", Nn),
            ("and", Cc),
            ("ward", Vb),
            ("off", Rp),
            ("the", Dt),
            ("creeping", Jj),
            ("blight.", Nn),
        ],
        vec![
            ("Ward", Vb),
            ("the", Dt),
            ("foul", Jj),
            ("curse", Nn),
            ("off", Rp),
        ],
        vec![
            ("Place", Vb),
            ("a", Dt),
            ("ward", Nn),
            ("near", In),
            ("the", Dt),
            ("gate.", Nn),
        ],
        vec![
            ("The", Dt),
            ("tarnished", Jj),
            ("knight", Nn),
            ("had", Vbd),
            ("slain", Vbn),
            ("the", Dt),
            ("beast.", Nn),
        ],
        vec![
            ("The", Dt),
            ("curse", Nn),
            ("was", Vbd),
            ("wrought", Vbn),
            ("in", In),
            ("ashes.", Nns),
        ],
        vec![
            ("They", Prp),
            ("wrought", Vbd),
            ("great", Jj),
            ("havoc.", Nn),
        ],
        vec![("A", Dt), ("wrought", Jj), ("iron", Nn), ("shield", Nn)],
        vec![
            ("Beset", Vbn),
            ("by", In),
            ("wraiths,", Nns),
            ("the", Dt),
            ("knight", Nn),
            ("stood", Vbd),
            ("firm.", Jj),
        ],
        vec![
            ("Were", Vbd),
            ("it", Prp),
            ("not", Rb),
            ("for", In),
            ("your", PrpS),
            ("shield,", Nn),
            ("the", Dt),
            ("blow", Nn),
            ("would", Md),
            ("be", Vb),
            ("fatal.", Jj),
        ],
        vec![
            ("Had", Vbd),
            ("he", Prp),
            ("not", Rb),
            ("forfeited", Vbn),
            ("his", PrpS),
            ("grace,", Nn),
            ("the", Dt),
            ("oath", Nn),
            ("would", Md),
            ("have", Vb),
            ("held.", Vbn),
        ],
        vec![
            ("Seldom", Rb),
            ("have", Vbp),
            ("I", Prp),
            ("witnessed", Vbn),
            ("such", Pdt),
            ("reckless", Jj),
            ("valor.", Nn),
        ],
        vec![
            ("Draw", Vb),
            ("your", PrpS),
            ("bow", Nn),
            ("and", Cc),
            ("bow", Vb),
            ("low.", Rb),
        ],
        vec![
            ("I", Prp),
            ("will", Md),
            ("bow", Vb),
            ("before", In),
            ("the", Dt),
            ("king.", Nn),
        ],
        vec![
            ("Heavy", Jj),
            ("lead", Nn),
            ("weights", Nns),
            ("lead", Vbp),
            ("down.", Rp),
        ],
        vec![
            ("Lead", Vb),
            ("the", Dt),
            ("vanguard", Nn),
            ("into", In),
            ("battle.", Nn),
        ],
        vec![
            ("I", Prp),
            ("read", Vbd),
            ("the", Dt),
            ("ancient", Jj),
            ("tome", Nn),
            ("yesterday.", Nn),
        ],
        vec![
            ("I", Prp),
            ("always", Rb),
            ("read", Vbp),
            ("the", Dt),
            ("scroll", Nn),
            ("carefully.", Rb),
        ],
        vec![
            ("She", Prp),
            ("shed", Vbd),
            ("a", Dt),
            ("tear", Nn),
            ("and", Cc),
            ("tried", Vbd),
            ("to", To),
            ("tear", Vb),
            ("the", Dt),
            ("letter.", Nn),
        ],
        vec![
            ("A", Dt),
            ("fierce", Jj),
            ("wind", Nn),
            ("made", Vbd),
            ("me", Prp),
            ("wind", Vb),
            ("the", Dt),
            ("clock.", Nn),
        ],
        vec![
            ("Heal", Vb),
            ("the", Dt),
            ("deep", Jj),
            ("wound", Nn),
            ("they", Prp),
            ("wound", Vbd),
            ("tightly.", Rb),
        ],
        vec![
            ("Parry", Nn),
            ("grants", Vbz),
            ("heavy", Jj),
            ("Poise", Nn),
            ("Damage", Nn),
            ("on", In),
            ("cooldown.", Nn),
        ],
        vec![
            ("You", Prp),
            ("must", Md),
            ("parry", Vb),
            ("to", To),
            ("build", Vb),
            ("aggro.", Nn),
        ],
        vec![
            ("Close", Vb),
            ("the", Dt),
            ("door", Nn),
            ("at", In),
            ("close", Jj),
            ("range.", Nn),
        ],
        vec![
            ("They", Prp),
            ("live", Vbp),
            ("for", In),
            ("a", Dt),
            ("live", Jj),
            ("duel.", Nn),
        ],
        vec![
            ("Use", Vb),
            ("this", Dt),
            ("item", Nn),
            ("for", In),
            ("daily", Jj),
            ("use.", Nn),
        ],
        vec![
            ("Keep", Vb),
            ("the", Dt),
            ("record", Nn),
            ("and", Cc),
            ("record", Vb),
            ("every", Dt),
            ("match.", Nn),
        ],
        vec![
            ("A", Dt),
            ("rebel", Nn),
            ("will", Md),
            ("rebel", Vb),
            ("against", In),
            ("tyranny.", Nn),
        ],
        vec![
            ("They", Prp),
            ("suspect", Vbp),
            ("the", Dt),
            ("prime", Jj),
            ("suspect.", Nn),
        ],
        vec![
            ("A", Dt),
            ("royal", Jj),
            ("present", Nn),
            ("to", To),
            ("present", Vb),
            ("today.", Nn),
        ],
    ]
}
