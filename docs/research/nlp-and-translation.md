# LexiGame — NLP, Morphological Analysis, Context-Aware Translation & Dual-Coding TTS Specification

> **Scope**: Cross-platform (Linux + Windows 10/11) NLP pipeline for instant offline word/phrase lookup (<30 ms), hybrid local/cloud sentence-pattern translation ("句式拆解"), and Dual-Coding TTS pronunciation.
> **Design Target**: Compatible with either a **Rust-core architecture** (e.g., Tauri v2 backend) or a **Rust + Python NLP sidecar** hybrid, with explicit interfaces to OCR (bounding-box word/span tokens) and SLA/FSRS memory scheduling.

---

## 1. Architecture Overview & Dual-Speed Pipeline

Real-time game reading demands two distinct latency tiers so gameplay flow is never interrupted:

```
OCR Text + Word/Char Spans + Rolling Game Context (prev 3–5 lines, game profile)
   │
   ├──► [Tier 1: Instant Offline Word & MWE Layer]  (< 30 ms end-to-end, 0 network)
   │       1. Unicode & OCR artifact normalization (curly quotes, hyphen-joins, ligatures)
   │       2. Aho-Corasick longest-match scan (gaming slang, phrasal verbs, idioms, MWEs)
   │       3. Contextual POS disambiguation (averaged perceptron / spaCy)
   │       4. Inflection → Lemma resolution (ECDICT exchange reverse-index / LemmInflect)
   │       5. SQLite/FST dictionary + Zipf/BNC/COCA frequency + Proper-noun heuristic
   │       └─► Instant Floating Card: Lemma, IPA, POS, Chinese glosses, Zipf/i+1 badge, Audio trigger
   │
   └──► [Tier 2: Sentence-Pattern & Context Translation Layer]  (200 ms – 3 s async)
           ├── Cache Hit (SQLite normalized_sentence + context_hash) ──► < 2 ms
           ├── Mode A: Local/Cloud LLM with Constrained JSON Schema
           │     (llama.cpp GBNF / Ollama format / OpenAI strict / Gemini responseSchema)
           └── Mode B: Fast NMT + Deterministic Syntactic Analyzer
                 (CTranslate2 Opus-MT / Argos / DeepL  +  spaCy/UDPipe clause extractor)
                 └─► Structured Breakdown Card ("句式拆解": idiomatic ZH, literal map,
                     main/subordinate clauses, tense/aspect/mood, collocations, i+1 notes)
```

---

## 2. Layer 1: Offline-First Instant Word & Morphology Layer (< 30 ms)

### 2.1 Open Dataset Evaluation

| Dataset / Lexicon | Entries / Size | License | Strengths for LexiGame | Gaps & Mitigation |
| :--- | :--- | :--- | :--- | :--- |
| **ECDICT** (`skywind3000/ECDICT`) | ~770k–780k core entries (`ecdict.csv`; SQLite ~180–250 MB indexed) | **MIT** | Native EN→ZH translations, phonetic/IPA, `pos` distribution, `collins` (0–5), `oxford` (3000 flag), `tag` (`zk/gk/cet4/cet6/toefl/ielts/gre`), `bnc` & `frq` frequency ranks, and `exchange` inflection tags. | Some archaic/gaming slang absent; `phonetic` lacks explicit US/UK split on some entries. Supplement with Kaikki + CMUdict/ipa-dict. |
| **Open English WordNet (OEWN)** | ~160k+ lemmas / ~120k synsets (~11 MB `.xml.gz`; ~100 MB SQLite) | **CC-BY 4.0** | Clean English semantic relations (synsets, hypernyms, domain tags, usage examples) for English-English disambiguation and Cloze distractor generation. | No Chinese definitions; pair with ECDICT for bilingual lookup. |
| **Kaikki.org / Wiktextract** (English Wiktionary JSONL) | ~2.9 GB `.gz` (~24.8 GB raw); filtered English subset ~2.7 GB | **CC-BY-SA 3.0** | Rich `topics`/`tags` (`"gaming"`, `"video games"`, `"RPG"`, `"archaic"`, `"slang"`), US/UK IPA, phrasal verbs, idioms, etymology. | Too large to ship raw; **pre-compile at build time** into a compact ~15–25 MB SQLite table covering gaming/slang/archaic/phrasal-verb entries not in ECDICT. |
| **CMUdict** (`v0.7b`) + **`ipa-dict`** (`open-dict-data/ipa-dict`) | CMUdict: 134k+ words (~1–3 MB); `ipa-dict`: MIT `en_US`/`en_UK` wordlists | **BSD-style** (CMUdict) / **MIT** (`ipa-dict`) | Authoritative US/UK pronunciation fallback when ECDICT `phonetic` is missing or ambiguous (e.g., heteronyms like *read*, *lead*, *bow*, *wound*). | CMUdict uses ARPABET (map to IPA deterministically); heteronyms require POS tag (`lead/NN` vs `lead/VB`). |
| **SUBTLEX-US** (Brysbaert & New 2009; Zipf: van Heuven et al. 2014) | ~74k word forms (~2–4 MB TSV) | **CC-BY-SA** | Spoken/dialogue frequency from film & TV subtitles—matches **game dialogue & voice-acted subtitles** far better than written-news corpora. Provides the **Zipf scale** ($\log_{10}(\text{fpm}) + 3$, 1–7). | Limited to ~74k surface forms; combine with ECDICT `bnc` and `frq` ranks for rare/literary words. |
| **`wordfreq`** (LuminosoInsight) | Multi-corpus Zipf scores | **Apache 2.0** (code) / **CC-BY-SA 4.0** (data) | Convenient Python Zipf lookup (`zipf_frequency(word, 'en')`). | **Sunsetted**: dataset frozen around ~2021 web snapshot. Prefer pre-baked SUBTLEX-US + ECDICT `bnc`/`frq` table in SQLite so Rust & Python share identical deterministic values. |

