use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use lexigame_types::{
    byte_range_for_char_span, slice_char_span, ChunkCategory, ClauseType, CollocationChunk,
    GrammaticalMood, GrammaticalVoice, IPlus1ItemType, IPlus1Note, LexiGameSentenceAnalysis,
    LiteralMappingItem, MainClause, MweCategory, MweMatch, RegisterTag, Result,
    SpecialConstruction, SpecialConstructionKind, SubordinateClause, SyntacticBreakdown,
    SyntacticRole, TenseAspectMood, TranslationContext, TranslatorProvider,
};

use crate::grammar::GrammarLexicon;
use crate::lexicon::LexiconStore;
use crate::normalize::tokenize_with_spans;
use crate::pos_tagger::{EmptyLexiconView, PosLexiconView, PosTagger, PtbTag, TaggedToken};
use crate::translator::realign_char_ranges;

/// Mode B deterministic Pure-Rust syntactic breakdown & offline translation analyzer
/// (`crate-contracts.md` §3.2 & `verification-and-synthesis.md` §2.4).
///
/// Works completely offline with zero external APIs or Python runtime by combining the
/// Pure-Rust Averaged-Perceptron POS tagger, `data/grammar_patterns.json` / `grammar_patterns`,
/// and `LexiconStore` morphology/MWE/gloss data.
pub struct OfflineClauseAnalyzer {
    lexicon: Option<Arc<LexiconStore>>,
    grammar: GrammarLexicon,
    tagger: PosTagger,
}

impl OfflineClauseAnalyzer {
    pub fn new(lexicon: Arc<LexiconStore>) -> Self {
        let grammar = lexicon.grammar_lexicon().clone();
        Self {
            lexicon: Some(lexicon),
            grammar,
            tagger: PosTagger::new(),
        }
    }

    /// Standalone analyzer using embedded `grammar_patterns.json` defaults without `lexicon.db`.
    pub fn standalone() -> Result<Self> {
        Ok(Self {
            lexicon: None,
            grammar: GrammarLexicon::builtin_default()?,
            tagger: PosTagger::new(),
        })
    }

    pub fn grammar(&self) -> &GrammarLexicon {
        &self.grammar
    }

    /// Deterministically parses `sentence` into a complete [`LexiGameSentenceAnalysis`].
    pub fn analyze_sentence_sync(
        &self,
        sentence: &str,
        ctx: &TranslationContext,
    ) -> LexiGameSentenceAnalysis {
        let tokens = tokenize_with_spans(sentence);
        let empty = EmptyLexiconView;
        let lex_view: &dyn PosLexiconView = match &self.lexicon {
            Some(store) => store.as_ref(),
            None => &empty,
        };
        let tagged = self.tagger.tag_tokens(&tokens, lex_view);
        let mwes = self
            .lexicon
            .as_ref()
            .map(|l| l.find_mwes(sentence))
            .unwrap_or_default();

        if tagged.is_empty() {
            return empty_analysis(sentence);
        }

        let segments = split_clause_segments(&tagged);
        let mut subordinate_clauses = Vec::<SubordinateClause>::new();
        let mut special_constructions = Vec::<SpecialConstruction>::new();
        let mut subordinate_seg_indices = HashSet::<usize>::new();

        // 1. Detect fixed frames (`were it not for`, `no sooner ... than`, `not only ... but also`, etc.).
        let fixed_chunks = self.detect_fixed_frames(sentence, &mut special_constructions);

        // 2. Detect conditional & negative inversions (`Should you seek...`, `Were it not...`, `Seldom have I...`).
        self.detect_inversions(
            sentence,
            &tagged,
            &segments,
            &mut subordinate_clauses,
            &mut special_constructions,
            &mut subordinate_seg_indices,
        );

        // 3. Detect participial leads (`Beset by wraiths, ...`, `Creeping through the mist, ...`).
        self.detect_participial_clauses(
            sentence,
            &tagged,
            &segments,
            &mut subordinate_clauses,
            &mut special_constructions,
            &mut subordinate_seg_indices,
        );

        // 4. Detect subordinators & relative clauses (`although`, `because`, `if`, `where`, `which`, `who`, `that`...).
        self.detect_subordinators_and_relatives(
            sentence,
            &tagged,
            &segments,
            &mut subordinate_clauses,
            &mut special_constructions,
            &mut subordinate_seg_indices,
        );

        // 5. Detect infinitive purpose/complement clauses (`in order to + VB`, `to + VB`).
        self.detect_infinitive_clauses(sentence, &tagged, &mut subordinate_clauses);

        // 6. Detect archaic syntax markers (`thou`, `thee`, `hast`, `hath`, `doth`, `-eth`, `-est`).
        let has_archaic = self.detect_archaic_syntax(sentence, &tagged, &mut special_constructions);

        // 7. Extract main clause skeleton (picking first non-subordinate segment, or all if none).
        let main_seg = select_main_segment(&segments, &subordinate_seg_indices);
        let main_clause =
            self.extract_main_clause(sentence, &tagged, main_seg, &mwes, &special_constructions);

        // Link `modifies` on subordinate clauses that don't yet specify one.
        for sub in &mut subordinate_clauses {
            if sub.modifies.is_none() && !main_clause.span.is_empty() {
                sub.modifies = Some(main_clause.span.clone());
            }
        }

        // 8. Analyze tense / aspect / voice / mood.
        let tense_aspect_mood = self.analyze_tense_aspect_mood(
            &tagged,
            &main_clause,
            &subordinate_clauses,
            &special_constructions,
            has_archaic,
        );

        // 9. Construct sentence pattern summary (`sentence_pattern_zh`) and offline `idiomatic_zh`.
        let sentence_pattern_zh = build_sentence_pattern_zh(
            &main_clause,
            &subordinate_clauses,
            &tense_aspect_mood,
            &special_constructions,
        );
        let literal_mapping = self.build_literal_mapping(
            sentence,
            &tagged,
            &segments,
            &mwes,
            &subordinate_seg_indices,
        );
        let collocations_and_chunks = self.build_collocations(&mwes, &fixed_chunks);
        let i_plus_1_notes = self.build_i_plus_1_notes(
            sentence,
            ctx,
            &tagged,
            &mwes,
            &special_constructions,
            has_archaic,
        );
        let idiomatic_zh = self.build_offline_idiomatic_zh(
            &tagged,
            &literal_mapping,
            &sentence_pattern_zh,
            &collocations_and_chunks,
        );

        if special_constructions.is_empty() {
            special_constructions.push(SpecialConstruction {
                kind: SpecialConstructionKind::None,
                span: String::new(),
                explanation_zh: "标准语序，无特殊倒装或省略结构。".to_string(),
            });
        }

        let mut analysis = LexiGameSentenceAnalysis {
            source_text: sentence.to_string(),
            idiomatic_zh,
            literal_mapping,
            syntactic_breakdown: SyntacticBreakdown {
                sentence_pattern_zh,
                main_clause,
                subordinate_clauses,
                tense_aspect_mood,
                special_constructions,
            },
            collocations_and_chunks,
            i_plus_1_notes,
        };
        realign_char_ranges(&mut analysis);
        analysis
    }

