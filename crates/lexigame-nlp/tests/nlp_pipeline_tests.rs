use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use lexigame_nlp::{
    compute_translation_cache_key, gemini_response_schema, lexigame_analysis_gbnf,
    lexigame_analysis_json_schema, realign_char_ranges, tts_cache_hash, validate_char_ranges,
    AudioFormat, CachedTranslatorProvider, CachedTtsProvider, ChunkCategory, ClauseType,
    EspeakNgTtsProvider, GrammaticalMood, GrammaticalVoice, IPlus1ItemType,
    LexiGameSentenceAnalysis, LexiconStore, LiteralMappingItem, LlmProviderKind, LlmTranslator,
    LlmTranslatorConfig, MockTtsProvider, MweCategory, OfflineClauseAnalyzer, OpenAiTtsConfig,
    OpenAiTtsProvider, RegisterTag, RollingDialogueContext, SpecialConstructionKind, StoragePaths,
    SyntacticRole, TranslationCache, TranslationContext, TranslatorProvider, TtsDiskCache,
    TtsProvider, TtsSynthesisRequest, WordFamiliarityStatus,
};
use lexigame_types::{slice_char_span, GameProfile, Result};
use serde_json::Value;

static TEST_DIR_SEQ: AtomicUsize = AtomicUsize::new(1);

fn lexicon_db_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("data")
        .join("lexicon.db")
}

fn shared_store() -> Arc<LexiconStore> {
    static STORE: std::sync::OnceLock<Arc<LexiconStore>> = std::sync::OnceLock::new();
    Arc::clone(STORE.get_or_init(|| {
        Arc::new(LexiconStore::open(lexicon_db_path()).expect("open real data/lexicon.db"))
    }))
}

struct TempWorkspace {
    root: PathBuf,
}

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "lexigame_nlp_test_{tag}_{}_{}_{}",
            std::process::id(),
            ts,
            seq
        ));
        std::fs::create_dir_all(&root).expect("create temp dir");
        Self { root }
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn char_span_of(sentence: &str, needle: &str) -> [usize; 2] {
    let byte_start = sentence.find(needle).expect("needle present in sentence");
    let char_start = sentence[..byte_start].chars().count();
    let char_len = needle.chars().count();
    [char_start, char_start + char_len]
}

fn default_ctx(register: RegisterTag) -> TranslationContext {
    TranslationContext {
        game_profile: GameProfile {
            game_id: "elden-ring".to_string(),
            game_title: "Elden Ring".to_string(),
            genre: "Dark Fantasy Action RPG".to_string(),
            register_hint: register,
            ..Default::default()
        },
        preceding_lines: vec!["The scarlet rot spreads beneath the Haligtree.".to_string()],
        known_gaming_terms: vec!["ward off".to_string(), "parry".to_string()],
        proper_nouns_do_not_translate: vec!["Malenia".to_string()],
        target_i_plus_1_words: vec![
            "heed".to_string(),
            "blight".to_string(),
            "ward off".to_string(),
        ],
        user_cefr_band: "B2".to_string(),
    }
}