### 2.2 Lemmatization, Inflection & POS Disambiguation Evaluation

Pure stemmers (e.g., Snowball) **fail SLA requirements**: `"slain"` stays `"slain"` instead of `"slay"`, `"better"` stays `"better"` instead of `"good"`, `"wrought"` fails to resolve, and `"flies"` becomes non-word `"fli"`. Learners must be linked to the canonical dictionary headword (**lemma**) and its exact grammatical form in context.

| Library / Crate | Stack | Accuracy / Behavior | Latency (per sentence) | Size / Footprint | Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`rust-stemmers`** | Rust | Algorithmic Snowball suffix-stripping only; fails irregulars & non-word stems. | < 0.05 ms | < 200 KB | **Reject** as primary lemma resolver (only acceptable as last-resort fuzzy fallback). |
| **ECDICT `exchange` Reverse-Index + Inflection Table** | Rust (`rusqlite` / `fst`) or Python | Deterministic mapping of `p`/`d`/`i`/`3`/`s`/`r`/`t` → `0:<lemma>` (e.g., `slain` → `0:slay/1:d`). Handles irregular English morphology in O(1). | **< 0.1 ms** | ~5–8 MB in `fst` or SQLite index | **Required Core** for O(1) surface-to-lemma resolution in both Rust and Python. |
| **`LemmInflect`** (`bjascob/LemmInflect`) | Python | **~95.6% overall** on AGID (~119k test cases: 96.1% verbs, 95.4% nouns, 93.9% adj/adv); MIT license. Uses NIH SPECIALIST Lexicon + OOV classifier. | ~42 µs / lemma (~0.6 ms / 15-word sentence) | ~5 MB | **Best Python lemmatizer/inflector**; also export its AGID/SPECIALIST lemma table at build time to enrich the Rust `fst`/SQLite inflection map! |
| **`postagger.rs`** (`shubham0204/postagger.rs`) | Rust | Pure Rust port of NLTK's Averaged Perceptron POS tagger (**~96–97% Penn Treebank accuracy**; Apache-2.0). Disambiguates `"cast"` (`VBD`/`VBN`/`VB` vs `NN`), `"bow"`, `"wound"`. | **< 0.5 ms** / sentence | ~6–10 MB weights | **Best Pure-Rust POS Tagger** when zero Python runtime is desired. |
| **`spaCy` (`en_core_web_sm`)** | Python (Cython) | Joint tokenizer + POS + **dependency parser (UAS ~91.8%, LAS ~89.9%)** + NER; MIT license. | ~1–4 ms / sentence (5,000–10,000+ WPS CPU) | ~12–15 MB model (+ Python env, ~80–150 MB RAM) | **Best Offline Syntactic Parser** if Python sidecar is present (also powers deterministic clause breakdown & proper-noun detection). |
| **`NLTK` (`WordNetLemmatizer` + `averaged_perceptron_tagger`)** | Python | ~96–97% POS accuracy; WordNet lemmatizer is weaker than `LemmInflect` on OOV & requires manual PTB→WN tag mapping. | ~2–8 ms / sentence | ~10–30 MB corpora | Superseded by `LemmInflect` + `spaCy` or Rust `postagger.rs`. |

#### Solving Hard Game-Text Morphology Cases
1. **Irregular & Archaic Forms (`"slain"`, `"forborne"`, `"besought"`, `"wrought"`, `"smitten"`)**:
   - Step 1: Normalize lowercase + strip enclosing punctuation.
   - Step 2: Query `(surface_form, coarse_pos)` in the pre-compiled `inflection_map` (merged from **ECDICT `exchange`** + **LemmInflect/AGID** + **archaic/literary table** for `thou/thee/thy/thine/art/hast/doth/wert/prithee/betwixt`).
   - Example: `"slain"` resolves directly to `{ lemma: "slay", pos: "VERB", tag: "VBN", form_note: "past participle of slay" }`.