    fn detect_fixed_frames(
        &self,
        sentence: &str,
        specials: &mut Vec<SpecialConstruction>,
    ) -> Vec<CollocationChunk> {
        let lower = sentence.to_lowercase();
        let mut chunks = Vec::new();
        for rule in &self.grammar.conditional_and_fixed_frames {
            let matched_span = if let Some((left, right)) = rule.frame.split_once(" ... ") {
                if let Some(l_pos) = find_word_phrase(&lower, left) {
                    if let Some(r_rel) = find_word_phrase(&lower[l_pos + left.len()..], right) {
                        let end_b = l_pos + left.len() + r_rel + right.len();
                        Some(sentence[l_pos..end_b].to_string())
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                find_word_phrase(&lower, &rule.frame)
                    .map(|pos| sentence[pos..pos + rule.frame.len()].to_string())
            };

            if let Some(span) = matched_span {
                let kind = parse_special_kind(&rule.kind);
                if kind != SpecialConstructionKind::None {
                    specials.push(SpecialConstruction {
                        kind,
                        span: span.clone(),
                        explanation_zh: format!("{}（构式：{}）", rule.meaning_zh, rule.skeleton),
                    });
                }
                chunks.push(CollocationChunk {
                    chunk: span,
                    lemma_form: rule.frame.clone(),
                    category: ChunkCategory::FixedFrame,
                    meaning_zh: rule.meaning_zh.clone(),
                    usage_note_zh: format!("固定句式骨架：{}", rule.skeleton),
                });
            }
        }
        chunks
    }

    fn detect_inversions(
        &self,
        sentence: &str,
        tagged: &[TaggedToken],
        segments: &[ClauseSegment],
        subordinates: &mut Vec<SubordinateClause>,
        specials: &mut Vec<SpecialConstruction>,
        subordinate_segs: &mut HashSet<usize>,
    ) {
        let ends_with_question = sentence.trim_end().ends_with('?');

        for (seg_idx, seg) in segments.iter().enumerate() {
            if seg.start >= seg.end {
                continue;
            }
            let first = &tagged[seg.start];
            let w0 = first.token.clean_lower.as_str();

            for rule in &self.grammar.inversion_triggers {
                if rule.requires_not_question_mark.unwrap_or(false) && ends_with_question {
                    continue;
                }
                if rule.requires_sentence_or_clause_initial.unwrap_or(true) && seg_idx > 0 {
                    // Clause-initial after comma/semicolon is allowed if rule isn't strictly root-only.
                    if !first.token.preceded_by_comma
                        && !first.token.preceded_by_clause_break
                        && !first.token.preceded_by_sentence_break
                    {
                        continue;
                    }
                }

                let matched_lead_len = rule
                    .leading_tokens
                    .iter()
                    .filter_map(|lt| {
                        let parts: Vec<&str> = lt.split_whitespace().collect();
                        if seg.start + parts.len() > seg.end {
                            return None;
                        }
                        let ok = parts
                            .iter()
                            .enumerate()
                            .all(|(k, p)| tagged[seg.start + k].token.clean_lower == *p);
                        ok.then_some(parts.len())
                    })
                    .max();

                let Some(lead_len) = matched_lead_len else {
                    continue;
                };

                // Structural guard so regular `"Had a sword"` or `"Should happen"` isn't misread as inversion.
                let after_lead = seg.start + lead_len;
                let has_inverted_subject = match rule.id.as_str() {
                    "cond_inv_should" => {
                        after_lead + 1 < seg.end
                            && is_subject_token(&tagged[after_lead])
                            && has_base_or_verb_ahead(&tagged[after_lead + 1..seg.end])
                            && segments.len() > 1
                    }
                    "cond_inv_were" => {
                        after_lead < seg.end
                            && is_subject_token(&tagged[after_lead])
                            && segments.len() > 1
                    }
                    "cond_inv_had" => {
                        after_lead + 1 < seg.end
                            && is_subject_token(&tagged[after_lead])
                            && tagged[after_lead + 1..seg.end].iter().any(|t| {
                                matches!(t.ptb_tag, PtbTag::Vbn | PtbTag::Vbd)
                                    || t.token.clean_lower == "been"
                                    || t.token.clean_lower.ends_with("ed")
                            })
                            && segments.len() > 1
                    }
                    _ => {
                        // Negative/restrictive inversion requires auxiliary/modal/copula immediately after trigger!
                        after_lead + 1 < seg.end && is_auxiliary_or_copula(&tagged[after_lead])
                    }
                };

                if !has_inverted_subject {
                    continue;
                }

                let seg_span = slice_tokens_span(sentence, tagged, seg.start, seg.end);
                let trigger_end = (seg.start + lead_len + 2).min(seg.end);
                let trigger_span = slice_tokens_span(sentence, tagged, seg.start, trigger_end);

                if !specials
                    .iter()
                    .any(|s| s.kind == SpecialConstructionKind::Inversion && s.span == trigger_span)
                {
                    specials.push(SpecialConstruction {
                        kind: SpecialConstructionKind::Inversion,
                        span: trigger_span,
                        explanation_zh: rule.explanation_zh.clone(),
                    });
                }

                if let Some(ref ctype_str) = rule.clause_type {
                    let ctype = parse_clause_type(ctype_str);
                    let connector_label = format!(
                        "{} (inverted)",
                        tagged[seg.start..seg.start + lead_len]
                            .iter()
                            .map(|t| t.token.clean.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                    subordinates.push(SubordinateClause {
                        clause_type: ctype,
                        connector: Some(connector_label),
                        span: seg_span,
                        modifies: None,
                        function_zh: rule.explanation_zh.clone(),
                    });
                    subordinate_segs.insert(seg_idx);
                }
                let _ = w0;
                break;
            }
        }
    }

    fn detect_participial_clauses(
        &self,
        sentence: &str,
        tagged: &[TaggedToken],
        segments: &[ClauseSegment],
        subordinates: &mut Vec<SubordinateClause>,
        specials: &mut Vec<SpecialConstruction>,
        subordinate_segs: &mut HashSet<usize>,
    ) {
        if segments.len() < 2 {
            return;
        }
        for (seg_idx, seg) in segments.iter().enumerate() {
            if subordinate_segs.contains(&seg_idx) || seg.start >= seg.end {
                continue;
            }
            // Check fronted participial clause before comma (`Beset by wraiths, ...`, `Having slain..., ...`).
            if seg_idx + 1 >= segments.len() {
                continue;
            }
            let first = &tagged[seg.start];
            let has_having = first.token.clean_lower == "having"
                && seg.start + 1 < seg.end
                && (tagged[seg.start + 1].ptb_tag == PtbTag::Vbn
                    || tagged[seg.start + 1].token.clean_lower == "been");

            let is_vbn_lead = (first.ptb_tag == PtbTag::Vbn
                || self.lexicon.as_ref().is_some_and(|lex| {
                    lex.inflections_for(&first.token.clean_lower)
                        .iter()
                        .any(|r| r.morph_tag == "VBN")
                }))
                && seg.start + 1 < seg.end
                && !tagged[seg.start..seg.end]
                    .iter()
                    .any(|t| t.ptb_tag.is_finite_verb());

            let is_vbg_lead = first.ptb_tag == PtbTag::Vbg
                && !tagged[seg.start..seg.end]
                    .iter()
                    .any(|t| t.ptb_tag.is_finite_verb());

            if has_having || is_vbn_lead || is_vbg_lead {
                let span = slice_tokens_span(sentence, tagged, seg.start, seg.end);
                let is_passive_part = is_vbn_lead
                    || (has_having
                        && seg.start + 1 < seg.end
                        && tagged[seg.start + 1].token.clean_lower == "been");

                let fn_zh = if has_having && is_passive_part {
                    "完成被动分词短语作状语（表示已被动完成某动作后）".to_string()
                } else if has_having {
                    "完成时现在分词短语作状语（表示动作先于主句发生）".to_string()
                } else if is_passive_part {
                    "过去分词短语作被动/原因/条件状语（相当于 When/As it was ...）".to_string()
                } else {
                    "现在分词短语作伴随/方式状语".to_string()
                };

                subordinates.push(SubordinateClause {
                    clause_type: ClauseType::Participial,
                    connector: None,
                    span: span.clone(),
                    modifies: None,
                    function_zh: fn_zh,
                });
                subordinate_segs.insert(seg_idx);

                if is_passive_part {
                    specials.push(SpecialConstruction {
                        kind: SpecialConstructionKind::PassiveParticiple,
                        span,
                        explanation_zh: "过去分词短语前置表被动状态或背景原因。".to_string(),
                    });
                }
            }
        }
    }

    fn detect_subordinators_and_relatives(
        &self,
        sentence: &str,
        tagged: &[TaggedToken],
        segments: &[ClauseSegment],
        subordinates: &mut Vec<SubordinateClause>,
        specials: &mut Vec<SpecialConstruction>,
        subordinate_segs: &mut HashSet<usize>,
    ) {
        for (seg_idx, seg) in segments.iter().enumerate() {
            if subordinate_segs.contains(&seg_idx) || seg.start >= seg.end {
                continue;
            }

            // A. Segment-initial subordinator (`If ...`, `Although ...`, `Because ...`, `Ere ...`).
            let mut matched_seg_start = false;
            for rule in &self.grammar.subordinators {
                if rule.trigger == "that" {
                    continue;
                }
                let trig_parts: Vec<&str> = rule.trigger.split_whitespace().collect();
                if seg.start + trig_parts.len() >= seg.end {
                    continue;
                }
                let ok = trig_parts
                    .iter()
                    .enumerate()
                    .all(|(k, p)| tagged[seg.start + k].token.clean_lower == *p);
                if ok && has_verb_in_slice(&tagged[seg.start + trig_parts.len()..seg.end]) {
                    let span = slice_tokens_span(sentence, tagged, seg.start, seg.end);
                    subordinates.push(SubordinateClause {
                        clause_type: parse_clause_type(&rule.clause_type),
                        connector: Some(
                            tagged[seg.start..seg.start + trig_parts.len()]
                                .iter()
                                .map(|t| t.token.clean.as_str())
                                .collect::<Vec<_>>()
                                .join(" "),
                        ),
                        span,
                        modifies: None,
                        function_zh: rule.function_zh.clone(),
                    });
                    if rule.implies_mood.as_deref() == Some("subjunctive") {
                        specials.push(SpecialConstruction {
                            kind: SpecialConstructionKind::Subjunctive,
                            span: rule.trigger.clone(),
                            explanation_zh: rule.function_zh.clone(),
                        });
                    }
                    subordinate_segs.insert(seg_idx);
                    matched_seg_start = true;
                    break;
                }
            }
            if matched_seg_start {
                continue;
            }

            // B. Embedded relative / adverbial / noun clause inside a segment
            // (e.g. "the ancient threshold where oaths aren't merely spoken").
            let mut i = seg.start + 1;
            while i < seg.end {
                let w = tagged[i].token.clean_lower.as_str();

                // Check multi-word or single-word subordinators mid-segment (e.g. `until the guard turned`, `because...`).
                let mut found_embedded = false;
                for rule in &self.grammar.subordinators {
                    if rule.trigger == "that" {
                        continue;
                    }
                    let trig_parts: Vec<&str> = rule.trigger.split_whitespace().collect();
                    if i + trig_parts.len() >= seg.end {
                        continue;
                    }
                    let ok = trig_parts
                        .iter()
                        .enumerate()
                        .all(|(k, p)| tagged[i + k].token.clean_lower == *p);
                    if ok && has_verb_in_slice(&tagged[i + trig_parts.len()..seg.end]) {
                        // Distinguish `where`/`when` as relative clause if preceded immediately by a noun!
                        let preceded_by_noun = i > seg.start && tagged[i - 1].ptb_tag.is_noun();
                        if matches!(w, "where" | "when") && preceded_by_noun {
                            break;
                        }
                        let span = slice_tokens_span(sentence, tagged, i, seg.end);
                        subordinates.push(SubordinateClause {
                            clause_type: parse_clause_type(&rule.clause_type),
                            connector: Some(
                                tagged[i..i + trig_parts.len()]
                                    .iter()
                                    .map(|t| t.token.clean.as_str())
                                    .collect::<Vec<_>>()
                                    .join(" "),
                            ),
                            span,
                            modifies: None,
                            function_zh: rule.function_zh.clone(),
                        });
                        found_embedded = true;
                        break;
                    }
                }
                if found_embedded {
                    break;
                }

                // Check relative markers (`who`, `whom`, `whose`, `which`, `where`, `when`, `that`, `wherein`, `whereby`, `whereof`).
                if let Some(rel) = self
                    .grammar
                    .relative_markers
                    .iter()
                    .find(|r| r.trigger == w)
                {
                    let tail_has_verb = has_verb_in_slice(&tagged[i + 1..seg.end]);
                    let prev_is_noun = i > seg.start && tagged[i - 1].ptb_tag.is_noun();
                    let prev_is_reporting_verb = i > seg.start
                        && tagged[i - 1].ptb_tag.is_verb()
                        && matches!(
                            tagged[i - 1].token.clean_lower.as_str(),
                            "say"
                                | "said"
                                | "tell"
                                | "told"
                                | "know"
                                | "knew"
                                | "think"
                                | "thought"
                                | "believe"
                                | "warn"
                                | "warned"
                                | "swear"
                                | "swore"
                                | "promise"
                                | "promised"
                                | "notice"
                                | "noticed"
                                | "see"
                                | "saw"
                                | "hear"
                                | "heard"
                                | "fear"
                                | "prove"
                                | "ensure"
                        );

                    if tail_has_verb && w == "that" && prev_is_reporting_verb {
                        let span = slice_tokens_span(sentence, tagged, i, seg.end);
                        subordinates.push(SubordinateClause {
                            clause_type: ClauseType::Noun,
                            connector: Some(tagged[i].token.clean.clone()),
                            span,
                            modifies: Some(tagged[i - 1].token.clean.clone()),
                            function_zh: "宾语从句（作前面动词的宾语）".to_string(),
                        });
                        break;
                    } else if tail_has_verb
                        && (prev_is_noun
                            || matches!(
                                w,
                                "which"
                                    | "who"
                                    | "whom"
                                    | "whose"
                                    | "wherein"
                                    | "whereby"
                                    | "whereof"
                            ))
                    {
                        let ant_start = find_np_start(tagged, seg.start, i);
                        let antecedent = slice_tokens_span(sentence, tagged, ant_start, i);
                        let span = slice_tokens_span(sentence, tagged, i, seg.end);
                        subordinates.push(SubordinateClause {
                            clause_type: ClauseType::Relative,
                            connector: Some(tagged[i].token.clean.clone()),
                            span,
                            modifies: (!antecedent.is_empty()).then_some(antecedent),
                            function_zh: rel.function_zh.clone(),
                        });
                        break;
                    }
                }
                i += 1;
            }
        }
    }

    fn detect_infinitive_clauses(
        &self,
        sentence: &str,
        tagged: &[TaggedToken],
        subordinates: &mut Vec<SubordinateClause>,
    ) {
        for i in 1..tagged.len().saturating_sub(1) {
            let w = tagged[i].token.clean_lower.as_str();
            let next = &tagged[i + 1];
            let is_in_order_to = i + 2 < tagged.len()
                && matches!(tagged[i - 1].token.clean_lower.as_str(), "order" | "so")
                && w == "to"
                && next.ptb_tag == PtbTag::Vb;
            let is_purpose_to = w == "to"
                && next.ptb_tag == PtbTag::Vb
                && !matches!(tagged[i - 1].ptb_tag, PtbTag::Md)
                && !matches!(
                    tagged[i - 1].token.clean_lower.as_str(),
                    "want" | "need" | "try" | "tried" | "have" | "has" | "had" | "ought" | "used"
                )
                && i >= 2;

            if is_in_order_to || is_purpose_to {
                let start_idx =
                    if is_in_order_to && i >= 2 && tagged[i - 2].token.clean_lower == "in" {
                        i - 2
                    } else {
                        i
                    };
                let mut end_idx = (i + 2).min(tagged.len());
                while end_idx < tagged.len()
                    && !tagged[end_idx].token.preceded_by_comma
                    && !tagged[end_idx].token.preceded_by_clause_break
                    && !matches!(tagged[end_idx].ptb_tag, PtbTag::Cc)
                {
                    end_idx += 1;
                }
                let span = slice_tokens_span(sentence, tagged, start_idx, end_idx);
                if !subordinates.iter().any(|s| s.span.contains(&span)) {
                    subordinates.push(SubordinateClause {
                        clause_type: ClauseType::Infinitive,
                        connector: Some("to".to_string()),
                        span,
                        modifies: None,
                        function_zh: "不定式短语（常表目的“为了……”或补足语）".to_string(),
                    });
                }
            }
        }
    }

    fn detect_archaic_syntax(
        &self,
        sentence: &str,
        tagged: &[TaggedToken],
        specials: &mut Vec<SpecialConstruction>,
    ) -> bool {
        let mut archaic_hits = Vec::new();
        let arch = &self.grammar.archaic_syntax_markers;
        for t in tagged {
            let w = t.token.clean_lower.as_str();
            let is_arch_pron = arch.pronouns.iter().any(|p| p == w);
            let is_arch_aux = arch.archaic_auxiliaries.iter().any(|a| a == w);
            let is_arch_verb = (w.ends_with("eth") && w.len() > 4 && t.ptb_tag.is_verb())
                || self.lexicon.as_ref().is_some_and(|lex| {
                    lex.inflections_for(w)
                        .iter()
                        .any(|r| r.morph_tag == "ARCHAIC")
                });
            if is_arch_pron || is_arch_aux || is_arch_verb {
                archaic_hits.push(t.token.clean.clone());
            }
        }
        if !archaic_hits.is_empty() {
            let span = archaic_hits.join(" / ");
            let _ = sentence;
            specials.push(SpecialConstruction {
                kind: SpecialConstructionKind::ArchaicSyntax,
                span,
                explanation_zh: arch.explanation_zh.clone(),
            });
            return true;
        }
        false
    }

    fn extract_main_clause(
        &self,
        sentence: &str,
        tagged: &[TaggedToken],
        seg: ClauseSegment,
        mwes: &[MweMatch],
        specials: &[SpecialConstruction],
    ) -> MainClause {
        let slice = &tagged[seg.start..seg.end];
        if slice.is_empty() {
            return MainClause {
                span: sentence.to_string(),
                subject: "(unknown)".to_string(),
                verb_phrase: String::new(),
                object_or_complement: None,
            };
        }

        // Trim embedded relative/adverbial clause tail off main clause span if present.
        let mut effective_end = seg.end;
        for k in (seg.start + 1)..seg.end {
            if matches!(
                tagged[k].token.clean_lower.as_str(),
                "where" | "which" | "who" | "whom" | "whose" | "wherein" | "whereby" | "whereof"
            ) && tagged[k - 1].ptb_tag.is_noun()
            {
                effective_end = k;
                break;
            }
        }
        let main_span = slice_tokens_span(sentence, tagged, seg.start, effective_end);
        let core = &tagged[seg.start..effective_end];

        // Handle negative inversion (`Seldom have I witnessed such reckless valor`)
        let has_neg_inv = specials.iter().any(|s| {
            s.kind == SpecialConstructionKind::Inversion
                && core
                    .first()
                    .is_some_and(|f| s.span.to_lowercase().starts_with(&f.token.clean_lower))
        });

        if has_neg_inv && core.len() >= 3 && is_auxiliary_or_copula(&core[1]) {
            let subj_idx = 2;
            let subject = core[subj_idx].token.clean.clone();
            let mut vp_end = (subj_idx + 2).min(core.len());
            if vp_end < core.len() && core[vp_end].ptb_tag.is_verb() {
                vp_end += 1;
            }
            let verb_phrase = if subj_idx + 1 < vp_end {
                format!(
                    "{} {}",
                    core[1].token.clean,
                    core[subj_idx + 1..vp_end]
                        .iter()
                        .map(|t| t.token.clean.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            } else {
                core[1].token.clean.clone()
            };
            let obj = if vp_end < core.len() {
                Some(
                    core[vp_end..]
                        .iter()
                        .map(|t| t.token.clean.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            } else {
                None
            };
            return MainClause {
                span: main_span,
                subject,
                verb_phrase,
                object_or_complement: obj,
            };
        }

        // Find first verb token in `core`.
        let first_verb_rel = core.iter().position(|t| t.ptb_tag.is_verb());
        match first_verb_rel {
            Some(0) => {
                // Imperative main clause (e.g., "heed my warning and ward off the creeping blight").
                let (verb_phrase, obj) = extract_compound_imperative_parts(core, mwes);
                MainClause {
                    span: main_span,
                    subject: "(you)".to_string(),
                    verb_phrase,
                    object_or_complement: obj,
                }
            }
            Some(v_idx) => {
                // Contractions like `You've` / `They're` split subject & auxiliary cleanly.
                let first_tok_lower = core[0].token.clean_lower.as_str();
                let (subject, vp_start) = if v_idx == 0 {
                    ("(you)".to_string(), 0)
                } else {
                    (
                        core[..v_idx]
                            .iter()
                            .map(|t| t.token.clean.as_str())
                            .collect::<Vec<_>>()
                            .join(" "),
                        v_idx,
                    )
                };

                let (subject, vp_tokens_start) =
                    if let Some((s_part, _)) = split_subject_contraction(first_tok_lower) {
                        if v_idx == 1 {
                            (s_part.to_string(), 1)
                        } else {
                            (subject, vp_start)
                        }
                    } else {
                        (subject, vp_start)
                    };

                let mut vp_end = vp_tokens_start + 1;
                while vp_end < core.len()
                    && (core[vp_end].ptb_tag.is_verb()
                        || matches!(core[vp_end].ptb_tag, PtbTag::Rp | PtbTag::Rb))
                {
                    if core[vp_end].ptb_tag == PtbTag::Rb
                        && vp_end + 1 < core.len()
                        && !core[vp_end + 1].ptb_tag.is_verb()
                    {
                        break;
                    }
                    vp_end += 1;
                }
                let verb_phrase = core[vp_tokens_start..vp_end]
                    .iter()
                    .map(|t| t.token.clean.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let obj = if vp_end < core.len() {
                    Some(
                        core[vp_end..]
                            .iter()
                            .map(|t| t.token.clean.as_str())
                            .collect::<Vec<_>>()
                            .join(" "),
                    )
                } else {
                    None
                };
                MainClause {
                    span: main_span,
                    subject,
                    verb_phrase,
                    object_or_complement: obj,
                }
            }
            None => MainClause {
                span: main_span.clone(),
                subject: core[0].token.clean.clone(),
                verb_phrase: String::new(),
                object_or_complement: (core.len() > 1).then(|| {
                    core[1..]
                        .iter()
                        .map(|t| t.token.clean.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                }),
            },
        }
    }

    fn analyze_tense_aspect_mood(
        &self,
        tagged: &[TaggedToken],
        main_clause: &MainClause,
        subordinates: &[SubordinateClause],
        specials: &[SpecialConstruction],
        has_archaic: bool,
    ) -> TenseAspectMood {
        let mut has_passive = false;
        let mut has_active = false;
        let mut has_past = false;
        let mut has_future = false;
        let mut has_perfect = false;
        let mut has_progressive = false;

        let passive_aux: HashSet<&str> = self
            .grammar
            .passive_and_participial_markers
            .passive_auxiliaries
            .iter()
            .map(String::as_str)
            .collect();
        let perfect_aux: HashSet<&str> = self
            .grammar
            .passive_and_participial_markers
            .perfect_auxiliaries
            .iter()
            .map(String::as_str)
            .collect();

        for i in 0..tagged.len() {
            let t = &tagged[i];
            let w = t.token.clean_lower.as_str();
            let is_contr_be = matches!(
                w,
                "they're"
                    | "we're"
                    | "you're"
                    | "i'm"
                    | "he's"
                    | "she's"
                    | "it's"
                    | "'tis"
                    | "'twas"
                    | "aren't"
                    | "isn't"
                    | "wasn't"
                    | "weren't"
            );
            let is_contr_have = matches!(
                w,
                "you've" | "we've" | "they've" | "i've" | "haven't" | "hasn't" | "hadn't"
            );
            let is_contr_will = matches!(
                w,
                "you'll" | "i'll" | "he'll" | "she'll" | "we'll" | "they'll" | "won't"
            );

            if w == "will" || w == "shall" || w == "shalt" || w == "wilt" || is_contr_will {
                has_future = true;
            }
            if matches!(t.ptb_tag, PtbTag::Vbd)
                || matches!(
                    w,
                    "was" | "were" | "had" | "did" | "'twas" | "wast" | "wert"
                )
            {
                has_past = true;
            }

            if perfect_aux.contains(w) || is_contr_have {
                let followed_by_vbn = (1..=3).any(|d| {
                    i + d < tagged.len()
                        && (tagged[i + d].ptb_tag == PtbTag::Vbn
                            || tagged[i + d].token.clean_lower == "been")
                });
                if followed_by_vbn {
                    has_perfect = true;
                }
            }

            if passive_aux.contains(w) || is_contr_be {
                let next_non_adv =
                    ((i + 1)..(i + 4).min(tagged.len())).find(|&j| tagged[j].ptb_tag != PtbTag::Rb);
                if let Some(j) = next_non_adv {
                    if tagged[j].ptb_tag == PtbTag::Vbn {
                        has_passive = true;
                    } else if tagged[j].ptb_tag == PtbTag::Vbg {
                        has_progressive = true;
                    }
                }
            } else if t.ptb_tag.is_verb() && !matches!(t.ptb_tag, PtbTag::Md | PtbTag::Vbn) {
                has_active = true;
            }
        }

        let voice = match (has_active, has_passive) {
            (true, true) => GrammaticalVoice::Mixed,
            (false, true) => GrammaticalVoice::Passive,
            _ => GrammaticalVoice::Active,
        };

        let is_conditional = subordinates
            .iter()
            .any(|s| s.clause_type == ClauseType::Conditional)
            || specials.iter().any(|s| {
                matches!(
                    s.kind,
                    SpecialConstructionKind::Inversion | SpecialConstructionKind::Subjunctive
                )
            }) && tagged.iter().any(|t| {
                matches!(
                    t.token.clean_lower.as_str(),
                    "should" | "were" | "would" | "if"
                )
            });

        let is_subjunctive = specials
            .iter()
            .any(|s| s.kind == SpecialConstructionKind::Subjunctive);
        let is_imperative = main_clause.subject == "(you)";

        let mood = if is_subjunctive {
            GrammaticalMood::Subjunctive
        } else if is_conditional {
            GrammaticalMood::Conditional
        } else if has_archaic {
            GrammaticalMood::ArchaicModal
        } else if is_imperative {
            GrammaticalMood::Imperative
        } else {
            GrammaticalMood::Indicative
        };

        let tense = if has_future {
            "future"
        } else if has_past {
            "past"
        } else {
            "present"
        };

        let aspect = match (has_perfect, has_progressive) {
            (true, true) => "perfect_progressive",
            (true, false) => "perfect",
            (false, true) => "progressive",
            (false, false) => "simple",
        };

        let mut explanation_zh = self.grammar.tense_aspect_explanation(tense, aspect);
        if is_conditional && is_imperative {
            explanation_zh = "条件从句表达假设前提，主句使用祈使句直接发出指令/警告。".to_string();
        } else if voice == GrammaticalVoice::Passive {
            explanation_zh.push_str(" 句中采用被动语态（be + 过去分词）。");
        } else if voice == GrammaticalVoice::Mixed {
            explanation_zh.push_str(" 句中同时包含主动与被动分句。");
        }

        TenseAspectMood {
            tense: tense.to_string(),
            aspect: aspect.to_string(),
            voice,
            mood,
            explanation_zh,
        }
    }

    fn build_literal_mapping(
        &self,
        sentence: &str,
        tagged: &[TaggedToken],
        segments: &[ClauseSegment],
        mwes: &[MweMatch],
        subordinate_segs: &HashSet<usize>,
    ) -> Vec<LiteralMappingItem> {
        let mut items = Vec::new();

        for (seg_idx, seg) in segments.iter().enumerate() {
            if seg.start >= seg.end {
                continue;
            }
            let seg_slice = &tagged[seg.start..seg.end];

            // Split main segment cleanly on coordinating conjunction `and` / `but` when connecting predicates.
            let split_cc = seg_slice.iter().position(|t| {
                t.ptb_tag == PtbTag::Cc
                    && t.token.token_index > seg.start
                    && t.token.token_index + 1 < seg.end
                    && tagged[t.token.token_index + 1].ptb_tag.is_verb()
            });

            let sub_ranges: Vec<(usize, usize)> = if let Some(rel_cc) = split_cc {
                let cc_abs = seg.start + rel_cc;
                vec![(seg.start, cc_abs), (cc_abs, seg.end)]
            } else {
                vec![(seg.start, seg.end)]
            };

            for (r_start, r_end) in sub_ranges {
                if r_start >= r_end {
                    continue;
                }
                let span_start_c = tagged[r_start].token.char_start;
                let span_end_c = tagged[r_end - 1].token.char_end;
                let en_span = slice_char_span(sentence, span_start_c, span_end_c)
                    .unwrap_or_default()
                    .to_string();
                let role = if subordinate_segs.contains(&seg_idx) {
                    SyntacticRole::ClauseMarker
                } else {
                    SyntacticRole::Predicate
                };

                let literal_zh = self.gloss_chunk_zh(&tagged[r_start..r_end], mwes);
                items.push(LiteralMappingItem {
                    en_span,
                    char_range: [span_start_c, span_end_c],
                    literal_zh,
                    syntactic_role: role,
                });
            }
        }

        items
    }

    fn gloss_chunk_zh(&self, chunk: &[TaggedToken], mwes: &[MweMatch]) -> String {
        let mut glosses = Vec::new();
        let chunk_start = chunk.first().map_or(0, |t| t.token.clean_char_start);
        let chunk_end = chunk.last().map_or(0, |t| t.token.clean_char_end);

        for m in mwes {
            if m.char_start >= chunk_start && m.char_end <= chunk_end {
                let short_zh = m
                    .translation_zh
                    .split(['；', ';', '（'])
                    .next()
                    .unwrap_or(&m.translation_zh)
                    .trim();
                if !short_zh.is_empty() {
                    glosses.push(format!("{}({})", m.phrase_lower, short_zh));
                }
            }
        }

        for t in chunk {
            let w = t.token.base_lower();
            if matches!(t.ptb_tag, PtbTag::Dt | PtbTag::To) && w != "should" {
                continue;
            }
            if let Some(lex) = &self.lexicon {
                let infl_lemma = lex
                    .inflections_for(w)
                    .first()
                    .map(|r| r.lemma_lower.as_str())
                    .unwrap_or(w);
                if let Ok(Some(entry)) = lex
                    .entry_by_word(w)
                    .transpose()
                    .or_else(|| lex.entry_by_word(infl_lemma).transpose())
                    .transpose()
                {
                    let short_zh = entry
                        .translation_zh
                        .split(['；', ';', '（'])
                        .next()
                        .unwrap_or(&entry.translation_zh)
                        .trim();
                    if !short_zh.is_empty() {
                        glosses.push(short_zh.to_string());
                        continue;
                    }
                }
            }
            glosses.push(t.token.clean.clone());
        }

        if glosses.is_empty() {
            chunk
                .iter()
                .map(|t| t.token.clean.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            glosses.join(" ")
        }
    }

    fn build_collocations(
        &self,
        mwes: &[MweMatch],
        fixed_chunks: &[CollocationChunk],
    ) -> Vec<CollocationChunk> {
        let mut out = Vec::new();
        for m in mwes {
            let category = match m.category {
                MweCategory::PhrasalVerb => ChunkCategory::PhrasalVerb,
                MweCategory::GamingSlang => ChunkCategory::GamingSlang,
                MweCategory::Idiom => ChunkCategory::Idiom,
                MweCategory::Collocation => ChunkCategory::Collocation,
            };
            out.push(CollocationChunk {
                chunk: m.phrase_lower.clone(),
                lemma_form: m.phrase_lower.clone(),
                category,
                meaning_zh: m.translation_zh.clone(),
                usage_note_zh: m
                    .explanation_zh
                    .clone()
                    .unwrap_or_else(|| "高频词汇搭配/游戏短语。".to_string()),
            });
        }
        for fc in fixed_chunks {
            if !out.iter().any(|c| c.lemma_form == fc.lemma_form) {
                out.push(fc.clone());
            }
        }
        out
    }

    fn build_i_plus_1_notes(
        &self,
        sentence: &str,
        ctx: &TranslationContext,
        tagged: &[TaggedToken],
        mwes: &[MweMatch],
        specials: &[SpecialConstruction],
        has_archaic: bool,
    ) -> Vec<IPlus1Note> {
        let mut notes = Vec::new();

        for sp in specials {
            if sp.kind != SpecialConstructionKind::None && !sp.span.is_empty() {
                notes.push(IPlus1Note {
                    target_item: sp.span.clone(),
                    item_type: IPlus1ItemType::GrammarPattern,
                    why_here_zh: sp.explanation_zh.clone(),
                    register_tag: if has_archaic
                        || sp.kind == SpecialConstructionKind::ArchaicSyntax
                    {
                        RegisterTag::LiteraryArchaic
                    } else {
                        RegisterTag::Formal
                    },
                    cloze_hint_en: None,
                });
            }
        }

        for m in mwes {
            let cloze = mask_span_as_cloze(sentence, m.char_start, m.char_end);
            let reg = if m.category == MweCategory::GamingSlang {
                RegisterTag::GamingSlang
            } else if ctx.game_profile.register_hint == RegisterTag::LiteraryArchaic {
                RegisterTag::LiteraryArchaic
            } else {
                RegisterTag::Everyday
            };
            notes.push(IPlus1Note {
                target_item: m.phrase_lower.clone(),
                item_type: IPlus1ItemType::Vocabulary,
                why_here_zh: format!(
                    "{}{}",
                    m.translation_zh,
                    m.explanation_zh
                        .as_deref()
                        .map(|e| format!(" — {e}"))
                        .unwrap_or_default()
                ),
                register_tag: reg,
                cloze_hint_en: cloze,
            });
        }

        if let Some(lex) = &self.lexicon {
            let mut seen_lemmas = HashSet::new();
            for m in mwes {
                for part in m.phrase_lower.split_whitespace() {
                    seen_lemmas.insert(part.to_string());
                }
            }
            for t in tagged {
                if !matches!(
                    t.ptb_tag,
                    PtbTag::Nn
                        | PtbTag::Nns
                        | PtbTag::Vb
                        | PtbTag::Vbd
                        | PtbTag::Vbg
                        | PtbTag::Vbn
                        | PtbTag::Vbp
                        | PtbTag::Vbz
                        | PtbTag::Jj
                ) {
                    continue;
                }
                let base = t.token.base_lower();
                let is_explicit_target = ctx.target_i_plus_1_words.iter().any(|w| {
                    w.eq_ignore_ascii_case(base) || w.eq_ignore_ascii_case(&t.token.clean)
                });
                let is_proper_lore = ctx.proper_nouns_do_not_translate.iter().any(|p| {
                    p.eq_ignore_ascii_case(base) || p.eq_ignore_ascii_case(&t.token.clean)
                });
                if is_proper_lore || !lex.known_word_check(base) {
                    continue;
                }

                if let Ok(lookup) = lex.lookup_in_sentence(
                    sentence,
                    [t.token.clean_char_start, t.token.clean_char_end],
                    4.2,
                    Some(&ctx.game_profile.game_id),
                ) {
                    if lookup.classification.is_proper_noun {
                        continue;
                    }
                    let interesting = is_explicit_target
                        || lookup.classification.is_gaming_slang
                        || lookup.register_tag == RegisterTag::LiteraryArchaic
                        || lookup.frequency.subtlex_zipf.is_some_and(|z| z < 4.2);
                    if interesting && seen_lemmas.insert(lookup.lemma.clone()) {
                        let def_zh = lookup
                            .definitions
                            .first()
                            .map(|d| d.zh.as_str())
                            .unwrap_or("");
                        notes.push(IPlus1Note {
                            target_item: lookup.lemma.clone(),
                            item_type: IPlus1ItemType::Vocabulary,
                            why_here_zh: format!(
                                "[{}] {} ({})",
                                lookup.contextual_pos,
                                def_zh,
                                lookup.frequency.subtlex_zipf.map_or_else(
                                    || "高频/领域词汇".to_string(),
                                    |z| format!("Zipf {z:.1}")
                                )
                            ),
                            register_tag: lookup.register_tag,
                            cloze_hint_en: mask_span_as_cloze(
                                sentence,
                                t.token.clean_char_start,
                                t.token.clean_char_end,
                            ),
                        });
                        if notes.len() >= 6 {
                            break;
                        }
                    }
                }
            }
        }

        notes
    }

    fn build_offline_idiomatic_zh(
        &self,
        _tagged: &[TaggedToken],
        literal_mapping: &[LiteralMappingItem],
        sentence_pattern_zh: &str,
        _chunks: &[CollocationChunk],
    ) -> String {
        let joined: String = literal_mapping
            .iter()
            .map(|m| m.literal_zh.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("；");
        format!("[离线句法解析 · {sentence_pattern_zh}] {joined}")
    }
}

#[async_trait]
impl TranslatorProvider for OfflineClauseAnalyzer {
    fn provider_id(&self) -> &str {
        "offline_mode_b"
    }

    fn supports_clause_breakdown(&self) -> bool {
        true
    }

    async fn analyze_sentence(
        &self,
        sentence: &str,
        ctx: &TranslationContext,
    ) -> Result<LexiGameSentenceAnalysis> {
        Ok(self.analyze_sentence_sync(sentence, ctx))
    }
}

#[derive(Debug, Clone, Copy)]
struct ClauseSegment {
    start: usize,
    end: usize,
}

fn split_clause_segments(tagged: &[TaggedToken]) -> Vec<ClauseSegment> {
    let mut segs = Vec::new();
    let mut start = 0usize;
    for i in 0..tagged.len() {
        let tok = &tagged[i].token;
        if tok.has_clause_ending_punct() && i + 1 < tagged.len() {
            segs.push(ClauseSegment { start, end: i + 1 });
            start = i + 1;
        } else if i > start
            && tok.preceded_by_clause_break
            && !tagged[i - 1].token.has_clause_ending_punct()
        {
            segs.push(ClauseSegment { start, end: i });
            start = i;
        }
    }
    if start < tagged.len() {
        segs.push(ClauseSegment {
            start,
            end: tagged.len(),
        });
    }
    segs
}

fn select_main_segment(
    segments: &[ClauseSegment],
    subordinate_segs: &HashSet<usize>,
) -> ClauseSegment {
    for (idx, &seg) in segments.iter().enumerate() {
        if !subordinate_segs.contains(&idx) {
            return seg;
        }
    }
    segments
        .last()
        .copied()
        .unwrap_or(ClauseSegment { start: 0, end: 0 })
}

fn extract_compound_imperative_parts(
    core: &[TaggedToken],
    mwes: &[MweMatch],
) -> (String, Option<String>) {
    let cc_pos = core.iter().position(|t| {
        t.ptb_tag == PtbTag::Cc
            && t.token.token_index > core[0].token.token_index
            && core
                .get(
                    core.iter()
                        .position(|x| x.token.token_index == t.token.token_index)
                        .unwrap_or(0)
                        + 1,
                )
                .is_some_and(|next| next.ptb_tag.is_verb())
    });

    if let Some(cc_idx) = cc_pos {
        let (vp1, obj1) = single_predicate_parts(&core[..cc_idx], mwes);
        let (vp2, obj2) = single_predicate_parts(&core[cc_idx + 1..], mwes);
        let vp = format!("{vp1} ... {} {vp2}", core[cc_idx].token.clean);
        let objs: Vec<String> = [obj1, obj2].into_iter().flatten().collect();
        let obj = (!objs.is_empty()).then(|| objs.join(" / "));
        (vp, obj)
    } else {
        single_predicate_parts(core, mwes)
    }
}

fn single_predicate_parts(tokens: &[TaggedToken], mwes: &[MweMatch]) -> (String, Option<String>) {
    if tokens.is_empty() {
        return (String::new(), None);
    }
    let mut vp_end = 1usize;
    while vp_end < tokens.len() && matches!(tokens[vp_end].ptb_tag, PtbTag::Rp | PtbTag::Rb) {
        if tokens[vp_end].ptb_tag == PtbTag::Rb && !is_mwe_particle_match(tokens, vp_end, mwes) {
            break;
        }
        vp_end += 1;
    }
    // Check if verb + particle via MWE (e.g. `ward off`).
    if vp_end == 1 && tokens.len() > 1 {
        let tok0 = &tokens[0].token;
        let tok1 = &tokens[1].token;
        let is_phrasal = mwes.iter().any(|m| {
            m.char_start == tok0.clean_char_start
                && m.char_end == tok1.clean_char_end
                && m.category == MweCategory::PhrasalVerb
        });
        if is_phrasal {
            vp_end = 2;
        }
    }

    let vp = tokens[..vp_end]
        .iter()
        .map(|t| t.token.clean.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let obj = if vp_end < tokens.len() {
        Some(
            tokens[vp_end..]
                .iter()
                .map(|t| t.token.clean.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        )
    } else {
        None
    };
    (vp, obj)
}

fn is_mwe_particle_match(tokens: &[TaggedToken], idx: usize, mwes: &[MweMatch]) -> bool {
    let tok = &tokens[idx].token;
    mwes.iter()
        .any(|m| m.char_start <= tok.clean_char_start && tok.clean_char_end <= m.char_end)
}

fn split_subject_contraction(lower: &str) -> Option<(&'static str, &'static str)> {
    match lower {
        "you've" => Some(("You", "have")),
        "we've" => Some(("We", "have")),
        "they've" => Some(("They", "have")),
        "i've" => Some(("I", "have")),
        "they're" => Some(("They", "are")),
        "we're" => Some(("We", "are")),
        "you're" => Some(("You", "are")),
        "i'm" => Some(("I", "am")),
        "he's" => Some(("He", "is")),
        "she's" => Some(("She", "is")),
        "it's" => Some(("It", "is")),
        "'tis" => Some(("It", "is")),
        "'twas" => Some(("It", "was")),
        _ => None,
    }
}

fn is_subject_token(t: &TaggedToken) -> bool {
    matches!(
        t.ptb_tag,
        PtbTag::Prp
            | PtbTag::Dt
            | PtbTag::Nn
            | PtbTag::Nns
            | PtbTag::Nnp
            | PtbTag::Nnps
            | PtbTag::Ex
    ) || matches!(
        t.token.clean_lower.as_str(),
        "you" | "it" | "he" | "she" | "they" | "we" | "i" | "thou" | "ye" | "there"
    )
}

fn is_auxiliary_or_copula(t: &TaggedToken) -> bool {
    matches!(t.ptb_tag, PtbTag::Md)
        || matches!(
            t.token.clean_lower.as_str(),
            "have"
                | "has"
                | "had"
                | "hath"
                | "hast"
                | "do"
                | "does"
                | "did"
                | "doth"
                | "dost"
                | "be"
                | "am"
                | "is"
                | "are"
                | "was"
                | "were"
                | "art"
                | "wert"
        )
}

fn has_base_or_verb_ahead(slice: &[TaggedToken]) -> bool {
    slice.iter().any(|t| t.ptb_tag.is_verb())
}

fn has_verb_in_slice(slice: &[TaggedToken]) -> bool {
    slice.iter().any(|t| t.ptb_tag.is_verb())
}

fn find_np_start(tagged: &[TaggedToken], seg_start: usize, rel_idx: usize) -> usize {
    let mut s = rel_idx;
    while s > seg_start {
        let prev = &tagged[s - 1];
        if matches!(
            prev.ptb_tag,
            PtbTag::Dt
                | PtbTag::PrpS
                | PtbTag::Jj
                | PtbTag::Jjr
                | PtbTag::Jjs
                | PtbTag::Nn
                | PtbTag::Nns
                | PtbTag::Nnp
                | PtbTag::Cd
        ) {
            s -= 1;
        } else {
            break;
        }
    }
    s
}

fn slice_tokens_span(
    sentence: &str,
    tagged: &[TaggedToken],
    start_idx: usize,
    end_idx_excl: usize,
) -> String {
    if start_idx >= end_idx_excl || end_idx_excl > tagged.len() {
        return String::new();
    }
    let c_start = tagged[start_idx].token.clean_char_start;
    let c_end = tagged[end_idx_excl - 1].token.clean_char_end;
    slice_char_span(sentence, c_start, c_end)
        .unwrap_or_default()
        .to_string()
}

fn find_word_phrase(haystack_lower: &str, phrase: &str) -> Option<usize> {
    let bytes = haystack_lower.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = haystack_lower[offset..].find(phrase) {
        let start = offset + rel;
        let end = start + phrase.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = end >= bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return Some(start);
        }
        offset = start + 1;
    }
    None
}

fn mask_span_as_cloze(sentence: &str, char_start: usize, char_end: usize) -> Option<String> {
    let (b_start, b_end) = byte_range_for_char_span(sentence, char_start, char_end)?;
    Some(format!(
        "{}____{}",
        &sentence[..b_start],
        &sentence[b_end..]
    ))
}

fn build_sentence_pattern_zh(
    main_clause: &MainClause,
    subordinates: &[SubordinateClause],
    tam: &TenseAspectMood,
    specials: &[SpecialConstruction],
) -> String {
    let mut parts = Vec::new();
    if specials
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::Inversion)
    {
        if subordinates
            .iter()
            .any(|c| c.clause_type == ClauseType::Conditional)
        {
            parts.push("倒装虚拟条件句".to_string());
        } else {
            parts.push("部分倒装句".to_string());
        }
    }
    if specials
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::PassiveParticiple)
    {
        parts.push("过去分词被动状语".to_string());
    }
    if specials
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::ArchaicSyntax)
    {
        parts.push("古风奇幻句式".to_string());
    }
    for c in subordinates {
        let label = match c.clause_type {
            ClauseType::Relative => "定语从句",
            ClauseType::Adverbial => "状语从句",
            ClauseType::Noun => "名词性从句",
            ClauseType::Participial => "分词短语",
            ClauseType::Infinitive => "不定式短语",
            ClauseType::Appositive => "同位语从句",
            ClauseType::Conditional => "条件从句",
        };
        if !(parts.iter().any(|p| p == label)
            || label == "条件从句" && parts.iter().any(|p| p == "倒装虚拟条件句"))
        {
            parts.push(label.to_string());
        }
    }
    if main_clause.subject == "(you)" {
        parts.push("祈使主句".to_string());
    } else if parts.is_empty() {
        parts.push("简单主谓句".to_string());
    } else {
        parts.push("主句".to_string());
    }
    if tam.voice == GrammaticalVoice::Passive {
        parts.push("被动语态".to_string());
    }
    parts.join(" + ")
}

fn parse_clause_type(s: &str) -> ClauseType {
    match s {
        "relative" => ClauseType::Relative,
        "adverbial" => ClauseType::Adverbial,
        "noun" => ClauseType::Noun,
        "participial" => ClauseType::Participial,
        "infinitive" => ClauseType::Infinitive,
        "appositive" => ClauseType::Appositive,
        "conditional" => ClauseType::Conditional,
        _ => ClauseType::Adverbial,
    }
}

fn parse_special_kind(s: &str) -> SpecialConstructionKind {
    match s {
        "inversion" => SpecialConstructionKind::Inversion,
        "ellipsis" => SpecialConstructionKind::Ellipsis,
        "cleft" => SpecialConstructionKind::Cleft,
        "subjunctive" => SpecialConstructionKind::Subjunctive,
        "archaic_syntax" => SpecialConstructionKind::ArchaicSyntax,
        "passive_participle" => SpecialConstructionKind::PassiveParticiple,
        "fronting" => SpecialConstructionKind::Fronting,
        _ => SpecialConstructionKind::None,
    }
}

fn empty_analysis(sentence: &str) -> LexiGameSentenceAnalysis {
    LexiGameSentenceAnalysis {
        source_text: sentence.to_string(),
        idiomatic_zh: String::new(),
        literal_mapping: Vec::new(),
        syntactic_breakdown: SyntacticBreakdown {
            sentence_pattern_zh: "空句".to_string(),
            main_clause: MainClause {
                span: String::new(),
                subject: String::new(),
                verb_phrase: String::new(),
                object_or_complement: None,
            },
            subordinate_clauses: Vec::new(),
            tense_aspect_mood: TenseAspectMood {
                tense: "present".to_string(),
                aspect: "simple".to_string(),
                voice: GrammaticalVoice::Active,
                mood: GrammaticalMood::Indicative,
                explanation_zh: String::new(),
            },
            special_constructions: Vec::new(),
        },
        collocations_and_chunks: Vec::new(),
        i_plus_1_notes: Vec::new(),
    }
}