#[test]
fn test_irregular_morphology_and_sla_signals_against_real_lexicon_db() {
    let store = shared_store();
    assert!(store.known_words_count() > 350_000);
    assert!(store.entries_count() >= 1_200);
    assert!(store.mwe_count() >= 150);

    // 1. Irregular: slain -> slay (VBN), IPA /sleɪn/ & lemma IPA /sleɪ/, archaic_real = true
    let s1 = "The tarnished knight had slain the beast.";
    let res_slain = store
        .lookup_in_sentence(s1, char_span_of(s1, "slain"), 4.2, Some("elden-ring"))
        .expect("lookup slain");
    assert_eq!(res_slain.surface, "slain");
    assert_eq!(res_slain.lemma, "slay");
    assert_eq!(res_slain.contextual_pos, "VERB");
    assert_eq!(res_slain.morph_tag, "VBN");
    assert_eq!(res_slain.ipa_us.as_deref(), Some("/sleɪn/"));
    assert_eq!(res_slain.lemma_ipa_us.as_deref(), Some("/sleɪ/"));
    assert_eq!(res_slain.register_tag, RegisterTag::LiteraryArchaic);
    assert!(store.known_word_check("slain"));
    assert!(store.is_archaic_real("slain"));
    assert!(store.subtlex_zipf("slain").is_some());
    assert!(!res_slain.definitions.is_empty());
    assert!(!res_slain.definitions[0].en.is_empty());
    assert!(!res_slain.definitions[0].zh.is_empty());

    // 2. Irregular: wrought -> work (VERB), plus ADJ in "A wrought iron shield"
    let s2 = "The curse was wrought in ashes.";
    let res_wrought_v = store
        .lookup_in_sentence(s2, char_span_of(s2, "wrought"), 4.2, Some("elden-ring"))
        .expect("lookup wrought verb");
    assert_eq!(res_wrought_v.contextual_pos, "VERB");
    assert_eq!(res_wrought_v.lemma, "work");
    assert_eq!(res_wrought_v.ipa_us.as_deref(), Some("/rɔːt/"));
    assert!(store.is_archaic_real("wrought"));

    let s2_adj = "A wrought iron shield.";
    let res_wrought_adj = store
        .lookup_in_sentence(s2_adj, char_span_of(s2_adj, "wrought"), 4.2, None)
        .expect("lookup wrought adj");
    assert_eq!(res_wrought_adj.contextual_pos, "ADJ");
    assert_eq!(res_wrought_adj.ipa_us.as_deref(), Some("/rɔːt/"));

    // 3. Irregular: beset -> beset (VBN / VERB)
    let s3 = "Beset by wraiths, the knight stood firm.";
    let res_beset = store
        .lookup_in_sentence(s3, char_span_of(s3, "Beset"), 4.2, None)
        .expect("lookup beset");
    assert_eq!(res_beset.lemma, "beset");
    assert_eq!(res_beset.contextual_pos, "VERB");
    assert_eq!(res_beset.morph_tag, "VBN");
    assert!(store.is_archaic_real("beset"));

    // 4. Proper noun vs real archaic word check
    assert!(store.known_word_check("tarnished"));
    assert!(store.known_word_check("forsaken"));
    assert!(!store.known_word_check("Malenia"));
    assert!(!store.known_word_check("Novigrad"));
    let s4 = "Should you seek Malenia's Blade, heed my warning.";
    let res_malenia = store
        .lookup_in_sentence(s4, char_span_of(s4, "Malenia's"), 4.2, Some("elden-ring"))
        .expect("lookup Malenia");
    assert!(res_malenia.classification.is_proper_noun_candidate);
    assert!(res_malenia.classification.is_proper_noun);
    assert_eq!(
        res_malenia.classification.i_plus_1_status,
        WordFamiliarityStatus::ProperNounLore
    );
}