2. **POS & Homograph Disambiguation (`"cast"`, `"ward"`, `"charge"`, `"buff"`, `"parry"`, `"tear"`)**:
   - Run contextual POS tagging over the **full visible sentence/line** (never on an isolated clicked word!).
   - Example: *"The mage **cast** a spell"* → `cast` tagged `VBD` (past tense of `cast`, verb definitions prioritized). *"A **cast** iron key"* / *"A sprawling **cast** of characters"* → `cast` tagged `NN`/`JJ` (noun/adj definitions prioritized).
   - Map Penn Treebank POS (`NN*`→`n`, `VB*`→`v`, `JJ*`→`a`, `RB*`→`r`) to filter and rank ECDICT/WordNet definitions and select matching IPA (e.g., `read/VBP` `/riːd/` vs `read/VBD` `/rɛd/`, `bow/NN` weapon `/boʊ/` vs `bow/VB` `/baʊ/`).
3. **Proper-Noun & Fantasy-Lore Filtering** (coordination with `learning-science.md` to avoid polluting FSRS decks with fake names):
   - Classify an unknown/capitalized token via a 4-signal heuristic:
     1. **Dictionary hit check**: Does lowercased lemma exist in ECDICT (with `bnc > 0` or `frq > 0`) or WordNet? *(Distinguishes real archaic/literary words like `"Tarnished"`, `"Forsaken"`, `"Maidenless"` from invented names like `"Malenia"`, `"Aetherium"`).*
     2. **Title-case mid-sentence / NER signal**: Capitalized when not at sentence start (and not `I`), or tagged `NNP`/`PROPN` by POS tagger / `PERSON`/`LOC`/`ORG` by spaCy NER.
     3. **OCR context cue**: Preceded by honorifics/titles (`Lord`, `Lady`, `Sir`, `King`, `Patch`, `Act`) or inside dialogue speaker labels (`"Kael:"`).
     4. **Action**: Display a subtle `"Proper Noun / Lore Term (Excluded from i+1 queue by default)"` tag with 1-click user override if they want to save lore vocabulary.

### 2.3 Game Slang, Idioms & Multi-Word Expression (MWE) Lexicon

Single-word click lookup fails when a player clicks inside *"ward off"*, *"aggro range"*, *"glass cannon"*, or *"take with a grain of salt"*.

* **Lexicon Sources (Curated at Build Time)**:
  1. **Kaikki / Wiktionary Extracted Subset**: Filter English Wiktextract JSONL where `topics` or `categories` match `{"video games", "gaming", "role-playing games", "slang", "idioms", "phrasal verbs"}` (~15k–30k clean entries, CC-BY-SA 3.0).
  2. **ECDICT Phrase Entries**: Multi-word entries in ECDICT (`word LIKE '% %'`, ~80k+ idioms/collocations/phrasal verbs, MIT).
  3. **Domain-Curated Core Gaming Glossary (`gaming_slang.json`, ~1,500–3,000 entries)**: Covers RPG/MMO/MOBA/FPS/Roguelike terms (*aggro, proc, nerf, buff, cooldown, DPS, DoT, HoT, AoE, CC, kiting, lore, hitbox, hurtbox, i-frames, RNG, gank, smurf, tilted, meta, wipe, softlock, respawn, aggro range, glass cannon, min-max, tether, stagger, poise, parry window*).
  4. **User Custom / Per-Game Glossary Table**: Allows importing community/game-specific term sheets (e.g., *Elden Ring*, *Path of Exile*, *Valorant*) stored in local SQLite.
* **Fast Matching Engine**:
  - Build a **case-insensitive Aho-Corasick automaton** (`aho-corasick` crate in Rust with `MatchKind::LeftmostLongest`, or `pyahocorasick` in Python) over all MWEs + phrasal verbs + gaming slang with word-boundary validation.
  - Also run **separable phrasal-verb windowing** (up to 3 intervening tokens, e.g., *"cast [the curse] aside"* → matches `cast aside`) on the POS-tagged token stream.
  - When a user clicks token $i$ in the overlay, LexiGame returns **both** the single-word entry AND any overlapping MWE/phrasal-verb match spanning token $i$ so the user can toggle with one click.

### 2.4 Concrete SQLite Schema (`lexicon.db`) & < 30 ms Latency Budget

