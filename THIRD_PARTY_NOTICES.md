# Third-Party Notices & Dataset Attributions

> **License Boundary Notice:** LexiGame's application source code (Rust workspace crates and Python build/bridge scripts) is licensed separately under **MIT OR Apache-2.0**. Bundled and optional lexical databases, pre-trained OCR/TTS models, and system libraries remain governed by their respective licenses below. In particular, when Share-Alike datasets (`CC-BY-SA 3.0` / `CC-BY-SA 4.0`) such as Kaikki/Wiktionary or SUBTLEX-US are compiled into `lexicon.db`, **`lexicon.db` is distributed as an independent data artifact under CC-BY-SA 4.0 / attribution compliance**, cleanly separated from the MIT/Apache-2.0 application binary.

---

## 1. Application Code vs. Data & Model Separation

| Artifact / Component | Scope | License | Distribution Model |
| :--- | :--- | :--- | :--- |
| **LexiGame Application Binaries (`lexigame`, `lexigame-ctl`) & Crates** | `crates/**`, `helpers/**`, `scripts/**`, `packaging/**` | **MIT OR Apache-2.0** | Compiled binary / source |
| **Default Offline Seed & Compiled `data/lexicon.db`** | `data/*.json`, `data/moby_english_words.txt.gz`, default `data/lexicon.db` | **MIT** + **Public Domain** (Moby Words) | Bundled read-only SQLite DB |
| **Optional Full-Coverage `lexicon.db` (with `--subtlex` / `--kaikki`)** | User-built `lexicon.db` when ingesting CC-BY-SA corpora | **CC-BY-SA 4.0** (data artifact only) | Built locally via `scripts/build_lexicon.py` |
| **On-Demand OCR / TTS Runtime Libraries & Weights** | `PP-OCRv4/v5`, `onnxruntime`, `Kokoro-82M`, `Piper` | **Apache-2.0** / **MIT** (GPLv3 `espeak-ng` isolated) | Downloaded separately via `scripts/fetch_ocr_models.py` |

---

## 2. Bundled Offline Lexicon Datasets (`data/`)

### 2.1 LexiGame Curated Offline Seeds
- **Files:** `data/core_lexicon_seed.json`, `data/gaming_slang.json`, `data/irregular_inflections.json`, `data/grammar_patterns.json`, `data/frequency_bands.json`
- **License:** MIT License (Original LexiGame project curation)
- **Notes:** Includes curated gaming terminology, phrasal verbs, idioms, irregular English inflections/contractions, syntactic clause patterns, and core/literary-archaic vocabulary cues. Zipf thresholds and IRT calibration parameters are derived from published SLA formulas (van Heuven et al., 2014; Nation, 2006).

### 2.2 Moby Lexicon Project (Public Domain Wordlist)
- **File:** `data/moby_english_words.txt.gz` (derived lowercase alphabetic word index from Fedora `words` 3.0 `/usr/share/dict/linux.words`)
- **Author:** Grady Ward
- **License:** **Public Domain** (`LicenseRef-Fedora-Public-Domain`; placed into the public domain on June 1, 1996: *"Use, sell, rework, excerpt and use in any way on any platform."*)
- **Role in LexiGame:** Provides offline OOV/spelling validation in the `known_words` SQLite table so `lore_filter` distinguishes obscure real English words from invented fantasy proper nouns.

---

## 3. Optional Full-Coverage Lexicon Sources (`scripts/build_lexicon.py`)

When users build an extended `lexicon.db` using `--ecdict`, `--subtlex`, `--cmudict`, `--kaikki`, or `--download-full`, the following third-party licenses and attributions apply:

### 3.1 ECDICT (`skywind3000/ECDICT`)
- **Source:** https://github.com/skywind3000/ECDICT
- **License:** **MIT License**
- **Attribution:** Copyright (c) skywind3000. Provides ~770k+ English-Chinese dictionary entries, IPA phonetics, Collins/Oxford/exam tags, BNC/COCA ranks, and `exchange` morphological tags.