#[test]
fn test_contextual_pos_and_heteronym_ipa_overrides() {
    let store = shared_store();

    // `cast` VERB vs NOUN
    let s_verb = "The mage cast a spell.";
    let cast_v = store
        .lookup_in_sentence(s_verb, char_span_of(s_verb, "cast"), 4.2, None)
        .unwrap();
    assert_eq!(cast_v.contextual_pos, "VERB");
    assert_eq!(cast_v.morph_tag, "VBD");
    assert_eq!(cast_v.lemma, "cast");

    let s_noun = "A sprawling cast of characters waits.";
    let cast_n = store
        .lookup_in_sentence(s_noun, char_span_of(s_noun, "cast"), 4.2, None)
        .unwrap();
    assert_eq!(cast_n.contextual_pos, "NOUN");

    // Heteronym: `bow` NOUN (/boʊ/) vs VERB (/baʊ/)
    let bow_n_sent = "Draw your bow before the ambush.";
    let bow_n = store
        .lookup_in_sentence(bow_n_sent, char_span_of(bow_n_sent, "bow"), 4.2, None)
        .unwrap();
    assert_eq!(bow_n.contextual_pos, "NOUN");
    assert_eq!(bow_n.ipa_us.as_deref(), Some("/boʊ/"));

    let bow_v_sent = "I will bow before the king.";
    let bow_v = store
        .lookup_in_sentence(bow_v_sent, char_span_of(bow_v_sent, "bow"), 4.2, None)
        .unwrap();
    assert_eq!(bow_v.contextual_pos, "VERB");
    assert_eq!(bow_v.ipa_us.as_deref(), Some("/baʊ/"));

    // Heteronym: `read` VBD (/red/) vs VBP (/riːd/)
    let read_past_sent = "I read the ancient tome yesterday.";
    let read_past = store
        .lookup_in_sentence(
            read_past_sent,
            char_span_of(read_past_sent, "read"),
            4.2,
            None,
        )
        .unwrap();
    assert_eq!(read_past.contextual_pos, "VERB");
    assert_eq!(read_past.morph_tag, "VBD");
    assert_eq!(read_past.ipa_us.as_deref(), Some("/red/"));

    let read_pres_sent = "I always read the scroll carefully.";
    let read_pres = store
        .lookup_in_sentence(
            read_pres_sent,
            char_span_of(read_pres_sent, "read"),
            4.2,
            None,
        )
        .unwrap();
    assert_eq!(read_pres.contextual_pos, "VERB");
    assert_eq!(read_pres.ipa_us.as_deref(), Some("/riːd/"));

    // Heteronym: `wound` NOUN (/wuːnd/) vs VERB (/waʊnd/)
    let wound_n_sent = "Heal the deep wound quickly.";
    let wound_tags: Vec<_> = store
        .tag_sentence(wound_n_sent)
        .into_iter()
        .map(|t| (t.token.clean, t.ptb_tag.as_str()))
        .collect();
    let wound_n = store
        .lookup_in_sentence(wound_n_sent, char_span_of(wound_n_sent, "wound"), 4.2, None)
        .unwrap();
    assert_eq!(wound_n.contextual_pos, "NOUN", "tags={wound_tags:?}");
    assert_eq!(wound_n.ipa_us.as_deref(), Some("/wuːnd/"));

    let wound_v_sent = "He wound the clock tightly.";
    let wound_v = store
        .lookup_in_sentence(wound_v_sent, char_span_of(wound_v_sent, "wound"), 4.2, None)
        .unwrap();
    assert_eq!(wound_v.contextual_pos, "VERB");
    assert_eq!(wound_v.ipa_us.as_deref(), Some("/waʊnd/"));

    // Heteronym: `lead` NOUN (/led/) vs VERB (/liːd/)
    let lead_n_sent = "Heavy lead weights slow you down.";
    let lead_tags: Vec<_> = store
        .tag_sentence(lead_n_sent)
        .into_iter()
        .map(|t| (t.token.clean, t.ptb_tag.as_str()))
        .collect();
    let lead_n = store
        .lookup_in_sentence(lead_n_sent, char_span_of(lead_n_sent, "lead"), 4.2, None)
        .unwrap();
    assert_eq!(lead_n.contextual_pos, "NOUN", "tags={lead_tags:?}");
    assert_eq!(lead_n.ipa_us.as_deref(), Some("/led/"));

    let lead_v_sent = "Lead the vanguard into battle.";
    let lead_v = store
        .lookup_in_sentence(lead_v_sent, char_span_of(lead_v_sent, "Lead"), 4.2, None)
        .unwrap();
    assert_eq!(lead_v.contextual_pos, "VERB");
    assert_eq!(lead_v.ipa_us.as_deref(), Some("/liːd/"));

    // Heteronym: `tear` NOUN (/tɪr/) vs VERB (/ter/)
    let tear_n_sent = "She shed a tear.";
    let tear_n = store
        .lookup_in_sentence(tear_n_sent, char_span_of(tear_n_sent, "tear"), 4.2, None)
        .unwrap();
    assert_eq!(tear_n.contextual_pos, "NOUN");
    assert_eq!(tear_n.ipa_us.as_deref(), Some("/tɪr/"));

    let tear_v_sent = "Do not tear the parchment.";
    let tear_v = store
        .lookup_in_sentence(tear_v_sent, char_span_of(tear_v_sent, "tear"), 4.2, None)
        .unwrap();
    assert_eq!(tear_v.contextual_pos, "VERB");
    assert_eq!(tear_v.ipa_us.as_deref(), Some("/ter/"));

    // Regular lexicon-verified lemmatization & contractions
    let reg_sent = "You've heeded the blades and parried.";
    let youve = store
        .lookup_in_sentence(reg_sent, char_span_of(reg_sent, "You've"), 4.2, None)
        .unwrap();
    assert_eq!(youve.lemma, "you");
    let heeded = store
        .lookup_in_sentence(reg_sent, char_span_of(reg_sent, "heeded"), 4.2, None)
        .unwrap();
    assert_eq!(heeded.lemma, "heed");
    let blades = store
        .lookup_in_sentence(reg_sent, char_span_of(reg_sent, "blades"), 4.2, None)
        .unwrap();
    assert_eq!(blades.lemma, "blade");
    let parried = store
        .lookup_in_sentence(reg_sent, char_span_of(reg_sent, "parried"), 4.2, None)
        .unwrap();
    assert_eq!(parried.lemma, "parry");
}