```sql
-- Core read-only dictionary database (built at build/CI time, SQLite WAL + mmap_size=268435456)
CREATE TABLE entries (
    id              INTEGER PRIMARY KEY,
    word            TEXT NOT NULL COLLATE NOCASE,
    word_lower      TEXT NOT NULL,
    ipa_us          TEXT,
    ipa_uk          TEXT,
    pos_dist        TEXT,        -- e.g. "v:65/n:35" from ECDICT
    definition_en   TEXT,        -- concise English glosses (ECDICT + OEWN)
    translation_zh  TEXT NOT NULL,
    collins         INTEGER DEFAULT 0, -- 0..5
    oxford          INTEGER DEFAULT 0, -- 1 if Oxford 3000/5000 core
    tags            TEXT,        -- space-separated: "cet4 cet6 toefl gaming archaic"
    bnc_rank        INTEGER DEFAULT 0, -- 0 = unranked; smaller = more frequent
    frq_rank        INTEGER DEFAULT 0, -- COCA/contemporary rank
    subtlex_zipf    REAL,        -- 1.0..7.0 (van Heuven et al. Zipf scale)
    exchange        TEXT,        -- ECDICT raw exchange string
    is_gaming_slang INTEGER DEFAULT 0,
    source_flags    INTEGER DEFAULT 1  -- bitmask: 1=ECDICT, 2=Kaikki, 4=OEWN, 8=GameLex
);
CREATE INDEX idx_entries_lower ON entries(word_lower);

-- Pre-expanded O(1) inflection -> lemma lookup table (built from ECDICT exchange + LemmInflect/AGID)
CREATE TABLE inflections (
    surface_lower   TEXT NOT NULL,
    coarse_pos      TEXT NOT NULL, -- 'VERB','NOUN','ADJ','ADV','ANY'
    lemma_lower     TEXT NOT NULL,
    morph_tag       TEXT NOT NULL, -- 'VBD','VBN','VBG','VBZ','NNS','JJR','JJS','ARCHAIC'
    PRIMARY KEY (surface_lower, coarse_pos, lemma_lower)
);
CREATE INDEX idx_infl_surface ON inflections(surface_lower);

-- Multi-word expressions, phrasal verbs, idioms, gaming slang
CREATE TABLE mwe_lexicon (
    id              INTEGER PRIMARY KEY,
    phrase_lower    TEXT NOT NULL UNIQUE, -- normalized lowercase ("ward off", "aggro range")
    category        TEXT NOT NULL,        -- 'gaming_slang' | 'phrasal_verb' | 'idiom' | 'collocation'
    separable       INTEGER DEFAULT 0,    -- 1 for separable phrasal verbs ("cast ... aside")
    pos             TEXT,
    ipa_us          TEXT,
    translation_zh  TEXT NOT NULL,
    explanation_zh  TEXT,                 -- pragmatic/gaming nuance
    example_en      TEXT,
    tags            TEXT                  -- e.g. "rpg moba"
);

-- G2P / Fallback pronunciation table (merged CMUdict + ipa-dict for missing entries/heteronyms)
CREATE TABLE ipa_overrides (
    word_lower      TEXT NOT NULL,
    coarse_pos      TEXT NOT NULL DEFAULT 'ANY',
    ipa_us          TEXT,
    ipa_uk          TEXT,
    PRIMARY KEY (word_lower, coarse_pos)
);
```

#### Lookup API Contract (OCR Token Click → Lookup Response)

```json
// Request (from Overlay UI / OCR selection)
{
  "sentence": "The tarnished knight had slain the beast to draw aggro off the mage.",
  "clicked_char_span": [27, 32],
  "user_vocab_zipf_threshold": 4.2,
  "game_profile_id": "elden-ring"
}
```

```json
// Response (< 30 ms offline)
{
  "latency_ms": 2.4,
  "surface": "slain",
  "lemma": "slay",
  "contextual_pos": "VERB",
  "morph_tag": "VBN",
  "morph_note": "Past participle of 'slay' (slay / slew / slain)",
  "ipa_us": "/sleɪn/",
  "lemma_ipa_us": "/sleɪ/",
  "definitions": [
    { "pos": "v", "zh": "杀死，屠戮（尤指在战斗中或文学/奇幻语境）", "en": "kill (a person or animal) in a violent way" }
  ],
  "frequency": {
    "subtlex_zipf": 3.18,
    "bnc_rank": 6420,
    "frq_rank": 7150,
    "collins": 2,
    "oxford_core": false,
    "tags": ["ielts", "gre", "literary"]
  },
  "classification": {
    "is_proper_noun": false,
    "is_gaming_slang": false,
    "i_plus_1_status": "target_i_plus_1"
  },
  "overlapping_mwes": [],
  "tts_cache_key": "en_us_af_heart:slain"
}
```

#### Verified CPU Latency Budget (< 30 ms Target)