### 3.2 Open English WordNet (OEWN)
- **Source:** https://en-word.net/
- **License:** **CC-BY 4.0** (Creative Commons Attribution 4.0 International)
- **Attribution:** Open English WordNet contributors (derived from Princeton WordNet, Princeton University).

### 3.3 SUBTLEX-US (Word Frequency & Zipf Scale)
- **Citations:**
  - Brysbaert, M., & New, B. (2009). *Moving beyond Kučera and Francis: A critical evaluation of current word frequency norms and the introduction of a new and improved word frequency measure for American English.* Behavior Research Methods, 41(4), 977–990.
  - van Heuven, W. J. B., Mandera, P., Keuleers, E., & Brysbaert, M. (2014). *SUBTLEX-UK: A new and improved word frequency database for British English.* Quarterly Journal of Experimental Psychology, 67(6), 1176–1190.
- **License:** **CC-BY-SA** / Academic Attribution Share-Alike (for derived word-frequency tables distributed in `lexicon.db`).

### 3.4 Kaikki.org / Wiktextract (English Wiktionary Extract)
- **Source:** https://kaikki.org/dictionary/English/ (extracted by Tatu Ylonen's `wiktextract` from English Wiktionary)
- **License:** **CC-BY-SA 3.0** (and GFDL)
- **Attribution:** Wiktionary contributors & Kaikki.org / Wiktextract. If Kaikki extracts are compiled into a redistributed `lexicon.db`, that database file must retain CC-BY-SA attribution and Share-Alike terms.

### 3.5 Carnegie Mellon Pronouncing Dictionary (CMUdict) & `ipa-dict`
- **CMUdict Source:** https://github.com/cmusphinx/cmudict — **BSD-style Permissive License** (Carnegie Mellon University).
- **`ipa-dict` Source:** https://github.com/open-dict-data/ipa-dict — **MIT License**.

---

## 4. External OCR, TTS & Runtime Libraries

### 4.1 PP-OCRv4 / PP-OCRv5 & ONNX Runtime
- **PaddleOCR / PP-OCR ONNX Models:** **Apache License 2.0** (Baidu, Inc. / RapidOCR ONNX exports).
- **ONNX Runtime (`libonnxruntime.so` / `onnxruntime.dll`):** **MIT License** (Microsoft Corporation). Loaded dynamically at runtime (`ort` `load-dynamic`); not statically linked into LexiGame binaries.

### 4.2 TTS Engines & GPLv3+ Phonemizer Isolation
- **Kokoro-82M & `misaki` G2P:** **Apache License 2.0**.
- **Piper TTS:** **MIT License** (models vary between MIT/CC0; check individual voice cards).
- **eSpeak-NG / Speech Dispatcher Boundary (`GPLv3+`):** `espeak-ng` is licensed under **GPLv3+**. LexiGame **never statically or dynamically links `libespeak-ng`** into the MIT/Apache-2.0 Rust application binary. On Linux systems using the emergency CLI fallback, `espeak-ng` or `spd-say` is invoked strictly as a separate, user-installed external OS command via process pipes.

---

## 5. Key Core Rust & System Dependencies

- **SQLite 3** (bundled via `rusqlite`): **Public Domain**.
- **FSRS (`fsrs` / `fsrs-rs`)**: **MIT / Apache-2.0** (Open Spaced Repetition / Jarrett Ye).
- **UI & Graphics (`egui`, `softbuffer`, `tiny-skia`, `fontdb`, `ab_glyph`, `image`, `imageproc`, `fast_image_resize`)**: **MIT / Apache-2.0**.
- **Wayland / X11 / Portals / IPC (`smithay-client-toolkit`, `x11rb`, `ashpd`, `zbus`, `tokio`, `reqwest` with `rustls`)**: **MIT / Apache-2.0** (with `ring` BSD/ISC/MIT cryptography; zero `openssl-sys` or `alsa-sys` in default Linux builds).
- **Windows Platform APIs (`windows` crate, `rodio`, `cpal`)**: **MIT / Apache-2.0**.