#[test]
fn test_separable_phrasal_verbs_and_gaming_slang() {
    let store = shared_store();

    // Separable phrasal verb with 3 intervening tokens: "ward the foul curse off" -> "ward off"
    let sep_sent = "He raised his talisman to ward the foul curse off.";
    let mwes = store.find_mwes(sep_sent);
    let ward_off = mwes
        .iter()
        .find(|m| m.phrase_lower == "ward off")
        .expect("separable 'ward off' should match across 3 intervening tokens");
    assert!(ward_off.separable);
    assert_eq!(ward_off.category, MweCategory::PhrasalVerb);
    assert_eq!(
        slice_char_span(sep_sent, ward_off.char_start, ward_off.char_end),
        Some("ward the foul curse off")
    );

    // Clicking either "ward" or "off" returns "ward off" in overlapping_mwes and tags `ward` VERB
    let ward_lookup = store
        .lookup_in_sentence(sep_sent, char_span_of(sep_sent, "ward"), 4.2, None)
        .unwrap();
    assert_eq!(ward_lookup.contextual_pos, "VERB");
    assert!(ward_lookup
        .overlapping_mwes
        .iter()
        .any(|m| m.phrase_lower == "ward off"));

    let off_lookup = store
        .lookup_in_sentence(sep_sent, char_span_of(sep_sent, "off"), 4.2, None)
        .unwrap();
    assert!(off_lookup
        .overlapping_mwes
        .iter()
        .any(|m| m.phrase_lower == "ward off"));

    // 3-word separable idiom: "keep the beast at bay" -> "keep at bay"
    let keep_sent = "Use fire to keep the beast at bay.";
    let keep_mwes = store.find_mwes(keep_sent);
    assert!(keep_mwes
        .iter()
        .any(|m| m.phrase_lower == "keep at bay" && m.separable));

    // Word boundary guard: "forward offer" must not match "ward off"
    assert!(store.find_mwes("They sent a forward offer.").is_empty());

    // Comma/subordinator blocks separable window
    assert!(store
        .find_mwes("Guard the ward, and off he ran.")
        .iter()
        .all(|m| m.phrase_lower != "ward off"));

    // Gaming slang terms (`parry`, `poise`, `cooldown`, `aggro`)
    let hud = "Parry grants +25% Poise Damage on cooldown, drawing aggro.";
    for term in ["Parry", "Poise", "cooldown", "aggro"] {
        let r = store
            .lookup_in_sentence(hud, char_span_of(hud, term), 4.2, Some("elden-ring"))
            .unwrap();
        assert!(
            r.classification.is_gaming_slang,
            "{term} must be flagged is_gaming_slang"
        );
        assert_eq!(r.register_tag, RegisterTag::GamingSlang);
        assert!(r.frequency.subtlex_zipf.is_some());
        assert!(!r.definitions.is_empty());
        assert!(!r.definitions[0].en.is_empty());
        assert!(!r.definitions[0].zh.is_empty());
    }
    let hud_mwes = store.find_mwes(hud);
    assert!(hud_mwes.iter().any(|m| m.phrase_lower == "on cooldown"));
}