| Pipeline Stage | Pure Rust Core (`postagger.rs` + `aho-corasick` + `rusqlite` mmap) | Rust + Python Sidecar (`spaCy en_core_web_sm` + `LemmInflect`) |
| :--- | :--- | :--- |
| 1. IPC / JSON Parse & Text Normalization | ~0.1 ms | ~1.5–3.0 ms (local UDS/named pipe or loopback HTTP) |
| 2. Aho-Corasick MWE & Slang Scan | ~0.05 ms | ~0.1 ms (`pyahocorasick`) |
| 3. Contextual POS Tagging (15–30 word sentence) | ~0.4 ms (`postagger.rs`) | ~1.5–4.0 ms (`spaCy en_core_web_sm`) |
| 4. Inflection → Lemma Resolution | ~0.05 ms (in-memory `fst` / SQLite mmap) | ~0.3 ms (`LemmInflect`) |
| 5. Dictionary, IPA & Frequency Lookup + Proper-Noun Check | ~0.2–0.6 ms (SQLite prepared stmt + mmap) | ~0.4–0.8 ms (SQLite prepared stmt) |
| 6. Response Serialization | ~0.1 ms | ~0.3 ms |
| **Total End-to-End** | **~1.0 – 1.5 ms** (20x headroom under 30 ms) | **~4.5 – 8.5 ms** (3.5x+ headroom under 30 ms) |

> **Recommendation**: Use **Pure Rust** (`postagger.rs` + `aho-corasick` + `fst` + `rusqlite`) as the Tier-1 Lookup Engine if the app shell is Tauri/Rust (guaranteed ~1.5 ms cold/warm, zero Python distribution bloat). If a Python sidecar is already bundled for local OCR (e.g., RapidOCR/PaddleOCR) or Argos/CTranslate2, running `spaCy en_core_web_sm` + `LemmInflect` inside that persistent warm daemon still stays comfortably under **10 ms** (never spawn Python per click!).

---

## 3. Layer 2: Sentence-Pattern & Context-Aware Translation

### 3.1 Hybrid Provider Matrix (Offline & Cloud)

| Backend | Type | Size / Hardware Req | Speed (15–25 word sentence) | Structured JSON (`句式拆解`) Capability | License / Key Constraints |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **CTranslate2 (`ctranslate2` / Rust `ct2rs`) + `Helsinki-NLP/opus-mt-en-zh`** | Offline NMT | ~50–200 MB quantized INT8; **< 500 MB RAM**, CPU-only | **60–180 ms** on CPU | **None natively** (string-to-string only). Must pair with **spaCy `en_core_web_sm` / UDPipe** for deterministic clause tree. | **MIT** (CTranslate2/Argos), **CC-BY 4.0 / Apache 2.0** (Opus-MT weights). |
| **Argos Translate** (`argos-translate`) | Offline NMT | Wraps CTranslate2 + SentencePiece in `.argosmodel` (~100–200 MB) | ~100–250 ms on CPU | **None natively** (same pairing requirement as CTranslate2). | **MIT**. Easy Python packaging, redundant if `ct2rs` or `ctranslate2` is used directly. |
| **Local SLM via `llama.cpp` (`llama-cpp-2` Rust / `llama-server`) or Ollama** | Offline Generative LLM | **Qwen2.5-3B-Instruct (Q4_K_M)**: ~2.1 GB disk/RAM; **Qwen2.5-7B / Qwen3-4B (Q4_K_M)**: ~2.6–4.7 GB | CPU RAM-bandwidth bound: ~19–38 tok/s (DDR4/5 dual-ch) on 3B → **~3–8 s** for 150-token JSON; **~0.5–1.5 s** on 6–8 GB GPU (Vulkan/CUDA) | **100% Syntax-Guaranteed** via `llama.cpp` **`json-schema-to-grammar.cpp` (GBNF)** or Ollama `format: <json_schema>`. | **Apache 2.0** (Qwen2.5/3B/7B) / **MIT** (`llama.cpp`, Ollama). *Note: Sub-1.5B models frequently degrade Chinese syntactic accuracy under strict schema.* |
| **OpenAI-Compatible Cloud API** (OpenAI, DeepSeek, Groq, OpenRouter, vLLM) | Online LLM | 0 local footprint; API key | **0.6 – 2.5 s** | **100% Syntax-Guaranteed** via `"response_format": { "type": "json_schema", "json_schema": { "strict": true, ... } }`. | **Strict mode invariants**: every object MUST have `"additionalProperties": false`, every key in `properties` MUST be in `required`, optional fields MUST use `["string", "null"]`. |
| **Google Gemini API** (`gemini-2.5-flash` / `flash-lite`) | Online LLM | 0 local footprint; API key | **0.5 – 1.8 s** | **100% Syntax-Guaranteed** via `generationConfig.responseMimeType: "application/json"` + `responseSchema`. | Uses OpenAPI-3.0 schema subset; normalize out OpenAI-specific `additionalProperties: false` before sending. |
| **DeepL API** (`/v2/translate`) | Online NMT | 0 local footprint; API key | **150 – 400 ms** | **None natively** (translation + `detected_source_language` only). Pair with local spaCy/UDPipe clause analyzer. | Supports `context` param (surrounding plain text **not billed**, max 128 KiB request; **not** a prompt instruction field) and `glossary_id` (requires explicit `source_lang`, max 10 MB/glossary, 1024 UTF-8 bytes/entry, no tabs/newlines). |

