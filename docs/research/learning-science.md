# LexiGame Pedagogical & Cognitive Science Specification

**Domain:** Second Language Acquisition (SLA), Cognitive Retention & Adaptive Calibration  
**Owner:** `res-sla-pedagogy`  
**Target Product:** LexiGame — Cross-platform (Linux & Windows) real-time floating overlay English-learning companion for any game  
**Dual Mandate:** Help players **deeply understand ("学懂")** authentic in-game English in real time without breaking immersion, and **durably acquire & retain ("学会")** high-value vocabulary and lexical chunks through evidence-based spaced retrieval.

---

## Executive Synthesis: Theory-to-Mechanic Matrix

LexiGame rejects gamified pseudo-science (e.g., "learning styles" myths, brain-hemisphere folklore, or passive word-list cramming). Every learning mechanic in LexiGame is anchored to peer-reviewed SLA or cognitive psychology research and maps directly to a concrete data structure and UI loop:

| Pedagogical Goal | Verified Scientific Foundation | Core Empirical Mechanism | LexiGame Concrete Mechanic & Schema Target |
| :--- | :--- | :--- | :--- |
| **Input Calibration ("学懂")** | Krashen (1982, 1985); Swain (1985); Csikszentmihalyi (1990) | Comprehensible input slightly above current competence ($i+1$), low affective filter, skill-challenge Flow balance | Continuous Zipf-scale IRT proficiency estimator ($\theta_{\text{Zipf}}$) + $<3\text{s}$ non-activating peripheral glance |
| **Coverage & Lore Noise Rejection ("学懂")** | Nation (2006, 2012); Nation & Beglar (2007); van Heuven et al. (2014) | $95\%$ (minimal) to $98\%$ (optimal) lexical coverage; proper nouns excluded from study targets | BNC/COCA + Oxford 3000/5000 + Zipf calibration; multi-stage `lore_filter` + `game_lore_lexicon` |
| **Multi-Word Fluency ("学懂")** | Michael Lewis (1993, 2000) *The Lexical Approach* | Language stored as prefabricated chunks, collocations, and phrasal verbs ("grammaticalised lexis") | Atomic `lexical_items` for `phrasal_verb`, `collocation`, `idiom_frame`, and `gaming_slang`; cross-line drag-select |
| **Clause Comprehension ("学懂")** | Perfetti (2007) *Lexical Quality*; Sweller (1988) *CLT* | Slow lexical decoding starves syntactic parsing in limited working memory | On-demand "句式拆解" (clause/dependency breakdown + literal alignment) reducing extraneous load |
| **Contextual Precision ("学懂")** | Biber & Conrad (2009) *Register*; Grice (1975) *Implicature* | Situational register shifts lexis/grammar; pragmatics disambiguates polysemy | Context-first sense selection, `register_tag`, and pragmatic/irony notes (`pragmatic_note`) |
| **Noticing & Repetition ("学会")** | Schmidt (1990); Webb (2007); Uchihara et al. (2019) | Conscious noticing converts input to intake; $r=.34$ repetition effect moderated by spacing | Subtle stream highlight on $i+1$/due items + `encounter_events` ledger; recurring word ($N \ge 3$) nudge |
| **Depth of Processing ("学会")** | Laufer & Hulstijn (2001) *Involvement Load Hypothesis* | Retention scales with Need + Search + Evaluation index | Gameplay lookup supplies high Need+Search; post-session Cloze + hint generation maximizes Evaluation |
| **Effortful Retrieval ("学会")** | Bjork (1994); Roediger & Karpicke (2006); Finn & Metcalfe (2010) | Retrieval practice + scaffolded hints boost storage strength far beyond restudying | Context-adaptive 4-tier hint disclosure; hint-capped FSRS grading guard in post-session review |
| **Multimodal Memory ("学会")** | Paivio (1971, 1986) *Dual Coding Theory* | Parallel verbal (logogen) + nonverbal/imaginal (imagen) traces create redundant recall paths | `card_contexts` binds orthography + TTS audio + captured game ROI screenshot crop + sentence |
| **Optimal Scheduling ("学会")** | Jarrett Ye (`open-spaced-repetition`, FSRS-4.5/5) vs. Woźniak (1990) | DSR power-law forgetting curve eliminates SM-2 "ease hell" with $20\%\text{–}30\%$ fewer reviews | Local FSRS-5 scheduler (`fsrs-rs` / `py-fsrs` / `ts-fsrs`) with clean `fsrs_review_logs` isolation |
| **Contextual Production ("学会")** | Taylor (1953) *Cloze*; Slamecka & Graf (1978) *Generation Effect* | Active gap completion generates deeper memory traces than passive recognition | Auto-generated Cloze cards from real game lines with multi-context rotation (`reps >= 2`) |

---

## Part I — Theoretical Framework for Comprehension ("学懂")

### 1. Krashen's Input Hypothesis ($i+1$), Affective Filter & Flow Preservation

* **Core Citations:** Krashen, S. D. (1982). *Principles and Practice in Second Language Acquisition* (Pergamon Press); Krashen, S. D., & Terrell, T. D. (1983). *The Natural Approach*; Krashen, S. D. (1985). *Inquiries and Insights*; Swain, M. (1985). "Communicative competence: Some roles of comprehensible input and comprehensible output in its development" (in Gass & Madden, *Input in Second Language Acquisition*, pp. 235–253); Csikszentmihalyi, M. (1990). *Flow: The Psychology of Optimal Experience*.
* **Scientific Claims & Honest Boundaries:**
  1. Krashen's **Input Hypothesis** posits that learners acquire linguistic competence by understanding messages containing structures and lexis slightly beyond their current proficiency ($i+1$), using extralinguistic context and prior knowledge to bridge the $+1$ gap.
  2. Krashen's **Affective Filter Hypothesis** argues that anxiety, boredom, or self-consciousness raises a mental filter that blocks input from becoming acquired competence. Video games naturally lower the affective filter because players possess intrinsic motivation, visual context, and concrete goals.
  3. **Known Scientific Critiques (Addressed Explicitly):** Early SLA critics rightly noted that Krashen left $i$ and $+1$ mathematically undefined, making the formula unfalsifiable without corpus/psychometric operationalization. Furthermore, **Swain (1985)** demonstrated via French immersion studies that comprehensible input *alone* often yields fossilized grammatical accuracy unless supplemented by **pushed output** that forces learners from semantic guessing into syntactic processing.