#[test]
fn test_mode_b_offline_clause_analyzer_patterns() {
    let store = shared_store();
    let analyzer = OfflineClauseAnalyzer::new(Arc::clone(&store));

    // 1. Canonical benchmark sentence from prompt & learning-science.md §13.2
    let sent = "Should you seek Malenia's Blade, heed my warning and ward off the creeping blight.";
    let ctx = default_ctx(RegisterTag::LiteraryArchaic);
    let analysis = analyzer.analyze_sentence_sync(sent, &ctx);

    assert_eq!(analysis.source_text, sent);
    assert!(validate_char_ranges(&analysis));
    assert_eq!(analysis.syntactic_breakdown.main_clause.subject, "(you)");
    assert!(analysis
        .syntactic_breakdown
        .main_clause
        .verb_phrase
        .contains("heed"));
    assert!(analysis
        .syntactic_breakdown
        .main_clause
        .verb_phrase
        .contains("ward off"));
    assert_eq!(
        analysis.syntactic_breakdown.tense_aspect_mood.mood,
        GrammaticalMood::Conditional
    );
    assert!(analysis
        .syntactic_breakdown
        .subordinate_clauses
        .iter()
        .any(|c| c.clause_type == ClauseType::Conditional
            && c.connector.as_deref() == Some("Should (inverted)")
            && c.span == "Should you seek Malenia's Blade"));
    assert!(analysis
        .syntactic_breakdown
        .special_constructions
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::Inversion));
    assert!(analysis
        .collocations_and_chunks
        .iter()
        .any(|c| c.lemma_form == "ward off" && c.category == ChunkCategory::PhrasalVerb));
    assert!(analysis
        .i_plus_1_notes
        .iter()
        .any(|n| n.target_item == "ward off"
            && n.item_type == IPlus1ItemType::Vocabulary
            && n.cloze_hint_en
                .as_deref()
                .is_some_and(|h| h.contains("____") && !h.contains("ward off"))));
    assert!(analysis
        .i_plus_1_notes
        .iter()
        .all(|n| !n.target_item.eq_ignore_ascii_case("malenia")));

    // 2. Subjunctive conditional inversion (`Were it not for...`)
    let were_sent = "Were it not for your shield, the blow would be fatal.";
    let were_res = analyzer.analyze_sentence_sync(were_sent, &ctx);
    assert!(were_res
        .syntactic_breakdown
        .subordinate_clauses
        .iter()
        .any(|c| c.clause_type == ClauseType::Conditional));
    assert!(were_res
        .syntactic_breakdown
        .special_constructions
        .iter()
        .any(|s| matches!(
            s.kind,
            SpecialConstructionKind::Inversion | SpecialConstructionKind::Subjunctive
        )));

    // 3. Negative inversion (`Seldom have I...`)
    let neg_inv = "Seldom have I witnessed such reckless valor.";
    let neg_res = analyzer.analyze_sentence_sync(neg_inv, &ctx);
    assert_eq!(neg_res.syntactic_breakdown.main_clause.subject, "I");
    assert!(neg_res
        .syntactic_breakdown
        .special_constructions
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::Inversion));

    // 4. Participial passive clause (`Beset by wraiths, ...`)
    let part_sent = "Beset by wraiths, the knight stood firm.";
    let part_res = analyzer.analyze_sentence_sync(part_sent, &ctx);
    assert!(part_res
        .syntactic_breakdown
        .subordinate_clauses
        .iter()
        .any(|c| c.clause_type == ClauseType::Participial));
    assert!(part_res
        .syntactic_breakdown
        .special_constructions
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::PassiveParticiple));

    // 5. Relative clause + mixed passive voice from dark_rpg_subtitle fixture
    let rel_sent =
        "You've crossed the ancient threshold where oaths aren't merely spoken; they're wrought in ashes.";
    let rel_res = analyzer.analyze_sentence_sync(rel_sent, &ctx);
    assert!(rel_res
        .syntactic_breakdown
        .subordinate_clauses
        .iter()
        .any(|c| c.clause_type == ClauseType::Relative && c.connector.as_deref() == Some("where")));
    assert!(matches!(
        rel_res.syntactic_breakdown.tense_aspect_mood.voice,
        GrammaticalVoice::Mixed | GrammaticalVoice::Passive
    ));

    // Also check `Had` inversion, `No sooner... than`, `lead`, `tear`, `wind`, and `keep ... at bay`
    let had_sent = "Had he not forfeited his grace, the oath would have held.";
    let had_res = analyzer.analyze_sentence_sync(had_sent, &ctx);
    assert!(had_res
        .syntactic_breakdown
        .subordinate_clauses
        .iter()
        .any(|c| c.clause_type == ClauseType::Conditional));
    assert!(had_res
        .syntactic_breakdown
        .special_constructions
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::Inversion));

    let sooner_sent = "No sooner had the gate sealed than the ambush began.";
    let sooner_res = analyzer.analyze_sentence_sync(sooner_sent, &ctx);
    assert!(sooner_res
        .syntactic_breakdown
        .special_constructions
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::Inversion));
    assert!(sooner_res
        .collocations_and_chunks
        .iter()
        .any(|c| c.lemma_form == "no sooner ... than" && c.category == ChunkCategory::FixedFrame));

    // 7. Subordinator + passive voice (`Although the gate was sealed, ...`) & infinitive (`to ward off...`)
    let sub_sent = "Although the gate was sealed, we pressed on to draw aggro.";
    let sub_res = analyzer.analyze_sentence_sync(sub_sent, &ctx);
    assert!(sub_res
        .syntactic_breakdown
        .subordinate_clauses
        .iter()
        .any(|c| c.clause_type == ClauseType::Adverbial
            && c.connector.as_deref() == Some("Although")));
    assert!(sub_res
        .syntactic_breakdown
        .subordinate_clauses
        .iter()
        .any(|c| c.clause_type == ClauseType::Infinitive));
    assert!(matches!(
        sub_res.syntactic_breakdown.tense_aspect_mood.voice,
        GrammaticalVoice::Mixed | GrammaticalVoice::Passive
    ));

    // Archaic syntax markers (`Thou hast ... shalt`)
    let arch_sent = "Thou hast forsaken thy oath, and shalt bear the curse.";
    let arch_res = analyzer.analyze_sentence_sync(arch_sent, &ctx);
    assert!(arch_res
        .syntactic_breakdown
        .special_constructions
        .iter()
        .any(|s| s.kind == SpecialConstructionKind::ArchaicSyntax));
    assert_eq!(
        arch_res.syntactic_breakdown.tense_aspect_mood.mood,
        GrammaticalMood::ArchaicModal
    );
}

fn check_openai_strict_schema(val: &Value) {
    if let Some(obj) = val.as_object() {
        if obj.get("type").and_then(Value::as_str) == Some("object") {
            assert_eq!(
                obj.get("additionalProperties").and_then(Value::as_bool),
                Some(false),
                "strict object schema must set additionalProperties: false: {val}"
            );
            let props = obj
                .get("properties")
                .and_then(Value::as_object)
                .expect("object schema has properties");
            let req = obj
                .get("required")
                .and_then(Value::as_array)
                .expect("object schema has required");
            for key in props.keys() {
                assert!(
                    req.iter().any(|r| r.as_str() == Some(key.as_str())),
                    "property '{key}' missing from required in strict schema"
                );
            }
        }
        for v in obj.values() {
            check_openai_strict_schema(v);
        }
    } else if let Some(arr) = val.as_array() {
        for v in arr {
            check_openai_strict_schema(v);
        }
    }
}