### 3.2 Two-Tier Graceful Degradation Strategy

1. **Full Generative Mode** (Cloud OpenAI/Gemini/DeepSeek OR Local GPU/Fast CPU `Qwen2.5-3B+` with GBNF):
   - Generates the complete unified JSON payload (idiomatic translation + literal structural mapping + syntactic breakdown + collocations + `i+1` notes) in one constrained call.
   - Because GBNF / `strict: true` eliminates markdown prose and invalid tokens, token output stays compact (~120–220 tokens).
2. **Low-Resource / Instant Offline Fallback Mode** (CPU-only laptops, or instant preview while LLM streams):
   - **Step A (~100 ms)**: Run `CTranslate2` (`opus-mt-en-zh` INT8) or DeepL (if configured) to show `idiomatic_zh` immediately.
   - **Step B (~5 ms)**: Run `spaCy en_core_web_sm` (or UDPipe C++) dependency parse to deterministically extract:
     - Root predicate (`ROOT`), subject (`nsubj`/`nsubjpass`), object (`dobj`/`attr`), relative clauses (`relcl`), adverbial clauses (`advcl` + `mark` subordinator), participial modifiers (`acl`), passive voice (`auxpass`), tense/aspect heuristics from `tag_` (`VBD`/`VBN`/`VBG`/`MD`), and prepositional chunks.
   - **Step C**: Render a clean structural clause tree ("句式骨架") immediately without waiting for an LLM, and display a subtle badge indicating deterministic parse mode (`"离线句法解析"` vs `"AI语境精解"`).

### 3.3 Strict Context-Aware Translation & Syntactic Breakdown JSON Schema

This canonical schema is designed to remain **100% compatible with OpenAI `strict: true`** (all objects declare `additionalProperties: false` and list all keys in `required`; nullable unions represent optional fields) while cleanly translating to `llama.cpp` GBNF (`json-schema-to-grammar`) and Gemini `responseSchema` (via a 10-line schema normalizer stripping `additionalProperties` and converting `["T","null"]` → `{type: "T", nullable: true}`):

```json
{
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
      "description": "Ordered chunk-by-chunk mapping from English surface phrases to literal Chinese structural glosses.",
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
            "enum": ["subject", "predicate", "object", "complement", "adverbial", "modifier", "clause_marker", "interjection"]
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
        "sentence_pattern_zh": {
          "type": "string",
          "description": "Concise Chinese summary of the sentence skeleton, e.g. '主从复合句：主句 + had done过去完成时 + 不定式表目的'."
        },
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
                "enum": ["relative", "adverbial", "noun", "participial", "infinitive", "appositive", "conditional"]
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
            "mood": { "type": "string", "enum": ["indicative", "imperative", "subjunctive", "conditional", "archaic_modal"] },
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
                "enum": ["inversion", "ellipsis", "cleft", "subjunctive", "archaic_syntax", "passive_participle", "fronting", "none"]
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
      "description": "Targeted learning insights calibrated to the learner's vocabulary level (excluding known high-freq words and pure proper nouns).",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["target_item", "item_type", "why_here_zh", "register_tag", "cloze_hint_en"],
        "properties": {
          "target_item": { "type": "string" },
          "item_type": { "type": "string", "enum": ["vocabulary", "grammar_pattern", "pragmatic_register"] },
          "why_here_zh": { "type": "string" },
          "register_tag": { "type": "string", "enum": ["everyday", "literary_archaic", "gaming_slang", "formal", "colloquial"] },
          "cloze_hint_en": {
            "type": ["string", "null"],
            "description": "Original sentence with target_item masked as '____' for FSRS retrieval card seeding."
          }
        }
      }
    }
  }
}
```

### 3.4 Context Injection & Translation Cache