* **Product Translation:**
  * LexiGame operationalizes $i$ quantitatively as a continuous **Zipf-band proficiency curve** ($\theta_{\text{Zipf}}$) and $+1$ as sentences containing $1\text{–}2$ unknown real-English lexical units within an otherwise intelligible frame ($\ge 88\%\text{–}95\%$ known tokens in short game dialogue; $\ge 95\%\text{–}98\%$ in codex prose).
  * To preserve **Flow (Csikszentmihalyi, 1990)** and avoid raising the **Affective Filter**, LexiGame enforces a **non-activating side companion window** (`<3s` glance latency) with zero forced interruptions during real-time combat or cutscenes, reserving pushed Cloze production (Swain's output mechanism) for voluntary post-session mini-reviews.

---

### 2. Nation's Lexical Coverage, Frequency Bands & Proper-Noun / Fantasy-Lore Filtering

* **Core Citations:** Nation, I. S. P. (2006). "How Large a Vocabulary Is Needed for Reading and Listening?" *The Canadian Modern Language Review*, 63(1), 59–82; Nation, I. S. P., & Beglar, D. (2007). "A vocabulary size test." *The Language Teacher*, 31(7), 9–13; Nation, I. S. P. (2012/2017) BNC/COCA Word Family Lists; van Heuven, W. J. B., Mandera, P., Keuleers, E., & Brysbaert, M. (2014). "SUBTLEX-UK: A new and improved word frequency database for British English." *The Quarterly Journal of Experimental Psychology*, 67(6), 1176–1190; Oxford University Press *Oxford 3000* (CEFR A1–B2) & *Oxford 5000* (CEFR B2–C1).
* **Empirical Findings:**
  * **Coverage Thresholds (Nation, 2006):** Based on BNC corpus analyses, **98% lexical coverage** (roughly 1 unknown word in 50 running tokens) is required for comfortable, unassisted comprehension and reliable contextual guessing; **95% coverage** (1 in 20 unknown) represents the bare minimum threshold for basic comprehension:
    * **Written text (novels, newspapers, lore codices):** ~**8,000–9,000 word families** for 98% coverage; ~**3,000–4,000 word families** for 95% coverage.
    * **Spoken text (dialogue, voice-acted cutscenes):** ~**6,000–7,000 word families** for 98% coverage; ~**2,000–3,000 word families** for 95% coverage.
  * **Standardized Frequency Metric — The Zipf Scale (van Heuven et al., 2014):** Rather than raw per-million counts that skew intuition, LexiGame adopts the logarithmic **Zipf scale** ($1.0\text{–}7.0+$):
    $$\text{Zipf}(w) = \log_{10}(\text{frequency per billion words}) = \log_{10}(\text{frequency per million words}) + 3$$
    * $\text{Zipf} \ge 5.0$: ultra-high-frequency core/function words ($\ge 100$ per million; BNC/COCA 1k).
    * $\text{Zipf} \in [4.0, 5.0)$: high-frequency general vocabulary ($10\text{–}100$ per million; Oxford 3000 / ~1k–3k).
    * $\text{Zipf} \in [3.0, 4.0)$: mid-frequency vocabulary ($1\text{–}10$ per million; Oxford 5000 / ~4k–9k — **primary $i+1$ growth band for B1–C1 gamers**).
    * $\text{Zipf} < 3.0$: low-frequency / literary / archaic / domain-specific terms ($<1$ per million).
  * **Proper Nouns in Lexical Coverage (Nation, 2006; 2012):** Nation explicitly separates proper nouns, marginal words, transparent compounds, and acronyms from base word-family lists because proper nouns typically constitute $2\%\text{–}4\%$ of running text and are comprehended via narrative/world context rather than dictionary study.

#### Concrete Engineering Spec: Multi-Stage Proper-Noun & Fantasy-Lore Filter (`lore_filter`)

In RPGs, CRPGs, fantasy, and sci-fi games, invented names (*Malenia*, *Novigrad*, *Mithril*, *Velen*, *Valyria*, *Khorinis*) and game-specific neologisms (*Estus*, *Plasmid*, *Choom*) appear as out-of-vocabulary (OOV) tokens. Treating them as unknown English words would both **spam the user with fake flashcards** and **severely underestimate the user's vocabulary level $\theta$**.

LexiGame executes a deterministic 4-stage pipeline on every OCR-captured sentence before $i+1$ scoring or highlight rendering:

1. **Stage 1 — Canonical Lexical & Game-Slang Lookup Gate:**
   * Lemmatize token (using lookup-backed morphological lemmatizer + irregular table, e.g., *slain* $\to$ *slay*, *forsaken* $\to$ *forsake*).
   * Check case-folded lemma against `(a) Standard English Lexicon` (BNC/COCA + ECDICT/WordNet with $\text{Zipf} > 1.5$) and `(b) Curated Game Mechanics & Slang Lexicon` (*aggro*, *proc*, *nerf*, *cooldown*, *hitbox*, *parry*, *stamina*, *loot*, *lore*).
   * **Important Distinction — Real English Literary/Archaic Vocabulary vs. Invented Lore:** Words like *blight*, *covenant*, *usurp*, *citadel*, *heresy*, *sovereign*, *tarnished*, or *forsworn* exist in standard English corpora (often Zipf $2.5\text{–}3.9$) and transfer outside the game. Even if capitalized as a game faction or title (e.g., *"The Tarnished"*, *"Covenant of Artorias"*), Stage 1 preserves their real-English lemma as eligible vocabulary unless explicitly muted by Stage 4, while stripping invented proper nouns (*Artorias*)!
2. **Stage 2 — Orthographic, Morpho-Syntactic & OCR Heuristics (when OOV or Ambiguous Proper Noun):**
   Compute a normalized `lore_score` $\in [0.0, 1.0]$ for candidate token $t$ at token index $k$:
   * `+0.45`: TitleCased token at $k > 0$ (non-sentence-initial, excluding all-caps UI shouting lines where >60% of tokens are uppercase).
   * `+0.30`: Absent from case-folded standard English lexicon (`is_oov == true`) AND absent from common English morphological affixes of known stems.
   * `+0.25`: Preceded by honorific/title/locative cue (`Lord`, `Lady`, `Sir`, `King`, `Queen`, `Archmage`, `General`, `of`, `from`, `in`, `at`, `to`, `by`) OR followed by genitive `'s` / `s'`.
   * `+0.20`: Multi-token capitalized contiguous span (e.g., *Castle Nathria*, *High Hrothgar*).
   * `-0.35`: Token occurs in lowercase anywhere in recent `encounter_events` for the same `game_id` (strong evidence it is a real common word or slang, not a proper noun).
   * If `ocr_confidence < 0.72` and token is within Levenshtein edit distance $\le 1\text{–}2$ of a high-frequency word matching context, flag as `ocr_artifact_suspect` rather than vocabulary or lore!
3. **Stage 3 — Game-Scoped Dynamic Lore Promotion (`game_lore_lexicon`):**
   * Tokens with `lore_score >= 0.65` are provisionally tagged `auto_filtered` (`is_lore = true`) in `game_lore_lexicon` scoped to `game_id`.
   * Any OOV capitalized token appearing $\ge 2$ times across distinct utterances in the same `game_id` automatically rises above the threshold (`auto_filtered`), preventing recurring NPC/city names from cluttering the $i+1$ stream.
   * **Coverage Calculation Rule:** Consistent with Nation (2006), `auto_filtered` and `ignored_lore` tokens are **counted as known/neutral** in sentence coverage denominators (or excluded from unknown target count $|U(S)|$), so *"Speak with Malenia in Elphael"* yields $0$ unknown English vocabulary targets!
4. **Stage 4 — User 1-Click Override Loop:**
   * If a lore term slips through, the lookup popup provides a single-click **"Ignore Name / Lore (`L`)"** action (`user_status = 'ignored_lore'`), which retroactively removes its negative effect on $\theta_{\text{Zipf}}$ and hides all inflected/possessive variants (*Malenia's*) in that game.
   * Conversely, if a real capitalized word or stylized lore word is auto-filtered erroneously, clicking it directly lets the user inspect it and sets `user_status = 'accepted_vocab'`.

---

### 3. Michael Lewis's Lexical Approach (Chunks, Collocations & Phrasal Verbs)

* **Core Citations:** Lewis, M. (1993). *The Lexical Approach: The State of ELT and a Way Forward*. Language Teaching Publications (LTP); Lewis, M. (Ed.). (2000). *Teaching Collocation: Further Developments in the Lexical Approach*. LTP.
* **Theoretical Principle:** Lewis challenged the traditional grammar-plus-slot-filler model, arguing that *"language consists of grammaticalised lexis, not lexicalised grammar."* Fluent comprehension and production depend on storing and retrieving multi-word **lexical chunks**:
  1. **Polywords & Phrasal Verbs** (*ward off*, *stave off*, *give in*, *catch up to*, *lay waste to*).
  2. **Collocations** (*inflict heavy damage*, *bear a grudge*, *forged in fire*, *heed my warning*).
  3. **Institutionalized Utterances** (*Mark my words*, *Easier said than done*, *What brings you here?*).
  4. **Sentence Frames / Heads** (*Were it not for [X]...*, *Little did [Subj] know...*, *No sooner had... than...*).
* **Product Translation:**
  * **Chunk-First Tokenization:** When a user clicks any constituent token inside an identified multi-word unit (e.g., clicking *ward* or *off* in *"ward off the curse"*, including split particles up to 3 tokens apart like *"ward the foul curse off"*), the lookup card displays the **phrasal/collocation chunk as the primary target** (`item_type = 'phrasal_verb' | 'collocation'`), alongside the base single-word entry.
  * **Cross-Line Drag Selection:** In the companion stream, players can drag across arbitrary spans (including line-wrapped subtitles) to look up and save entire idioms or sentence frames as a single `lexical_items` record (`item_type = 'pattern'`).

---

### 4. Syntactic & Clause Dependency Scaffolding ("句式拆解")

* **Core Citations:** Perfetti, C. A. (2007). "Reading Ability: Lexical Quality to Comprehension." *Scientific Studies of Reading*, 11(4), 357–383; Sweller, J. (1988). "Cognitive load during problem solving: Effects on learning." *Cognitive Science*, 12(2), 257–285.
* **Theoretical Principle:**
  * **Perfetti's Lexical Quality Hypothesis (2007)** establishes that reading comprehension relies on tightly bound orthographic, phonological, morphological, syntactic, and semantic lexical representations. Critically, because working memory is capacity-limited, slow or fragile word identification starves downstream **syntactic parsing**, causing garden-path misinterpretations on long-distance dependencies.
  * **Sweller's Cognitive Load Theory (1988)** distinguishes *intrinsic load* (inherent structural complexity), *extraneous load* (poorly structured presentation), and *germane load* (schema acquisition). Unstructured wall-of-text machine translations leave learners knowing the rough Chinese gist without knowing *which English clause maps to which meaning* ("看懂翻译却没学懂英文").
  * Game writing—especially CRPGs (*Baldur's Gate 3*, *Disco Elysium*, *Elden Ring*, *Pathfinder*)—abounds in literary syntax: **negative inversion** (*"Seldom have I witnessed..."*), **inverted conditionals** (*"Should the seal break..."*, *"Were you to betray us..."*), **nested participial modifiers**, and **elliptical imperative tooltips**.
* **Product Translation ("句式拆解"):**
  * When a sentence is flagged as `$i+2+$` or explicitly expanded by the user (`Tier 3` / drag-selection), the hybrid NLP layer emits a structured **Clause & Pattern Breakdown** (`clause_breakdown_json`, see Seam 4):
    1. **Color-Coded Chunk Alignment:** Splits the sentence into numbered functional segments (`[Main Clause]`, `[Conditional/Subordinate]`, `[Participial Modifier]`, `[Appositive]`), pairing each segment with its **literal structural gloss** (not just free translation) so the learner sees exact English word-order scaffolding.
    2. **Grammar Pattern Tag:** Labels reusable patterns (e.g., `Inverted Conditional (Should + S + V)` or `Concessive Inversion (Adj + though + S + V)`) + Tense/Aspect/Mood note.
    3. **Idiomatic Chinese Translation:** Rendered below the structural map so meaning is crystal clear without losing syntactic awareness.

---

### 5. Register & Pragmatic Disambiguation

* **Core Citations:** Biber, D., & Conrad, S. (2009). *Register, Genre, and Style*. Cambridge University Press; Grice, H. P. (1975). "Logic and Conversation" (in Cole & Morgan, *Syntax and Semantics*, Vol. 3: *Speech Acts*).
* **Theoretical Principle:**
  * **Biber & Conrad (2009)** show that **register**—situational context (field, mode, interlocutor tenor, communicative purpose)—systematically governs both lexical choice and grammatical structure. Games span wildly divergent registers within minutes: *archaic/high-fantasy prose*, *tactical military radio*, *street slang/banter*, *noir cynicism*, and *compact UI tooltips*. Teaching a word without its register leads to severe pragmatic misuse (e.g., using *thou art*, *beseech*, or *forsooth* in modern conversation, or failing to recognize *clip/nerf/proc* as gaming jargon).
  * **Grice (1975)** distinguished **what is said** (conventional literal semantics) from **what is implicated** (conversational implicature inferred via the Cooperative Principle). L2 learners frequently stall at literal decoding when encountering polysemy (*charge*, *cast*, *ward*, *break*, *render*, *fold*), sarcasm, understatement, or idiomatic threat (*"I wouldn't try that if I were you"*).
* **Product Translation:**
  * **Context-First Polysemy Ranking:** The instant dictionary/LLM layer takes the surrounding sentence + game/genre hint to bubble the contextually valid POS & sense to position #1 (e.g., *"ward off"* or *"protective ward"* ahead of *"hospital ward"*).
  * **Explicit Register Badge & Pragmatic Note:** Every contextualized card carries a compact `register_tag` aligned with the NLP schema (`everyday`, `literary_archaic`, `gaming_slang`, `formal`, `colloquial`, plus offline UI sub-tag `ui_imperative` when detected on compact HUD buttons) and an optional 1-line `pragmatic_note` when speaker intent diverges from literal semantics (irony, sarcasm, metaphor, threat).

---

## Part II — Theoretical Framework for Acquisition & Retention ("学会")

### 6. Spaced Repetition Engine: FSRS-4.5 / FSRS-5 vs. SM-2

* **Core Citations:**
  * Woźniak, P. A. (1990). *Optimization of learning* (SuperMemo 2 / SM-2 specification).
  * Ye, J. et al. (`open-spaced-repetition`). Free Spaced Repetition Scheduler (FSRS v4 / v4.5 / FSRS-5) & `srs-benchmark` (`github.com/open-spaced-repetition/srs-benchmark`, `awesome-fsrs/wiki/The-Algorithm`).

#### 6.1 Why Legacy SM-2 Fails for Authentic Game Vocabulary

In SM-2, each card holds an Ease Factor initialized at $EF_0 = 2.5$, fixed initial intervals ($I_1 = 1\text{d}, I_2 = 6\text{d}$), and subsequent intervals $I_n = I_{n-1} \cdot EF$, where $EF$ updates after rating $q \in \{0..5\}$ via:
$$EF' = \max\left(1.3,\; EF + \left(0.1 - (5 - q)\cdot(0.08 + (5 - q)\cdot 0.02)\right)\right)$$

SM-2 exhibits four well-documented flaws in the `srs-benchmark`:
1. **Arbitrary $2.5$ initialization:** Treats rare literary game vocabulary and transparent cognates as having identical initial stability.
2. **"Ease Hell" trapdoor:** A few early lapses on a difficult polysemous item push $EF$ down to the $1.3$ floor, permanently crippling interval growth and causing review bloat even after the learner masters the word.
3. **No explicit forgetting curve ($R$):** SM-2 predicts intervals heuristically without computing recall probability $R(t)$ at arbitrary review delays—fatal for gamers who skip reviews during busy weeks and return later.
4. **No personalization:** Parameters are hardcoded rather than fit to the learner's empirical review log.

#### 6.2 FSRS-4.5 / FSRS-5 Mathematical Specification (DSR Model)

FSRS models memory via the **Three-Component DSR Framework** (**Difficulty $D$**, **Stability $S$**, **Retrievability $R$**):
* **$R \in [0, 1]$ (Retrievability):** Instantaneous probability of successful recall at elapsed time $t$ (days) since the last review.
* **$S > 0$ (Stability):** The interval (in days) required for Retrievability $R$ to decay from $1.0$ to $0.90$ ($R(S, S) = 0.9$).
* **$D \in [1, 10]$ (Difficulty):** Intrinsic item difficulty; higher $D$ slows stability growth on successful recall.
* **$G \in \{1, 2, 3, 4\}$ (Grade):** `1 = Again`, `2 = Hard`, `3 = Good`, `4 = Easy`.

In `srs-benchmark` evaluations across millions of real user review logs, FSRS achieves substantially lower **Log Loss** and **RMSE (bins)** than SM-2 and delivers the same target retention with roughly **20%–30% fewer total reviews**.

**Exact FSRS-5 Equations (19 Trainable Weights $w_0 \dots w_{18}$):**

1. **Power-Law Forgetting Curve (inherited from FSRS-4.5):**
   $$R(t, S) = \left(1 + \frac{19}{81} \cdot \frac{t}{S}\right)^{-0.5}$$
   *(Verification: at $t = S$, $(1 + \frac{19}{81})^{-0.5} = (\frac{100}{81})^{-0.5} = \frac{9}{10} = 0.9$. Contrast with FSRS v4's earlier $(1 + \frac{t}{9S})^{-1}$; FSRS-6 later generalizes `-0.5` into trainable $w_{20}$.)*

2. **Optimal Next Interval for Target Retention $r_{\text{target}} \in (0, 1)$:**
   Solving $R(I, S) = r_{\text{target}}$ yields:
   $$I(r_{\text{target}}, S) = \frac{81}{19} \cdot S \cdot \left(r_{\text{target}}^{-2} - 1\right)$$
   *(Default $r_{\text{target}} = 0.90 \implies I = S$.)*

3. **Initial Stability on First Review ($w_0 \dots w_3$):**
   $$S_0(G) = w_{G-1}, \quad G \in \{1, 2, 3, 4\}$$

4. **Initial Difficulty on First Review ($w_4, w_5$):**
   $$D_0(G) = \operatorname{clamp}\!\left(w_4 - e^{w_5 \cdot (G - 1)} + 1,\; 1,\; 10\right)$$

5. **Subsequent Difficulty Update with Linear Damping & Mean Reversion ($w_6, w_7$):**
   $$\Delta D = -w_6 \cdot (G - 3)$$
   $$D' = D + \Delta D \cdot \frac{10 - D}{9}$$
   $$D_{\text{next}} = \operatorname{clamp}\!\left(w_7 \cdot D_0(4) + (1 - w_7) \cdot D',\; 1,\; 10\right)$$
   *(Linear damping $\frac{10-D}{9}$ prevents difficulty spikes near $10$; mean reversion toward $D_0(4)$ prevents permanent "ease hell".)*

6. **Post-Recall Stability ($t \ge 1\text{d}$, $G \in \{2, 3, 4\}$, weights $w_8, w_9, w_{10}, w_{15}, w_{16}$):**
   $$S'_r(D, S, R, G) = S \cdot \left(1 + e^{w_8} \cdot (11 - D) \cdot S^{-w_9} \cdot \left(e^{w_{10} \cdot (1 - R)} - 1\right) \cdot h \cdot b\right)$$
   where $h = w_{15}$ if $G = 2$ (Hard) else $1$, and $b = w_{16}$ if $G = 4$ (Easy) else $1$.  
   *(Notice the mathematical encoding of Bjork's Desirable Difficulties: lower $R$ at review time exponentially increases $(e^{w_{10}(1-R)}-1)$, rewarding successful delayed retrieval with larger stability gains!)*

7. **Post-Lapse Stability ($G = 1$, weights $w_{11} \dots w_{14}$):**
   $$S'_f(D, S, R) = \min\!\left(S,\; w_{11} \cdot D^{-w_{12}} \cdot \left((S + 1)^{w_{13}} - 1\right) \cdot e^{w_{14} \cdot (1 - R)}\right)$$

8. **Short-Term / Same-Day Stability Update ($t = 0$, weights $w_{17}, w_{18}$ — key FSRS-5 addition):**
   When a learner reviews a card again on the same calendar day (e.g., initial capture in-game followed by post-session mini-review), FSRS-5 applies:
   $$S'_{\text{short}}(S, G) = S \cdot e^{w_{17} \cdot (G - 3 + w_{18})}$$
   *(With guard $S'_{\text{short}} \ge S$ when $G \ge 3$.)*

**Official FSRS-5 Default 19-Parameter Vector ($w_0 \dots w_{18}$):**
```json
[0.40255, 1.18385, 3.173, 15.69105, 7.1949, 0.5345, 1.4604, 0.0046, 1.54575, 0.1192, 1.01925, 1.9395, 0.11, 0.29605, 2.2698, 0.2315, 2.9898, 0.51655, 0.6621]
```

#### 6.3 Maintained FSRS Implementation Libraries & Exact State Fields

LexiGame should **never** hand-roll FSRS optimizer gradient descent when official maintained libraries from `open-spaced-repetition` exist across all candidate runtimes:
* **Rust (recommended core / Tauri backend):** Crate `fsrs` (`github.com/open-spaced-repetition/fsrs-rs`, crates.io `fsrs`), exposing `FSRS`, `MemoryState { stability, difficulty }`, `ItemState`, `NextStates { again, hard, good, easy }`, `FSRSItem`, `FSRSReview`, and multi-threaded `compute_parameters` (Rayon-accelerated optimizer). Supports FSRS-5 and newer FSRS-6 (`w0..w20`) seamlessly via parameter length.
* **TypeScript / Electron / Tauri Frontend Preview:** `ts-fsrs` (npm `ts-fsrs`), exposing `Card` (`stability`, `difficulty`, `elapsed_days`, `scheduled_days`, `reps`, `lapses`, `state` [`New=0, Learning=1, Review=2, Relearning=3`], `last_review`, `due`), `fsrs()`, `Rating`.
* **Python (PySide6 / OCR sidecar):** `fsrs` (PyPI `fsrs`, repo `open-spaced-repetition/py-fsrs`), exposing `Card` (`card_id`, `state`, `step`, `stability`, `difficulty`, `last_review`, `due`), `State`, `Rating`, and parameter optimizer.

#### 6.4 Critical Design Rule: Isolating In-Game Passive Encounters from `fsrs_review_logs`

A tempting anti-pattern is treating "the word appeared on screen and the user didn't click it" as an automatic FSRS `Good` review. **LexiGame explicitly forbids silently mutating FSRS `stability`/`difficulty` from passive non-clicks**, because:
1. A player skipping dialogue, skimming, or guessing gist from visuals has **not** performed verified retrieval; silently inflating `stability` causes premature forgetting and corrupts personal FSRS parameter fitting.
2. Instead, passive sightings increment `encounter_events` and update the `i+1` estimator gently (Section 12), while explicit in-game clicks on an already-saved **due or mature card** surface a subtle 1-tap badge (`"Forgot in context? Mark Lapse"`), recording an authentic FSRS `Again` only on explicit confirmation or failed Cloze review.

---

### 7. Desirable Difficulties, Retrieval Practice & Progressive Hint Disclosure

* **Core Citations:** Bjork, R. A. (1994). "Memory and Metamemory Considerations in the Training of Human Beings" (in Metcalfe & Shimamura, *Metacognition: Knowing about Knowing*, MIT Press); Roediger, H. L., & Karpicke, J. D. (2006). "Test-Enhanced Learning: Taking Memory Tests Improves Long-Term Retention." *Psychological Science*; Finn, B., & Metcalfe, J. (2010). "Scaffolding Feedback to Maximize Long-Term Error Correction." *Memory & Cognition*; Yanagisawa, A., Webb, S., & Uchihara, A. (2020). "How Do Different Forms of Glossing Contribute to L2 Vocabulary Learning from Reading? A Meta-Regression Analysis." *Studies in Second Language Acquisition*, 42(2), 411–438 ($42$ studies, $N = 3,802$).
* **Empirical Synthesis:**
  * **Storage vs. Retrieval Strength (Bjork, 1994):** Passive instant glossing keeps *retrieval strength* transiently high and creates an **illusion of fluency** without building durable *storage strength*. Deliberate retrieval after delay—especially when slightly effortful—maximally increases storage strength.
  * **Test-Enhanced Learning (Roediger & Karpicke, 2006):** Active retrieval produces dramatically better delayed retention (2 days to 1 week) than repeated passive re-reading.
  * **Scaffolded Feedback (Finn & Metcalfe, 2010):** When learners fail or stall on retrieval, **progressive incremental hints** that prompt self-generation before revealing the answer outperform immediate full-answer feedback on delayed tests.
  * **Glossing Meta-Analysis (Yanagisawa et al., 2020):** L1 glosses outperform L2-only glosses, and interactive/inferential glosses outperform passive in-text glosses.

#### Product Translation: Context-Adaptive 4-Tier Progressive Hint Disclosure

Because forcing multi-step puzzles during a boss fight violates Flow (Section 1), LexiGame separates **Gameplay Mode** from **Review Mode**:

| Hint Tier | Content Disclosed | Gameplay Mode Behavior | Post-Session Review Behavior |
| :--- | :--- | :--- | :--- |
| **Tier 0 — Structural Nudge** | POS tag, morphological root/affix split (`un-` + `yield` + `-ing`), collocation partner highlight | Optional default in **Scaffold Mode** (for turn-based/VN/CRPG reading) | Shown by default beside Cloze blank (`[_____] (v.)`) |
| **Tier 1 — Inferential Cue** | Context-narrowed 1-line English sense clue OR synonym/antonym + first-letter cue (`u________`) + blurred ROI screenshot | Click/Space 1 in Scaffold Mode | Revealed on 1st `Hint` press (`H`) |
| **Tier 2 — Contextual Bilingual Core** | Context-selected Chinese meaning + IPA + instant TTS audio + register badge + unblurred screenshot crop | **Default in Flow-First Action Mode** (`<1s` instant comprehension) | Revealed on `Reveal Answer` or 2nd `Hint` press |
| **Tier 3 — Deep Clause & Pattern ("句式拆解")** | Full clause/dependency breakdown, literal structural gloss, pragmatic implicature, full idiomatic translation | Expandable 1-click drawer (`D`) or drag-selection default | Shown post-reveal for deep consolidation |

**Hint-Capped FSRS Grading Guard:** To prevent metamemory overconfidence (Bjork, 1994), if a learner uses **Tier 1** hints during a Cloze review and then succeeds, the UI defaults/caps the top self-grade recommendation at **`Hard` (2)** or **`Good` (3)** (never `Easy` (4)); if **Tier 2** full reveal was needed before retrieval, the rating defaults to **`Again` (1)**.

---

### 8. Paivio's Dual Coding Theory (Multimodal Game-Anchored Envelopes)

* **Core Citations:** Paivio, A. (1971). *Imagery and Verbal Processes*; Paivio, A. (1986). *Mental Representations: A Dual Coding Approach*.
* **Theoretical Principle:** Human cognition processes information through two functionally independent yet interconnected subsystems: a **Verbal System (logogens)** handling sequential text and speech, and a **Nonverbal / Imaginal System (imagens)** handling visual scenes, spatial layout, and sensorimotor episodes. When **referential links** bind both codes during encoding, the resulting dual memory trace provides redundant retrieval pathways—particularly vital for abstract or archaic game words that lack concrete real-world referents.
* **Product Translation:** Every saved card in LexiGame automatically captures a **4-channel Multimodal Envelope**:
  1. **Verbal-Orthographic:** Target lemma/chunk + full in-game dialogue sentence (`sentence_text`).
  2. **Verbal-Phonological:** IPA transcription + cached neural TTS audio (`tts_audio_path`) played on lookup/review.
  3. **Nonverbal-Episodic Image:** Compressed `.webp` crop (`screenshot_crop_path`) of the game ROI showing the speaker portrait, item icon, combat UI, or world scene at the moment of encounter.
  4. **Affective/Situational Anchor:** `game_id`, scene timestamp, and `register_tag`.
  *(Note: During Cloze review, the screenshot is initially softly blurred or shown without text overlay so the learner cannot read the answer off the pixels if OCR captured the card text inside the crop—masking the target text bbox inside the saved crop!)*

---

### 9. Schmidt's Noticing Hypothesis & Natural Encounter Tracking

* **Core Citations:** Schmidt, R. W. (1990). "The Role of Consciousness in Second Language Learning." *Applied Linguistics*, 11(2), 129–158; Webb, S. (2007). "The Effects of Repetition on Vocabulary Knowledge." *Applied Linguistics*, 28(1), 46–65; Uchihara, T., Webb, S., & Yanagisawa, A. (2019). "The Effects of Repetition on Incidental Vocabulary Learning: A Meta-Analysis of Correlational Studies." *Language Learning* ($k = 45$ effect sizes, $26$ studies, $N = 1,918$, $r = .34$).
* **Empirical Synthesis:**
  * **Schmidt (1990):** Input cannot become intake unless the learner **consciously notices** (registers) the linguistic form in context; purely subliminal exposure fails.
  * **Uchihara et al. (2019) & Webb (2007):** Repetition has a reliable positive medium effect ($r = .34$) on incidental vocabulary learning, strongly moderated by spacing, visual support, and learner engagement—yet **Webb (2007)** showed that achieving full multi-aspect mastery (form, meaning, syntax, collocation) purely incidentally typically requires **$>10$ spaced encounters**.
* **Product Translation:**
  * **Low-Clutter Noticing Signals:** In the Live Subtitle Watch Stream, known words ($\ge 95\%$ of screen tokens) and filtered lore render cleanly with zero visual clutter. Only **$i+1$ target words** (max 2 per line) and **due/learning FSRS words** carry subtle micro-indicators (e.g., soft dotted underline for $i+1$, amber dot for due FSRS word), gently triggering Schmidt's noticing without distracting from gameplay.
  * **Cross-Game Encounter Ledger (`encounter_events` + `encounter_tokens`):** Every stabilized OCR subtitle logs non-lore lexical tokens locally. When an unsaved $i+1$ word reaches **$\ge 3$ distinct encounters across separate dialogues/sessions** (or $\ge 2$ explicit clicks), LexiGame surfaces a quiet badge: *"Seen 3× across 2 sessions — Save to FSRS?"*—compressing Webb's $>10$-exposure threshold down to deliberate retention.

---

### 10. Laufer & Hulstijn's Involvement Load Hypothesis (ILH)

* **Core Citations:** Laufer, B., & Hulstijn, J. H. (2001). "Incidental Vocabulary Acquisition in a Second Language: The Construct of Task-Induced Involvement." *Applied Linguistics*, 22(1), 1–26.
* **Theoretical Principle:** Incidental retention depends on the task's **Involvement Load**, formed by one motivational component (**Need**: $0$ absent, $1$ moderate/external, $2$ strong/intrinsic) and two cognitive components (**Search**: $0$ absent, $1$ moderate lookup; **Evaluation**: $0$ absent, $1$ moderate contextual comparison, $2$ strong generative use in original text).

| LexiGame Task Mode | Need ($0\text{–}2$) | Search ($0\text{–}1$) | Evaluation ($0\text{–}2$) | Total ILH Index | Pedagogical Role |
| :--- | :---: | :---: | :---: | :---: | :--- |
| Passive subtitle reading (no click) | $1$ | $0$ | $0$ | **$1$** | Fluency & noticing exposure only |
| In-game 1-click Tier 2 lookup | $2$ *(quest/plot motive)* | $1$ | $0\text{–}1$ *(sense match)* | **$3\text{–}4$** | Flow-preserving comprehension + intake |
| In-game Scaffold Mode (Tier 0/1 $\to$ self-guess $\to$ Tier 2) | $2$ | $1$ | $1$ | **$4$** | High-yield turn-based/CRPG lookup |
| Post-session Cloze + Progressive Hint + Sense/Note | $2$ | $1$ | $1\text{–}2$ | **$4\text{–}5$** | Durable long-term FSRS consolidation |

---

### 11. Contextual Cloze Retrieval & Generation Effect

* **Core Citations:** Taylor, W. L. (1953). "“Cloze Procedure”: A New Tool for Measuring Readability." *Journalism Quarterly*, 30(4), 415–433; Slamecka, N. J., & Graf, P. (1978). "The Generation Effect: Delineation of a Phenomenon." *Journal of Experimental Psychology: Human Learning and Memory*, 4(6), 592–604.
* **Theoretical Principle:** Active completion of a masked target within an authentic syntactic frame combines Taylor's contextual constraint with Slamecka & Graf's **Generation Effect** (self-generated items produce substantially superior recall over passively read pairs).
* **Product Translation:**
  * Instead of isolated L2 $\to$ L1 word cards, LexiGame generates **Encounter-Anchored Cloze Cards** directly from the sentence the player actually read:
    * *Prompt:* `"I'll not allow you to [______] the throne of Stormveil."` *(+ masked game screenshot + TTS of full sentence with blank beep/pause)*.
    * *Target:* `usurp` (also accepts inflected variants matching grammar slot; optional typed or mental-recall + reveal).
  * **Multi-Context Rotation (Transfer Guard):** Whenever the user encounters the same `item_id` in a *new* game sentence (`card_contexts`), LexiGame stores up to 5 distinct contexts per card and rotates to an unseen/older context on `reps >= 2`, fulfilling Bjork's (1994) context variation principle and preventing overfitting to one screenshot.

---

## Part III — Engineering Specifications, Calibration & Schemas

### 12. Adaptive User Vocabulary Calibration (`i+1` Estimator)

#### 12.1 Parametric Proficiency Model (1PL Logistic IRT on Zipf Scale)

Each user maintains a continuous proficiency estimate $\theta \in [1.0, 7.0]$ (specifically $\theta_{\text{Zipf}}$: the Zipf frequency band at which the user has a $50\%$ probability of knowing an unstudied word) and estimation uncertainty $\sigma_\theta \in [0.15, 1.50]$:

$$P(\text{know}(w) \mid \theta) = \frac{1}{1 + \exp\!\left(-\alpha \cdot \left(\text{Zipf}(w) - \theta\right)\right)}, \quad \alpha = 2.2$$

*Interpretation:* With $\alpha = 2.2$, at $\theta = 3.8$ (roughly B2 / ~4k–5k words):
* A Zipf $5.0$ word (*guard*, *speak*) has $P(\text{know}) = \sigma(2.2 \times 1.2) = 93.3\%$.
* A Zipf $3.8$ word (*barricade*, *reluctant*) has $P(\text{know}) = 50.0\%$ (**peak $i+1$ target zone**).
* A Zipf $2.6$ word (*usurp*, *obsequious*) has $P(\text{know}) = \sigma(-2.64) = 6.7\%$ (guaranteed unknown target).

#### 12.2 Cold-Start Initialization

1. **Path A — 60-Second Stratified Diagnostic (Recommended):** 24-item adaptive probe sampled across 6 Zipf strata ($5.0, 4.4, 3.9, 3.4, 2.9, 2.4$, inspired by Nation & Beglar, 2007) with binary "Know / Don't Know" + 2 foil non-words to calibrate false-claim bias. Initializes $\theta_0$ and tightens $\sigma_\theta \approx 0.35$.
2. **Path B — Zero-Friction Prior:** User picks CEFR band (`A2 -> θ=4.8`, `B1 -> θ=4.2`, `B2 -> θ=3.7`, `C1 -> θ=3.1`, `C2 -> θ=2.5`) with high initial uncertainty $\sigma_\theta = 0.85$ so the first 30–50 clicks calibrate rapidly.

#### 12.3 Online Asymmetric Bayesian / Stochastic Update Rules

Let $z = \text{Zipf}(w)$ for a **verified non-lore English lexical item** (`is_lore == false`, `ocr_confidence >= 0.75`). Every evidence event yields an observation $y \in \{0, 1\}$ with reliability weight $\omega$:

| Evidence Event | Observation $y$ | Evidence Weight $\omega$ | Guard Conditions (Prevents Calibration Poisoning) |
| :--- | :---: | :---: | :--- |
| **Explicit Word Click Lookup** | $0$ (unknown) | `1.00` | Must not be `ignored_lore`; capped at 1 update per `item_id` per session |
| **FSRS Card Graded `Again` (1)** | $0$ (unknown) | `0.80` | Only for cards in `Review`/`Relearning` |
| **FSRS Card Graded `Good`/`Easy` (3/4)** | $1$ (known) | `0.60` | Only after `reps >= 2` and `scheduled_days >= 3` |
| **User Clicks "Mark Known"** | $1$ (known) | `1.00` | Explicit user override |
| **Passive Sighting (No Lookup)** | $1$ (likely known) | `0.06` | **Strict Dwell Gate:** line visible $\ge 1.5\text{s}$ (scaled by length), NOT fast-skipped, user did NOT click "Translate Full Sentence" on that utterance, and $z \ge \theta - 1.2$ |

**Update Step (Online Logistic Gradient Ascent with Uncertainty Scaling):**
Let $p = P(\text{know}(w) \mid \theta_t)$ and learning rate $\eta_t = 0.08 + 0.18 \cdot \frac{\sigma_{\theta, t}}{1.5}$:
$$\theta_{t+1} = \operatorname{clamp}\!\left(\theta_t - \eta_t \cdot \omega \cdot \alpha \cdot (y - p),\; 1.5,\; 6.5\right)$$
$$\sigma_{\theta, t+1} = \max\!\left(0.15,\; \sigma_{\theta, t} \cdot (1 - 0.015 \cdot \omega)\right)$$
*(Sign check: if user clicks to look up a high-Zipf word where $y=0$ and $p=0.8$, then $(y-p) = -0.8$, so $-\eta \cdot (-0.8) > 0$, increasing $\theta$ toward higher-frequency/easier words! Conversely, if user passes or masters a low-Zipf word where $y=1$ and $p=0.2$, $\theta$ decreases toward rarer vocabulary. Mathematically consistent!)*

#### 12.4 Real-Time Sentence `$i+1$` Classification

Given a stabilized OCR utterance $S$ tokenized into `real_tokens` (after removing punctuation, numbers, and `lore_filter` entities):
1. For each unique non-lore lexical unit $u \in S$:
   * If `u` is in `user_known_items` or `fsrs_cards` with `stability >= 14.0`: `known_prob(u) = 1.0`.
   * Else if `u` is in `fsrs_cards` with `stability < 14.0`: `known_prob(u) = R(t, S)` (from FSRS-5).
   * Else: `known_prob(u) = P(know(u) | \theta)`.
2. Let unknown candidates $U(S) = \{u \in S : \text{known\_prob}(u) < 0.55\}$.
3. Compute effective sentence coverage: $\text{Cov}(S) = 1 - \frac{|U(S)|}{|S_{\text{real}}|}$.
4. Classify $S$:
   * **`i+0` (`comfort`):** $|U(S)| = 0$ — render cleanly, zero clutter.
   * **`i+1` (`target`):** $1 \le |U(S)| \le 2$ AND $\text{Cov}(S) \ge 0.85$ (for short dialogue lines $<15$ tokens) or $\ge 0.94$ (for long lore paragraphs) — **subtle underline on $u \in U(S)$**; highest-leverage candidate (`Zipf` closest to $\theta$, or `Oxford 3000/5000`, or recurring `seen_count >= 3`) is prioritized.
   * **`i+2+` (`overload`):** $|U(S)| \ge 3$ OR $\text{Cov}(S) < 0.85$ — mark sentence with quiet **"句式/速览" chip** suggesting 1-click full-sentence Chinese + clause scaffolding so the learner isn't trapped clicking 5 words mid-scene.

**Worked Example:**  
Suppose user $\theta = 3.8$ (B2) encounters in *Elden Ring*:  
*"Should you seek Malenia's Blade, heed my warning and ward off the creeping blight."*  
* `lore_filter`: `Malenia`'s $\to$ `is_lore = true` (Stage 2+3: OOV + TitleCase + `'s`). Excluded from unknowns.
* Known high/mid-freq tokens: *should, you, seek, blade, my, warning, and, the* ($\text{Zipf} > 4.4$, `known_prob > 0.78`).
* Candidates below $0.55$:
  1. `heed` (verb, $\text{Zipf} \approx 3.4$, $P(\text{know}) = 0.29$).
  2. `ward off` (phrasal chunk via Lewis Lexical Approach, $\text{Zipf} \approx 3.5$, $P(\text{know}) = 0.34$).
  3. `blight` (noun, $\text{Zipf} \approx 3.2$, $P(\text{know}) = 0.21$).
* Wait: here $|U(S)| = 3$ over $12$ real lexical units ($\text{Cov} = 75\%$, with inverted conditional *Should you seek...*). Estimator classifies this as **`i+2+` (`overload`)** $\to$ keeps top 2 lexical underlines (`ward off`, `heed`) + shows the quiet **"句式拆解" chip** highlighting `Should + S + V` conditional inversion!

---

### 13. Unified Local SQLite Schema & Cross-Module Contracts (Seams 4 & 5)

All local state resides in a single **SQLite 3 database (`WAL` mode, foreign keys enabled)** co-located with media assets.

#### 13.1 Core SQLite DDL Specification

```sql
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

-- 1. User Calibration & FSRS-5 Global Parameters
CREATE TABLE user_profile (
    id                  INTEGER PRIMARY KEY CHECK (id = 1),
    theta_zipf          REAL NOT NULL DEFAULT 4.00,      -- IRT proficiency threshold [1.5, 6.5]
    theta_sigma         REAL NOT NULL DEFAULT 0.85,      -- Uncertainty [0.15, 1.50]
    cefr_estimate       TEXT NOT NULL DEFAULT 'B1',
    desired_retention   REAL NOT NULL DEFAULT 0.90,      -- FSRS target R in (0.70, 0.97)
    fsrs_params_json    TEXT NOT NULL,                   -- JSON array of 19 FSRS-5 weights (w0..w18)
    fsrs_params_version INTEGER NOT NULL DEFAULT 5,      -- 5 = FSRS-5, 6 = FSRS-6 forward compat
    gameplay_hint_mode  TEXT NOT NULL DEFAULT 'flow_instant' CHECK (gameplay_hint_mode IN ('flow_instant', 'scaffolded')),
    daily_review_cap    INTEGER NOT NULL DEFAULT 30,
    updated_at          INTEGER NOT NULL                 -- Unix epoch ms
);

-- 2. Canonical Vocabulary, Chunks, Collocations & Patterns
CREATE TABLE lexical_items (
    item_id             INTEGER PRIMARY KEY AUTOINCREMENT,
    lemma               TEXT NOT NULL,                   -- Normalized lemma or chunk key (e.g. "ward off", "slay")
    surface_display     TEXT NOT NULL,
    item_type           TEXT NOT NULL CHECK (item_type IN ('word', 'phrasal_verb', 'collocation', 'idiom_frame', 'gaming_slang', 'pattern')),
    pos                 TEXT NOT NULL DEFAULT '',        -- Primary POS if single word (VERB, NOUN, ADJ, ADV, etc.; '' for multi-word)
    ipa                 TEXT,
    zipf_score          REAL,                            -- van Heuven et al. Zipf [1.0..7.5]; NULL for multi-word patterns
    bnc_coca_band       INTEGER,                         -- 1..25 (k-band); NULL if unranked
    cefr_level          TEXT,                            -- A1..C2
    is_oxford_3k        INTEGER NOT NULL DEFAULT 0,
    is_oxford_5k        INTEGER NOT NULL DEFAULT 0,
    dict_payload_json   TEXT,                            -- Cached offline dictionary senses JSON
    user_known_override INTEGER NOT NULL DEFAULT 0,      -- 1 = user explicitly clicked "I know this"
    seen_count          INTEGER NOT NULL DEFAULT 0,
    lookup_count        INTEGER NOT NULL DEFAULT 0,
    distinct_games_cnt  INTEGER NOT NULL DEFAULT 0,
    first_seen_at       INTEGER,
    last_seen_at        INTEGER,
    UNIQUE(lemma, item_type, pos)
);

-- 3. Game-Scoped Proper-Noun & Fantasy-Lore Filter Registry
CREATE TABLE game_lore_lexicon (
    lore_id             INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id             TEXT NOT NULL,                   -- Normalized executable/SteamApp/Window identifier
    surface_norm        TEXT NOT NULL,                   -- Case-folded token/span
    entity_type         TEXT NOT NULL DEFAULT 'unknown' CHECK (entity_type IN ('person', 'place', 'item', 'faction', 'neologism', 'unknown')),
    auto_flag_score     REAL NOT NULL DEFAULT 0.0,
    user_status         TEXT NOT NULL DEFAULT 'auto_filtered' CHECK (user_status IN ('auto_filtered', 'ignored_lore', 'accepted_vocab')),
    seen_count          INTEGER NOT NULL DEFAULT 1,
    updated_at          INTEGER NOT NULL,
    UNIQUE(game_id, surface_norm)
);

-- 4. Learning Sessions (Tracks Gameplay vs. Review Time)
CREATE TABLE learning_sessions (
    session_id          INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id             TEXT NOT NULL,
    game_title          TEXT,
    started_at          INTEGER NOT NULL,
    ended_at            INTEGER,
    lines_captured      INTEGER NOT NULL DEFAULT 0,
    lookups_count       INTEGER NOT NULL DEFAULT 0,
    cards_created       INTEGER NOT NULL DEFAULT 0,
    cards_reviewed      INTEGER NOT NULL DEFAULT 0,
    theta_start         REAL,
    theta_end           REAL
);

-- 5. Stabilized OCR Utterance / Snip Encounters
CREATE TABLE encounter_events (
    encounter_id        INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id          INTEGER REFERENCES learning_sessions(session_id) ON DELETE SET NULL,
    game_id             TEXT NOT NULL,
    capture_mode        TEXT NOT NULL CHECK (capture_mode IN ('subtitle_watch', 'screen_snip')),
    raw_sentence        TEXT NOT NULL,
    translated_zh       TEXT,
    clause_breakdown_json TEXT,                          -- Strict Seam 4 NLP JSON payload
    register_tag        TEXT,
    i_plus_1_status     TEXT CHECK (i_plus_1_status IN ('i+0', 'i+1', 'i+2+')),
    sentence_coverage   REAL,
    dwell_ms            INTEGER NOT NULL DEFAULT 0,
    was_full_translated INTEGER NOT NULL DEFAULT 0,
    screenshot_path     TEXT,                            -- Seam 5 relative media path
    screenshot_sha256   TEXT,
    roi_bbox_json       TEXT,                            -- {"x":..,"y":..,"w":..,"h":..,"dpi_scale":..}
    ocr_confidence      REAL,
    created_at          INTEGER NOT NULL
);

-- 6. Token-Level Encounters (Links Sentences <-> Lexicon + Calibration Signals)
CREATE TABLE encounter_tokens (
    token_id            INTEGER PRIMARY KEY AUTOINCREMENT,
    encounter_id        INTEGER NOT NULL REFERENCES encounter_events(encounter_id) ON DELETE CASCADE,
    item_id             INTEGER NOT NULL REFERENCES lexical_items(item_id) ON DELETE CASCADE,
    surface_form        TEXT NOT NULL,
    char_start          INTEGER NOT NULL,
    char_end            INTEGER NOT NULL,
    interaction_type    TEXT NOT NULL CHECK (interaction_type IN ('passive_seen', 'clicked_lookup', 'saved_card', 'marked_known', 'ignored_lore')),
    hint_tier_reached   INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL
);

-- 7. FSRS-5 Memory State Table (1:1 with Saved Study Card)
CREATE TABLE fsrs_cards (
    card_id             INTEGER PRIMARY KEY AUTOINCREMENT,
    item_id             INTEGER NOT NULL REFERENCES lexical_items(item_id) ON DELETE CASCADE,
    sense_id            TEXT NOT NULL DEFAULT 'default', -- Disambiguates polysemous senses of same lemma
    prompt_type         TEXT NOT NULL DEFAULT 'cloze' CHECK (prompt_type IN ('cloze', 'chunk_recall', 'pattern_cloze')),
    -- Exact FSRS-5 / ts-fsrs / py-fsrs / fsrs-rs state fields:
    state               INTEGER NOT NULL DEFAULT 0 CHECK (state IN (0, 1, 2, 3)), -- 0=New, 1=Learning, 2=Review, 3=Relearning
    step                INTEGER NOT NULL DEFAULT 0,
    stability           REAL NOT NULL DEFAULT 0.0,       -- S (days until R=0.90)
    difficulty          REAL NOT NULL DEFAULT 0.0,       -- D in [1.0, 10.0]
    elapsed_days        INTEGER NOT NULL DEFAULT 0,
    scheduled_days      INTEGER NOT NULL DEFAULT 0,
    reps                INTEGER NOT NULL DEFAULT 0,
    lapses              INTEGER NOT NULL DEFAULT 0,
    due_at              INTEGER NOT NULL,                -- Unix epoch ms
    last_review_at      INTEGER,                         -- NULL when state=0 (New)
    suspended           INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL,
    UNIQUE(item_id, sense_id)
);

-- 8. Dual-Coding Multimodal Card Contexts (1-to-Many per Card for Multi-Context Rotation)
CREATE TABLE card_contexts (
    context_id          INTEGER PRIMARY KEY AUTOINCREMENT,
    card_id             INTEGER NOT NULL REFERENCES fsrs_cards(card_id) ON DELETE CASCADE,
    encounter_id        INTEGER REFERENCES encounter_events(encounter_id) ON DELETE SET NULL,
    game_id             TEXT NOT NULL,
    sentence_text       TEXT NOT NULL,
    cloze_masked_text   TEXT NOT NULL,                   -- e.g. "I'll not allow you to {{c1::usurp}} the throne."
    target_span_start   INTEGER NOT NULL,
    target_span_end     INTEGER NOT NULL,
    target_bbox_rel_json TEXT,                           -- Normalized [0..1] bbox_norm inside screenshot crop (from OCR) to blur target text during review
    hint_tier0_struct   TEXT,                            -- POS + root/affix + collocation nudge
    hint_tier1_cue      TEXT,                            -- English sense clue / synonym + first-letter cue
    context_sense_zh    TEXT NOT NULL,                   -- Contextual Chinese definition (Tier 2)
    literal_gloss_zh    TEXT,
    register_tag        TEXT,
    pragmatic_note      TEXT,
    clause_breakdown_json TEXT,                          -- Tier 3 syntactic scaffold JSON
    screenshot_crop_path TEXT,                           -- Seam 5 .webp crop path
    tts_audio_path      TEXT,                            -- Seam 5 .opus/.wav path
    tts_voice_key       TEXT,                            -- e.g. "piper:en_US-lessac-medium"
    is_primary          INTEGER NOT NULL DEFAULT 0,
    times_shown_in_review INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL
);

-- 9. Immutable FSRS Review History (Strict Clean Input for FSRS-5 Parameter Optimizer)
CREATE TABLE fsrs_review_logs (
    log_id              INTEGER PRIMARY KEY AUTOINCREMENT,
    card_id             INTEGER NOT NULL REFERENCES fsrs_cards(card_id) ON DELETE CASCADE,
    context_id_shown    INTEGER REFERENCES card_contexts(context_id) ON DELETE SET NULL,
    rating              INTEGER NOT NULL CHECK (rating IN (1, 2, 3, 4)), -- 1=Again, 2=Hard, 3=Good, 4=Easy
    state_before        INTEGER NOT NULL,
    stability_before    REAL NOT NULL,
    difficulty_before   REAL NOT NULL,
    elapsed_days        INTEGER NOT NULL,
    scheduled_days      INTEGER NOT NULL,
    review_duration_ms  INTEGER,
    max_hint_tier_used  INTEGER NOT NULL DEFAULT 0,      -- 0..3; enforces transparency for optimizer/audit
    reviewed_at         INTEGER NOT NULL
);

CREATE INDEX idx_fsrs_cards_due ON fsrs_cards(suspended, due_at);
CREATE INDEX idx_encounter_events_game ON encounter_events(game_id, created_at);
CREATE INDEX idx_encounter_tokens_item ON encounter_tokens(item_id, interaction_type);
CREATE INDEX idx_lore_lookup ON game_lore_lexicon(game_id, surface_norm);
CREATE INDEX idx_review_logs_card ON fsrs_review_logs(card_id, reviewed_at);
```

#### 13.2 Seam 4 Contract: `nlp-and-translation` $\leftrightarrow$ `learning-science` Mapping

To align 1:1 with the canonical `LexiGameSentenceAnalysis` JSON schema emitted by `nlp-and-translation` (both LLM and offline fallback paths), every analysis payload maps deterministically into the SQLite learning engine as follows:

| Upstream NLP Field (`LexiGameSentenceAnalysis` / Offline Lookup) | Downstream `learning-science` SQLite Target & Pedagogical Role |
| :--- | :--- |
| `source_text` | `encounter_events.raw_sentence` & `card_contexts.sentence_text` |
| `idiomatic_zh` | `encounter_events.translated_zh` (revealed at **Tier 2/3**) |
| `literal_mapping[]` (`en_span`, `char_range`, `literal_zh`, `syntactic_role`) + `syntactic_breakdown` (`sentence_pattern_zh`, `main_clause`, `subordinate_clauses`, `tense_aspect_mood`, `special_constructions`) | Stored verbatim in `encounter_events.clause_breakdown_json` & `card_contexts.clause_breakdown_json` for **Tier 3 "句式拆解"** |
| `collocations_and_chunks[]` (`chunk`, `lemma_form`, `category`: `phrasal_verb\|collocation\|idiom\|gaming_slang\|fixed_frame`, `meaning_zh`, `usage_note_zh`) | Upserts atomic `lexical_items` (`item_type`) per Michael Lewis's Lexical Approach; feeds `card_contexts.hint_tier0_struct` |
| `i_plus_1_notes[]` (`target_item`, `item_type`, `why_here_zh`, `register_tag`, `cloze_hint_en`) | Seeds `card_contexts.cloze_masked_text` (`cloze_hint_en`), `register_tag` (`everyday\|literary_archaic\|gaming_slang\|formal\|colloquial`), and `pragmatic_note` (`why_here_zh`) |
| Offline Stage-1 Dict + POS/Zipf (`lemma`, `pos`, `ipa`, `zipf_score`, `is_lore_proper_noun`, `short_en_gloss`) | Drives `<30ms` `lore_filter`, IRT $\theta_{\text{Zipf}}$ calibration, `hint_tier0_struct` (POS + lemma/morphology), and `hint_tier1_cue` (English sense cue + first-letter stem) |

**Example Mapped `LexiGameSentenceAnalysis` Instance (Aligned to `nlp-and-translation` Schema):**

```json
{
  "source_text": "Should you seek Malenia's Blade, heed my warning and ward off the creeping blight.",
  "idiomatic_zh": "倘若你要寻觅玛莲妮亚之刃，请听从我的警告，挡住那蔓延的荒疫。",
  "literal_mapping": [
    { "en_span": "Should you seek Malenia's Blade,", "char_range": [0, 32], "literal_zh": "倘若你寻找玛莲妮亚之刃，", "syntactic_role": "clause_marker" },
    { "en_span": "heed my warning", "char_range": [33, 48], "literal_zh": "听从我的警告", "syntactic_role": "predicate" },
    { "en_span": "and ward off the creeping blight.", "char_range": [49, 82], "literal_zh": "并抵御那正在蔓延的荒疫。", "syntactic_role": "predicate" }
  ],
  "syntactic_breakdown": {
    "sentence_pattern_zh": "倒装虚拟条件句 + 并列祈使主句",
    "main_clause": { "span": "heed my warning and ward off the creeping blight", "subject": "(you)", "verb_phrase": "heed ... and ward off", "object_or_complement": "my warning / the creeping blight" },
    "subordinate_clauses": [
      { "clause_type": "conditional", "connector": "Should (inverted)", "span": "Should you seek Malenia's Blade", "modifies": "heed my warning", "function_zh": "表假设条件的倒装条件从句（相当于 If you should seek...）" }
    ],
    "tense_aspect_mood": { "tense": "present", "aspect": "simple", "voice": "active", "mood": "conditional", "explanation_zh": "正式/古风警告语气，主句用祈使句。" },
    "special_constructions": [
      { "kind": "inversion", "span": "Should you seek", "explanation_zh": "省略 if，将情态动词 should 提前构成倒装条件句。" }
    ]
  },
  "collocations_and_chunks": [
    { "chunk": "ward off", "lemma_form": "ward off", "category": "phrasal_verb", "meaning_zh": "挡住；击退；避开", "usage_note_zh": "常接危险、灾厄或攻击（如 ward off evil / a blow）。" }
  ],
  "i_plus_1_notes": [
    {
      "target_item": "ward off",
      "item_type": "vocabulary",
      "why_here_zh": "高频奇幻/战斗动词短语，此处指抵御蔓延的疫病威胁。",
      "register_tag": "literary_archaic",
      "cloze_hint_en": "Should you seek Malenia's Blade, heed my warning and ____ the creeping blight."
    }
  ]
}
```
*(Offline fallback note: when running completely offline without a local LLM, Tier 0/1/2 lexical fields and `lemma`/`pos`/`zipf_score` still populate deterministically in `<30ms` from ECDICT + WordNet + `SUBTLEX`/`wordfreq` + phrasal-verb tables, while `syntactic_breakdown` gracefully degrades to rule-based clause splitting + local NMT `idiomatic_zh`.)*

#### 13.3 Seam 5 Contract: Unified Media Asset Storage Layout

* **Root Directory:**
  * **Linux:** `$XDG_DATA_HOME/lexigame/` (default `~/.local/share/lexigame/`)
  * **Windows:** `%APPDATA%\LexiGame\`
* **Subdirectories & Cross-Module Asset Keys:**
  * `lexigame.db` (SQLite 3 WAL database above)
  * `media/screenshots/<sha256_prefix_2>/<sha256>.webp` — deduplicated game ROI/context crops (WebP quality `82`, max dimensions `<= 1280x720` to stay compact beside games; referenced from OCR via `crop_artifact_id` / normalized `bbox_norm` so Cloze review blurs only the target word's pixel region)
  * `media/audio/<tts_voice_key>/<sha256(normalized_text)>.opus` (or `.wav`) — deterministic content-addressed TTS cache shared across in-game lookup and FSRS review (plus optional AnkiConnect / `.apkg` export of retained Dual-Coding cards).

---

### 14. Non-Flow-Breaking Pedagogical Loops & Timing Budgets

#### Loop A — In-Game Micro-Lookup (`<3s` Glance, `<50ms` Save)
1. **Passive Stream Highlighting:** Stabilized OCR subtitle renders in the floating side companion dock. `lore_filter` suppresses proper nouns; `$i+1$` estimator highlights at most $2$ target units per line.
2. **Instant Micro-Inspection:** Player clicks a word or drags a chunk/sentence (or triggers hotkey region snip):
   * **Flow-First Default (Action/Combat):** Opens compact drawer directly at **Tier 2** (`context_sense_zh` + IPA + auto/1-click TTS + `register_tag`), allowing `<3s` comprehension and immediate return to gameplay.
   * **Scaffolded Mode (Turn-based/CRPG/VN):** Opens at **Tier 0/1** nudge; pressing `Space` or clicking reveals Tier 2 (leveraging Finn & Metcalfe's scaffolded retrieval in low-time-pressure games).
3. **Zero-Friction Save (`S` or 1-Click Bookmark):** Writes `fsrs_cards` (if new) + `card_contexts` (attaching current screenshot crop + target bbox mask + sentence) in `<50ms` via SQLite WAL transaction, and queues asynchronous TTS caching off-thread.

#### Loop B — Post-Session / Inter-Match Cloze Mini-Review (`2–5 min`)
Triggered gently on game exit, between multiplayer queues, or via hotkey—never forced mid-gameplay. Batch capped at **10–15 items** (prioritizing overdue FSRS cards with lowest $R$, followed by `New` cards captured in the just-ended session so same-day FSRS-5 $w_{17}/w_{18}$ transitions anchor freshly noticed words!).

```text
[Present Cloze Card: sentence with {{c1::target}} blanked + blurred/masked game screenshot]
   │
   ├── User recalls mentally / types stem ──▶ [Reveal & Play TTS] ──▶ Tier 0/2/3 shown
   │      ├── No hints used ──▶ Suggest Again(1) / Hard(2) / Good(3) / Easy(4)
   │      └── Tier 1 hint used ─▶ Cap suggestion at Hard(2) / Good(3) (Hint Guard)
   │
   └── User stuck ──▶ Press [Hint] (Tier 0: POS/root -> Tier 1: sense clue + first letter -> Tier 2: unblur + L1)
          └── Full reveal required ──▶ Default rating = Again(1)
   │
   ▼
[FSRS-5 Update via fsrs-rs / ts-fsrs / py-fsrs -> Insert fsrs_review_logs -> Next Card]
```

#### Loop C — Weekly Background Calibration & FSRS Parameter Optimization
* **Personal FSRS Optimizer Activation:** Until a user accumulates **$\ge 200$ authentic rows in `fsrs_review_logs`**, LexiGame uses the official FSRS-5 default 19-parameter vector. Once $\ge 200\text{–}400$ clean logs accumulate, a background worker runs `fsrs-rs` `compute_parameters` (every 7 days or 100 new reviews), stores the personalized `fsrs_params_json` in `user_profile`, and never blocks foreground gameplay.

---

## References (Verified Peer-Reviewed & Canonical Sources)

1. Biber, D., & Conrad, S. (2009). *Register, Genre, and Style*. Cambridge University Press.
2. Bjork, R. A. (1994). Memory and metamemory considerations in the training of human beings. In J. Metcalfe & A. P. Shimamura (Eds.), *Metacognition: Knowing about knowing* (pp. 185–205). MIT Press.
3. Csikszentmihalyi, M. (1990). *Flow: The Psychology of Optimal Experience*. Harper & Row.
4. Finn, B., & Metcalfe, J. (2010). Scaffolding feedback to maximize long-term error correction. *Memory & Cognition*, 38(7), 951–961.
5. Grice, H. P. (1975). Logic and conversation. In P. Cole & J. L. Morgan (Eds.), *Syntax and Semantics, Vol. 3: Speech Acts* (pp. 41–58). Academic Press.
6. Krashen, S. D. (1982). *Principles and Practice in Second Language Acquisition*. Pergamon Press.
7. Krashen, S. D. (1985). *Inquiries and Insights*. Alemany Press.
8. Krashen, S. D., & Terrell, T. D. (1983). *The Natural Approach: Language Acquisition in the Classroom*. Alemany Press / Pergamon.
9. Laufer, B., & Hulstijn, J. H. (2001). Incidental vocabulary acquisition in a second language: The construct of task-induced involvement. *Applied Linguistics*, 22(1), 1–26.
10. Lewis, M. (1993). *The Lexical Approach: The State of ELT and a Way Forward*. Language Teaching Publications.
11. Lewis, M. (Ed.). (2000). *Teaching Collocation: Further Developments in the Lexical Approach*. Language Teaching Publications.
12. Nation, I. S. P. (2006). How large a vocabulary is needed for reading and listening? *The Canadian Modern Language Review*, 63(1), 59–82.
13. Nation, I. S. P., & Beglar, D. (2007). A vocabulary size test. *The Language Teacher*, 31(7), 9–13.
14. Paivio, A. (1971). *Imagery and Verbal Processes*. Holt, Rinehart & Winston.
15. Paivio, A. (1986). *Mental Representations: A Dual Coding Approach*. Oxford University Press.
16. Perfetti, C. A. (2007). Reading ability: Lexical quality to comprehension. *Scientific Studies of Reading*, 11(4), 357–383.
17. Roediger, H. L., & Karpicke, J. D. (2006). Test-enhanced learning: Taking memory tests improves long-term retention. *Psychological Science*, 17(3), 249–255.
18. Schmidt, R. W. (1990). The role of consciousness in second language learning. *Applied Linguistics*, 11(2), 129–158.
19. Slamecka, N. J., & Graf, P. (1978). The generation effect: Delineation of a phenomenon. *Journal of Experimental Psychology: Human Learning and Memory*, 4(6), 592–604.
20. Swain, M. (1985). Communicative competence: Some roles of comprehensible input and comprehensible output in its development. In S. Gass & C. Madden (Eds.), *Input in Second Language Acquisition* (pp. 235–253). Newbury House.
21. Sweller, J. (1988). Cognitive load during problem solving: Effects on learning. *Cognitive Science*, 12(2), 257–285.
22. Taylor, W. L. (1953). "Cloze procedure": A new tool for measuring readability. *Journalism Quarterly*, 30(4), 415–433.
23. Uchihara, T., Webb, S., & Yanagisawa, A. (2019). The effects of repetition on incidental vocabulary learning: A meta-analysis of correlational studies. *Language Learning*, 69(3), 559–599.
24. van Heuven, W. J. B., Mandera, P., Keuleers, E., & Brysbaert, M. (2014). SUBTLEX-UK: A new and improved word frequency database for British English. *The Quarterly Journal of Experimental Psychology*, 67(6), 1176–1190.
25. Webb, S. (2007). The effects of repetition on vocabulary knowledge. *Applied Linguistics*, 28(1), 46–65.
26. Woźniak, P. A. (1990). *Optimization of learning*. Master's thesis / SuperMemo 2 specification.
27. Yanagisawa, A., Webb, S., & Uchihara, A. (2020). How do different forms of glossing contribute to L2 vocabulary learning from reading? A meta-regression analysis. *Studies in Second Language Acquisition*, 42(2), 411–438.
28. Ye, J., & Open Spaced Repetition (`open-spaced-repetition`). FSRS-4.5 / FSRS-5 specification (`awesome-fsrs/wiki/The-Algorithm`), `srs-benchmark`, `fsrs-rs`, `py-fsrs`, and `ts-fsrs`.