fn check_gemini_schema_normalized(val: &Value) {
    if let Some(obj) = val.as_object() {
        assert!(!obj.contains_key("additionalProperties"));
        assert!(!obj.contains_key("$schema"));
        assert!(!obj.contains_key("title"));
        if let Some(t) = obj.get("type") {
            assert!(t.is_string(), "Gemini schema type must be string, got {t}");
        }
        for v in obj.values() {
            check_gemini_schema_normalized(v);
        }
    } else if let Some(arr) = val.as_array() {
        for v in arr {
            check_gemini_schema_normalized(v);
        }
    }
}

#[test]
fn test_mode_a_schemas_prompt_parsing_and_realign_char_ranges() {
    let strict_schema = lexigame_analysis_json_schema();
    check_openai_strict_schema(&strict_schema);

    let gemini_schema = gemini_response_schema();
    check_gemini_schema_normalized(&gemini_schema);

    let gbnf = lexigame_analysis_gbnf();
    assert!(gbnf.contains("root ::="));
    assert!(gbnf.contains("literal_mapping"));

    let ctx = default_ctx(RegisterTag::LiteraryArchaic);
    let sent = "Should you seek — Malenia's Blade, ward off the creeping blight.";

    let analyzer = OfflineClauseAnalyzer::standalone().unwrap();
    let mut base = analyzer.analyze_sentence_sync(sent, &ctx);
    // Corrupt literal_mapping ranges & introduce Unicode curly apostrophe + fuzzy wording drift!
    base.literal_mapping = vec![
        LiteralMappingItem {
            en_span: "Should you seek".to_string(),
            char_range: [999, 1200],
            literal_zh: "倘若你寻找".to_string(),
            syntactic_role: SyntacticRole::ClauseMarker,
        },
        LiteralMappingItem {
            en_span: "Malenia’s Blade,".to_string(), // curly apostrophe vs ASCII '
            char_range: [400, 10],                   // inverted out-of-bounds
            literal_zh: "玛莲妮亚之刃，".to_string(),
            syntactic_role: SyntacticRole::Object,
        },
        LiteralMappingItem {
            en_span: "ward off creeping blight.".to_string(), // missing "the" -> fuzzy fallback
            char_range: [0, 2],
            literal_zh: "挡住蔓延的荒疫。".to_string(),
            syntactic_role: SyntacticRole::Predicate,
        },
    ];

    realign_char_ranges(&mut base);
    assert!(validate_char_ranges(&base));
    assert_eq!(
        slice_char_span(
            &base.source_text,
            base.literal_mapping[0].char_range[0],
            base.literal_mapping[0].char_range[1]
        ),
        Some("Should you seek")
    );
    assert_eq!(
        slice_char_span(
            &base.source_text,
            base.literal_mapping[1].char_range[0],
            base.literal_mapping[1].char_range[1]
        ),
        Some("Malenia's Blade,")
    );
    let aligned_tail = slice_char_span(
        &base.source_text,
        base.literal_mapping[2].char_range[0],
        base.literal_mapping[2].char_range[1],
    )
    .unwrap();
    assert!(
        aligned_tail.contains("ward off") && aligned_tail.contains("blight"),
        "fuzzy fallback aligned to '{aligned_tail}'"
    );

    // Verify multi-byte UTF-8 + completely hallucinated span safety clamp
    let mut unicode_analysis = analyzer.analyze_sentence_sync("“Héllo — 🌍 world!”", &ctx);
    unicode_analysis.literal_mapping = vec![LiteralMappingItem {
        en_span: "completely_unrelated_hallucination".to_string(),
        char_range: [9999, 12000],
        literal_zh: "无效".to_string(),
        syntactic_role: SyntacticRole::Interjection,
    }];
    realign_char_ranges(&mut unicode_analysis);
    assert!(validate_char_ranges(&unicode_analysis));
    let total_c = unicode_analysis.source_text.chars().count();
    assert!(unicode_analysis.literal_mapping[0].char_range[1] <= total_c);

    // Test envelope parsing across OpenAI / Gemini / Ollama / llama.cpp
    let inner_json = serde_json::to_string(&base).unwrap();
    let openai = LlmTranslator::new(LlmTranslatorConfig {
        kind: LlmProviderKind::OpenAiCompatible,
        endpoint: "https://api.openai.com/v1".to_string(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        openai.resolved_endpoint_url(),
        "https://api.openai.com/v1/chat/completions"
    );
    let req_body = openai.build_request_body(sent, &ctx);
    assert_eq!(req_body["response_format"]["json_schema"]["strict"], true);

    let openai_resp = serde_json::json!({
        "choices": [{ "message": { "content": format!("```json\n{inner_json}\n```") } }]
    })
    .to_string();
    let parsed_openai = openai
        .parse_and_realign_response(sent, &openai_resp)
        .unwrap();
    assert!(validate_char_ranges(&parsed_openai));

    let gemini = LlmTranslator::new(LlmTranslatorConfig {
        kind: LlmProviderKind::Gemini,
        endpoint: "https://generativelanguage.googleapis.com/v1beta".to_string(),
        model: "gemini-2.5-flash".to_string(),
        ..Default::default()
    })
    .unwrap();
    let gem_body = gemini.build_request_body(sent, &ctx);
    assert_eq!(
        gem_body["generationConfig"]["responseMimeType"],
        "application/json"
    );
    let gem_resp = serde_json::json!({
        "candidates": [{ "content": { "parts": [{ "text": inner_json }] } }]
    })
    .to_string();
    assert!(gemini.parse_and_realign_response(sent, &gem_resp).is_ok());

    let ollama = LlmTranslator::new(LlmTranslatorConfig {
        kind: LlmProviderKind::Ollama,
        endpoint: "http://127.0.0.1:11434".to_string(),
        model: "qwen2.5:3b".to_string(),
        ..Default::default()
    })
    .unwrap();
    let ol_body = ollama.build_request_body(sent, &ctx);
    assert_eq!(ol_body["stream"], false);
    assert!(ol_body["format"].is_object());
    let ol_resp = serde_json::json!({ "message": { "content": inner_json } }).to_string();
    assert!(ollama.parse_and_realign_response(sent, &ol_resp).is_ok());

    let llamacpp = LlmTranslator::new(LlmTranslatorConfig {
        kind: LlmProviderKind::LlamaCpp,
        endpoint: "http://127.0.0.1:8080/completion".to_string(),
        model: "qwen2.5-3b".to_string(),
        use_gbnf: true,
        ..Default::default()
    })
    .unwrap();
    let lc_body = llamacpp.build_request_body(sent, &ctx);
    assert!(lc_body["grammar"].as_str().unwrap().contains("root ::="));
    let lc_resp = serde_json::json!({ "content": inner_json }).to_string();
    assert!(llamacpp.parse_and_realign_response(sent, &lc_resp).is_ok());
}

struct CountingTranslator {
    calls: AtomicUsize,
    inner: OfflineClauseAnalyzer,
}

#[async_trait]
impl TranslatorProvider for CountingTranslator {
    fn provider_id(&self) -> &str {
        "counting-offline"
    }

    fn supports_clause_breakdown(&self) -> bool {
        true
    }

    async fn analyze_sentence(
        &self,
        sentence: &str,
        ctx: &TranslationContext,
    ) -> Result<LexiGameSentenceAnalysis> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.analyze_sentence(sentence, ctx).await
    }
}

#[tokio::test]
async fn test_rolling_context_and_translation_cache() {
    let mut rolling = RollingDialogueContext::new(3, 60_000);
    rolling.push_line(1_000, "Line 1");
    rolling.push_line(10_000, "Line 2");
    rolling.push_line(20_000, "Line 3");
    rolling.push_line(30_000, "Line 4"); // capacity 3 keeps Line 2..4
    assert_eq!(
        rolling.preceding_lines(35_000),
        vec!["Line 2", "Line 3", "Line 4"]
    );
    // Advance past 60s expiry for Line 2 (70_500 - 10_000 > 60_000)
    let lines = rolling.preceding_lines(70_500);
    assert_eq!(lines, vec!["Line 3", "Line 4"]);

    let mut ctx = default_ctx(RegisterTag::LiteraryArchaic);
    ctx.preceding_lines = lines;

    let tmp = TempWorkspace::new("trans_cache");
    let cache = Arc::new(TranslationCache::open(tmp.root.join("lexigame.db")).unwrap());
    let inner = CountingTranslator {
        calls: AtomicUsize::new(0),
        inner: OfflineClauseAnalyzer::new(shared_store()),
    };
    let cached = CachedTranslatorProvider::new(inner, Arc::clone(&cache));

    let sent = "Should you seek Malenia's Blade, heed my warning and ward off the creeping blight.";
    let a1 = cached.analyze_sentence(sent, &ctx).await.unwrap();
    let a2 = cached.analyze_sentence(sent, &ctx).await.unwrap();
    assert_eq!(a1, a2);
    assert_eq!(cached.inner().calls.load(Ordering::SeqCst), 1);

    let key = compute_translation_cache_key(sent, &ctx, cached.provider_id());
    assert_eq!(cache.hit_count(&key).unwrap(), Some(2));
}

#[tokio::test]
async fn test_tts_sha256_disk_cache_and_local_synthesis() {
    let tmp = TempWorkspace::new("tts_cache");
    let paths = StoragePaths::from_root(&tmp.root);
    let cache = TtsDiskCache::new(paths.clone());

    let h1 = tts_cache_hash("ward   off", 1.0);
    let h2 = tts_cache_hash("ward off", 1.00);
    assert_eq!(h1, h2);

    let mock = MockTtsProvider::new("en_us_af_heart");
    let cached = CachedTtsProvider::new(mock, cache, AudioFormat::Wav);

    let req = TtsSynthesisRequest {
        text: "Should you seek Malenia’s Blade".to_string(),
        voice_key: String::new(),
        speech_rate: 1.0,
    };

    let expected_path = cached.cached_path_for(&req);
    assert!(expected_path
        .to_string_lossy()
        .contains("media/audio/en_us_af_heart/"));
    assert!(expected_path.to_string_lossy().ends_with(".wav"));

    let clip1 = cached.synthesize(&req).await.unwrap();
    assert!(expected_path.is_file());
    assert_eq!(&clip1.bytes[0..4], b"RIFF");
    assert_eq!(&clip1.bytes[8..12], b"WAVE");
    assert!(clip1.duration_ms.unwrap_or(0) > 100);
    assert_eq!(cached.inner().synthesis_count(), 1);

    // Second synthesis with equivalent whitespace/ASCII quote hits disk cache directly
    let req2 = TtsSynthesisRequest {
        text: "  Should  you seek Malenia's Blade ".to_string(),
        voice_key: String::new(),
        speech_rate: 1.0,
    };
    let clip2 = cached.synthesize(&req2).await.unwrap();
    assert_eq!(clip1.bytes, clip2.bytes);
    assert_eq!(cached.inner().synthesis_count(), 1);

    // Verify real espeak-ng CLI synthesis if installed on host
    let espeak = EspeakNgTtsProvider::default();
    if espeak.is_available() {
        let wav_clip = espeak
            .synthesize(&TtsSynthesisRequest {
                text: "ward off the creeping blight".to_string(),
                voice_key: "espeak_en_us".to_string(),
                speech_rate: 1.0,
            })
            .await
            .expect("espeak-ng CLI synthesis succeeds");
        assert_eq!(&wav_clip.bytes[0..4], b"RIFF");
        assert_eq!(&wav_clip.bytes[8..12], b"WAVE");
        assert!(wav_clip.duration_ms.unwrap_or(0) > 200);
    }

    // Verify OpenAI TTS provider request formatting offline
    let openai_tts = OpenAiTtsProvider::new(OpenAiTtsConfig {
        endpoint: "https://api.openai.com/v1".to_string(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        openai_tts.resolved_endpoint_url(),
        "https://api.openai.com/v1/audio/speech"
    );
    let body = openai_tts.build_request_body(&req2);
    assert_eq!(body["response_format"], "opus");
    assert_eq!(body["input"], "Should you seek Malenia's Blade");
}

#[test]
fn test_offline_lookup_latency_under_30ms_budget() {
    let store = shared_store();
    let cases = [
        ("The tarnished knight had slain the beast.", "slain"),
        ("The curse was wrought in ashes.", "wrought"),
        ("Beset by wraiths, the knight stood firm.", "Beset"),
        ("He raised his talisman to ward the foul curse off.", "ward"),
        ("The mage cast a spell.", "cast"),
        ("Draw your bow before the ambush.", "bow"),
        ("I read the ancient tome yesterday.", "read"),
        ("Parry grants +25% Poise Damage on cooldown.", "cooldown"),
        (
            "Should you seek Malenia's Blade, heed my warning.",
            "Malenia's",
        ),
        ("Seldom have I witnessed such reckless valor.", "valor"),
    ];

    // Warm up SQLite mmap pages once before measuring
    for (s, w) in &cases {
        let _ = store
            .lookup_in_sentence(s, char_span_of(s, w), 4.2, None)
            .unwrap();
    }

    let mut samples_ms = Vec::with_capacity(200);
    for round in 0..20 {
        for (s, w) in &cases {
            let span = char_span_of(s, w);
            let t0 = Instant::now();
            let res = store
                .lookup_in_sentence(s, span, 4.2, Some("elden-ring"))
                .unwrap();
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            assert!(!res.surface.is_empty());
            samples_ms.push(elapsed_ms);
            let _ = round;
        }
    }

    samples_ms.sort_by(|a, b| a.total_cmp(b));
    let mean_ms = samples_ms.iter().sum::<f64>() / samples_ms.len() as f64;
    let p95_ms = samples_ms[((samples_ms.len() as f64) * 0.95) as usize];
    let max_ms = *samples_ms.last().unwrap();

    eprintln!(
        "lexigame-nlp lookup benchmark (N={}): mean={mean_ms:.3} ms, p95={p95_ms:.3} ms, max={max_ms:.3} ms",
        samples_ms.len()
    );

    assert!(
        max_ms < 30.0,
        "lookup exceeded <30 ms budget: max={max_ms:.3} ms (p95={p95_ms:.3} ms)"
    );
    assert!(
        p95_ms < 10.0,
        "p95 lookup should stay well under 10 ms: p95={p95_ms:.3} ms"
    );
}