To translate dialogue accurately without hallucinations or sluggish latency:
* **Context Payload Passed to LLM**:
  1. `game_profile`: e.g., `"genre": "Dark Fantasy Action RPG", "register": "archaic/solemn"` or `"genre": "Competitive FPS", "register": "colloquial/callouts"`.
  2. `preceding_lines` (rolling ring buffer of the last **3–5 subtitle segments** with timestamps within 60s) — resolves anaphora (*"he"*, *"it"*, *"that ward"*).
  3. `tier1_anchors`: Pre-extracted from Layer 1 (`known_gaming_terms`, `proper_nouns_do_not_translate`, `target_i_plus_1_words` based on user's Zipf threshold) so the LLM **respects verified lexicon facts** instead of guessing proper nouns or missing gaming slang.
* **SQLite Cache Table (`translation_cache`)**:
  ```sql
  CREATE TABLE translation_cache (
      cache_key       TEXT PRIMARY KEY, -- sha256(norm_text | prev_3_hash | game_profile | user_level_band | provider_id | schema_v)
      source_text     TEXT NOT NULL,
      provider_id     TEXT NOT NULL,
      payload_json    TEXT NOT NULL,
      created_at      INTEGER NOT NULL,
      hit_count       INTEGER DEFAULT 1
  );
  ```

---

## 4. Layer 3: Cross-Platform TTS Audio for Dual Coding

Dual Coding (Paivio) requires pairing **orthography + visual game screenshot + spoken audio** with near-zero playback friction and zero disruption to game sound.

### 4.1 TTS Engine Evaluation

| Engine | Platforms | Model Size & License | CPU Latency / RTF | Naturalness & Prosody | Engineering & Legal Assessment |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Kokoro-82M** (`sherpa-onnx` / `kokoro-onnx` / `tts-rs`) | Linux + Windows | **Apache 2.0** weights (`~80–114 MB` INT8, `~163 MB` FP16, `~326 MB` FP32 + `voices.bin` ~28–53 MB; `sherpa-onnx` int8 bundle ~135 MB) | CPU RTF **~0.51–0.69** (~1.5–1.9x faster than real-time). *Requires explicit ONNX `intra_op_num_threads` tuning!* | **Near-commercial** (StyleTTS2 + ISTFTNet); supports US (`af_heart`, `am_adam`) & UK (`bf_emma`, `bm_george`) accents. | **Best Offline High-Quality Engine**. Note: if using `espeak-ng` phonemization data vs `misaki` (Apache 2.0), isolate or keep GPL-safe boundaries (see §4.2). |
| **Piper TTS** (`rhasspy/piper` / `piper-rs` / `sherpa-onnx`) | Linux + Windows | **MIT** code/models; **~20–60 MB** per standard voice (up to ~150 MB high) | CPU RTF **~0.12–0.35** (3x–8x faster than real-time); very low TTFA | Good, clean, slight VITS synthetic cadence compared to Kokoro. | **Best Ultra-Lightweight Offline Engine** for low-end CPUs/handhelds (Steam Deck / older laptops). *Warning: relies on `espeak-ng` (GPLv3+).* |
| **Windows Native: WinRT `SpeechSynthesizer` (OneCore)** vs **SAPI 5** | Windows 10/11 only | 0 MB bundled (OS built-in offline voices) | **< 40 ms** | OneCore voices (*David/Zira/Natural* packs) are clear; SAPI 5 `* Desktop` voices sound dated. | **Zero-footprint Windows fallback** via Rust `windows` crate (`Windows.Media.SpeechSynthesis`). OneCore and SAPI 5 voice pools are isolated; prefer WinRT OneCore first. |
| **Linux Native: `eSpeak-NG` / `Speech Dispatcher`** | Linux only | ~10 MB (`espeak-ng` **GPLv3+**); system `speechd` | **< 10 ms** | Robotic formant synthesis; useful only as emergency fallback. | Invoke via CLI (`spd-say` / `espeak-ng`) or `tts` Rust crate (`speech-dispatcher`) — **never statically link GPLv3 `espeak-ng`** into proprietary/MIT binaries. |
| **Cloud TTS (OpenAI `/v1/audio/speech` / Azure Speech SDK)** | Linux + Windows | 0 local footprint; API key | ~250–600 ms (0 ms once cached!) | Top-tier studio naturalness. | Ideal **optional cloud upgrade** paired with permanent local disk audio cache. |
| **`edge-tts`** (`speech.platform.bing.com` WebSocket) | Linux + Windows | 0 local footprint | ~300–700 ms | Very high (Edge neural voices). | **Do NOT use as core/bundled engine**: reverse-engineered unofficial endpoint requiring rotating **`Sec-MS-GEC` tokens** (breaks abruptly with HTTP 403) and violates Microsoft consumer TOS. At most an unsupported user-supplied external script hook. |

### 4.2 Licensing & Phonemizer Hygiene (`espeak-ng` GPLv3+ Boundary)

* `espeak-ng` is licensed under **GPLv3+**. Linking `espeak-rs` or `libespeak-ng` statically/directly inside an MIT/Apache desktop binary can trigger GPLv3 compliance obligations.
* **Clean Solution**:
  1. For **Kokoro-82M**: Use **`misaki`** (**Apache 2.0** lexicon + neural G2P) + `CMUdict`/`ipa-dict` for English phonemization instead of linking `espeak-ng`, OR delegate to an optional out-of-process/user-installed `espeak-ng` binary via stdin/stdout pipe for OOV fallback.
  2. For **Piper / `sherpa-onnx`**: Check whether the chosen wrapper dynamically links or invokes GPL components; if distributing a closed or MIT-licensed app, run `piper` as an isolated sidecar subprocess (with its own MIT/GPL license notice) rather than statically linking `espeak-ng` into the main UI binary.

### 4.3 Cross-Platform Audio Output & Non-Intrusive Game Coexistence

| Requirement | Linux Implementation | Windows 10/11 Implementation |
| :--- | :--- | :--- |
| **Audio Server / API** | **PipeWire** (native or `pipewire-pulse` socket) → fallback to **PulseAudio** / **ALSA** | **WASAPI Shared Mode** (via `rodio` + `cpal`) — **strictly Shared Mode**; Exclusive Mode will mute or crash concurrent game audio! |
| **Unified Rust Crate** | `rodio` (v0.19+) backed by `cpal` (`OutputStream` + `Sink` queue) | Same `rodio` + `cpal` codebase targeting WASAPI |
| **Playback Ergonomics** | Single `Sink` voice channel: clicking a new word calls `sink.stop()` immediately to prevent overlapping echo; independent LexiGame volume slider (default 85%); optional 0.8x slow-playback toggle for difficult words. | Same; register clean Windows audio session name (`"LexiGame Companion"`) so users can adjust it independently in Windows Volume Mixer (`sndvol` / Game Bar). |
| **CPU Contention Guard** | Pin Kokoro/Piper ONNX Runtime `intra_op_num_threads` to `min(4, physical_cores / 2)` and run at low/normal thread priority so game frame times (1% lows) never stutter when synthesizing speech. | Same ONNX thread cap (`2–4` threads) + `THREAD_PRIORITY_BELOW_NORMAL` for TTS synthesis worker. |

### 4.4 Content-Addressed Audio Cache (Zero-Latency FSRS Dual-Coding)

Every synthesized word, phrase, or sentence clip is saved as compressed Opus (`.ogg`/`.opus`) or 24 kHz WAV/FLAC in the local cache directory:
* **Linux**: `$XDG_DATA_HOME/lexigame/audio_cache/<prefix>/<sha256>.opus`
* **Windows**: `%LOCALAPPDATA%\LexiGame\audio_cache\<prefix>\<sha256>.opus`
* **Cache Key**: `sha256(normalized_text + "|" + voice_id + "|" + speech_rate)`
* **Result**:
  1. Clicking a high-frequency word or reviewing an FSRS card hits disk cache in **< 5 ms** with **0% CPU TTS inference**.
  2. When exporting or syncing a card (`word + game screenshot + audio + sentence`) to an FSRS/Anki deck, the cached audio clip is copied/referenced directly so offline study decks remain completely self-contained.

---

## 5. Summary of Recommended Defaults

| Layer | Recommended Default Stack | Lightweight / Fallback Option |
| :--- | :--- | :--- |
| **Dictionary & Morphology** | **Pure Rust (`rusqlite` mmap + `fst` + `aho-corasick` + `postagger.rs`)** backed by **ECDICT (MIT)** + **SUBTLEX-US Zipf** + **OEWN** + **Kaikki Gaming/Slang subset** + **CMUdict/`ipa-dict`** *(~1.5 ms)* | **Python warm daemon** (`spaCy en_core_web_sm` + `LemmInflect`) if Python is already bundled for OCR *(~6 ms)* |
| **Sentence Translation & Syntactic Breakdown** | **Configurable Cloud LLM** (OpenAI `strict: true` / DeepSeek / Gemini `responseSchema`) OR **Local `llama.cpp` (`Qwen2.5-3B/7B` Q4_K_M + GBNF)** for full strict-JSON `句式拆解` | **Offline Zero-GPU Fallback**: `CTranslate2` (`opus-mt-en-zh` INT8) or DeepL + `spaCy en_core_web_sm` / UDPipe deterministic clause parser |
| **TTS Audio (Dual Coding)** | **Kokoro-82M INT8 (`sherpa-onnx` + `misaki` G2P)** routed through **`rodio`/`cpal`** (PipeWire on Linux, WASAPI Shared on Windows) + disk Opus cache | **Piper TTS** (low-end CPUs) → **WinRT `SpeechSynthesizer` (OneCore)** on Windows / **`spd-say`/`espeak-ng` CLI** on Linux |
