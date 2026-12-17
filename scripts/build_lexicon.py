#!/usr/bin/env python3
"""LexiGame Offline Lexicon SQLite Builder & Self-Test (Python 3 stdlib only).

Builds a self-contained, read-only-ready SQLite database (`lexicon.db`) from the
offline seeds under `data/` (zero internet / zero third-party Python deps), with
optional ingestion flags for full ECDICT, SUBTLEX-US, CMUdict, and Kaikki dumps.

Usage:
  python3 scripts/build_lexicon.py --output data/lexicon.db
  python3 scripts/build_lexicon.py --output data/lexicon.db --self-test
  python3 scripts/build_lexicon.py --download-full --output data/lexicon.db
"""

from __future__ import annotations

import argparse
import csv
import gzip
import json
import math
import os
import re
import sqlite3
import sys
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

# Source bitmask constants matching docs/research/nlp-and-translation.md §2.4
SRC_ECDICT = 1
SRC_KAIKKI = 2
SRC_OEWN = 4
SRC_GAMELEX = 8
SRC_CORE_SEED = 16
SRC_MOBY_PD = 32
SRC_CMUDICT = 64

SCHEMA_VERSION = "1"

# Deterministic ARPABET -> US IPA mapping for CMUdict ingestion
ARPABET_TO_IPA: dict[str, str] = {
    "AA": "ɑ",
    "AA0": "ɑ",
    "AA1": "ˈɑː",
    "AA2": "ˌɑː",
    "AE": "æ",
    "AE0": "æ",
    "AE1": "ˈæ",
    "AE2": "ˌæ",
    "AH": "ə",
    "AH0": "ə",
    "AH1": "ˈʌ",
    "AH2": "ˌʌ",
    "AO": "ɔ",
    "AO0": "ɔ",
    "AO1": "ˈɔː",
    "AO2": "ˌɔː",
    "AW": "aʊ",
    "AW0": "aʊ",
    "AW1": "ˈaʊ",
    "AW2": "ˌaʊ",
    "AY": "aɪ",
    "AY0": "aɪ",
    "AY1": "ˈaɪ",
    "AY2": "ˌaɪ",
    "B": "b",
    "CH": "tʃ",
    "D": "d",
    "DH": "ð",
    "EH": "ɛ",
    "EH0": "ɛ",
    "EH1": "ˈɛ",
    "EH2": "ˌɛ",
    "ER": "ər",
    "ER0": "ər",
    "ER1": "ˈɜːr",
    "ER2": "ˌɜːr",
    "EY": "eɪ",
    "EY0": "eɪ",
    "EY1": "ˈeɪ",
    "EY2": "ˌeɪ",
    "F": "f",
    "G": "ɡ",
    "HH": "h",
    "IH": "ɪ",
    "IH0": "ɪ",
    "IH1": "ˈɪ",
    "IH2": "ˌɪ",
    "IY": "i",
    "IY0": "i",
    "IY1": "ˈiː",
    "IY2": "ˌiː",
    "JH": "dʒ",
    "K": "k",
    "L": "l",
    "M": "m",
    "N": "n",
    "NG": "ŋ",
    "OW": "oʊ",
    "OW0": "oʊ",
    "OW1": "ˈoʊ",
    "OW2": "ˌoʊ",
    "OY": "ɔɪ",
    "OY0": "ɔɪ",
    "OY1": "ˈɔɪ",
    "OY2": "ˌɔɪ",
    "P": "p",
    "R": "r",
    "S": "s",
    "SH": "ʃ",
    "T": "t",
    "TH": "θ",
    "UH": "ʊ",
    "UH0": "ʊ",
    "UH1": "ˈʊ",
    "UH2": "ˌʊ",
    "UW": "u",
    "UW0": "u",
    "UW1": "ˈuː",
    "UW2": "ˌuː",
    "V": "v",
    "W": "w",
    "Y": "j",
    "Z": "z",
    "ZH": "ʒ",
}

# ECDICT exchange codes -> (coarse_pos, morph_tag)
ECDICT_EXCHANGE_MAP: dict[str, tuple[str, str]] = {
    "p": ("VERB", "VBD"),
    "d": ("VERB", "VBN"),
    "i": ("VERB", "VBG"),
    "3": ("VERB", "VBZ"),
    "s": ("NOUN", "NNS"),
    "r": ("ADJ", "JJR"),
    "t": ("ADJ", "JJS"),
}

# Hand-curated heteronyms & inflected surface IPA overrides
DEFAULT_IPA_OVERRIDES: list[tuple[str, str, str, str]] = [
    ("slain", "VERB", "/sleɪn/", "/sleɪn/"),
    ("slew", "VERB", "/sluː/", "/sluː/"),
    ("wrought", "VERB", "/rɔːt/", "/rɔːt/"),
    ("wrought", "ADJ", "/rɔːt/", "/rɔːt/"),
    ("smote", "VERB", "/smoʊt/", "/sməʊt/"),
    ("smitten", "VERB", "/ˈsmɪtən/", "/ˈsmɪtən/"),
    ("brethren", "NOUN", "/ˈbreðrən/", "/ˈbreðrən/"),
    ("besought", "VERB", "/bɪˈsɔːt/", "/bɪˈsɔːt/"),
    ("forborne", "VERB", "/fɔːrˈbɔːrn/", "/fɔːˈbɔːn/"),
    ("forbore", "VERB", "/fɔːrˈbɔːr/", "/fɔːˈbɔː/"),
    ("forsaken", "VERB", "/fərˈseɪkən/", "/fəˈseɪkən/"),
    ("forsook", "VERB", "/fərˈsʊk/", "/fəˈsʊk/"),
    ("bereft", "VERB", "/bɪˈreft/", "/bɪˈreft/"),
    ("clad", "VERB", "/klæd/", "/klæd/"),
    ("shod", "VERB", "/ʃɑːd/", "/ʃɒd/"),
    ("riven", "VERB", "/ˈrɪvən/", "/ˈrɪvən/"),
    ("shriven", "VERB", "/ˈʃrɪvən/", "/ˈʃrɪvən/"),
    ("cleft", "VERB", "/kleft/", "/kleft/"),
    ("cloven", "VERB", "/ˈkloʊvən/", "/ˈkləʊvən/"),
    ("forbade", "VERB", "/fərˈbæd/", "/fəˈbæd/"),
    ("forbidden", "VERB", "/fərˈbɪdən/", "/fəˈbɪdən/"),
    ("fought", "VERB", "/fɔːt/", "/fɔːt/"),
    ("sought", "VERB", "/sɔːt/", "/sɔːt/"),
    ("taught", "VERB", "/tɔːt/", "/tɔːt/"),
    ("caught", "VERB", "/kɔːt/", "/kɔːt/"),
    ("brought", "VERB", "/brɔːt/", "/brɔːt/"),
    ("bought", "VERB", "/bɔːt/", "/bɔːt/"),
    ("thought", "VERB", "/θɔːt/", "/θɔːt/"),
    ("read", "VERB", "/riːd/", "/riːd/"),
    ("read", "VBD", "/red/", "/red/"),
    ("read", "VBN", "/red/", "/red/"),
    ("bow", "NOUN", "/boʊ/", "/bəʊ/"),
    ("bow", "VERB", "/baʊ/", "/baʊ/"),
    ("lead", "VERB", "/liːd/", "/liːd/"),
    ("lead", "NOUN", "/led/", "/led/"),
    ("tear", "VERB", "/ter/", "/teə/"),
    ("tear", "NOUN", "/tɪr/", "/tɪə/"),
    ("wind", "NOUN", "/wɪnd/", "/wɪnd/"),
    ("wind", "VERB", "/waɪnd/", "/waɪnd/"),
    ("wound", "NOUN", "/wuːnd/", "/wuːnd/"),
    ("wound", "VERB", "/waʊnd/", "/waʊnd/"),
    ("live", "VERB", "/lɪv/", "/lɪv/"),
    ("live", "ADJ", "/laɪv/", "/laɪv/"),
    ("use", "VERB", "/juːz/", "/juːz/"),
    ("use", "NOUN", "/juːs/", "/juːs/"),
    ("close", "VERB", "/kloʊz/", "/kləʊz/"),
    ("close", "ADJ", "/kloʊs/", "/kləʊs/"),
    ("suspect", "NOUN", "/ˈsʌspekt/", "/ˈsʌspekt/"),
    ("suspect", "VERB", "/səˈspekt/", "/səˈspekt/"),
    ("augment", "VERB", "/ɔːɡˈment/", "/ɔːɡˈment/"),
    ("augment", "NOUN", "/ˈɔːɡmənt/", "/ˈɔːɡmənt/"),
    ("rebel", "NOUN", "/ˈrebəl/", "/ˈrebəl/"),
    ("rebel", "VERB", "/rɪˈbel/", "/rɪˈbel/"),
    ("present", "NOUN", "/ˈprezənt/", "/ˈprezənt/"),
    ("present", "VERB", "/prɪˈzent/", "/prɪˈzent/"),
    ("record", "NOUN", "/ˈrekərd/", "/ˈrekɔːd/"),
    ("record", "VERB", "/rɪˈkɔːrd/", "/rɪˈkɔːd/"),
    ("sow", "VERB", "/soʊ/", "/səʊ/"),
    ("sow", "NOUN", "/saʊ/", "/saʊ/"),
    ("row", "NOUN", "/roʊ/", "/rəʊ/"),
    ("row", "VERB", "/raʊ/", "/raʊ/"),
    ("children", "NOUN", "/ˈtʃɪldrən/", "/ˈtʃɪldrən/"),
    ("women", "NOUN", "/ˈwɪmɪn/", "/ˈwɪmɪn/"),
    ("men", "NOUN", "/men/", "/men/"),
    ("knives", "NOUN", "/naɪvz/", "/naɪvz/"),
    ("thieves", "NOUN", "/θiːvz/", "/θiːvz/"),
    ("elves", "NOUN", "/elvz/", "/elvz/"),
    ("dwarves", "NOUN", "/dwɔːrvz/", "/dwɔːvz/"),
]

DDL_STATEMENTS = """
PRAGMA page_size = 4096;
PRAGMA foreign_keys = OFF;

DROP TABLE IF EXISTS entries;
DROP TABLE IF EXISTS inflections;
DROP TABLE IF EXISTS mwe_lexicon;
DROP TABLE IF EXISTS ipa_overrides;
DROP TABLE IF EXISTS known_words;
DROP TABLE IF EXISTS contractions;
DROP TABLE IF EXISTS grammar_patterns;
DROP TABLE IF EXISTS lexicon_meta;

CREATE TABLE entries (
    id              INTEGER PRIMARY KEY,
    word            TEXT NOT NULL COLLATE NOCASE,
    word_lower      TEXT NOT NULL UNIQUE,
    ipa_us          TEXT,
    ipa_uk          TEXT,
    pos_dist        TEXT,
    definition_en   TEXT,
    translation_zh  TEXT NOT NULL,
    collins         INTEGER DEFAULT 0,
    oxford          INTEGER DEFAULT 0,
    tags            TEXT,
    bnc_rank        INTEGER DEFAULT 0,
    frq_rank        INTEGER DEFAULT 0,
    subtlex_zipf    REAL,
    exchange        TEXT,
    is_gaming_slang INTEGER DEFAULT 0,
    source_flags    INTEGER DEFAULT 1,
    cefr            TEXT,
    is_archaic_real INTEGER DEFAULT 0
);
CREATE INDEX idx_entries_lower ON entries(word_lower);

CREATE TABLE inflections (
    surface_lower   TEXT NOT NULL,
    coarse_pos      TEXT NOT NULL,
    lemma_lower     TEXT NOT NULL,
    morph_tag       TEXT NOT NULL,
    morph_note      TEXT,
    PRIMARY KEY (surface_lower, coarse_pos, lemma_lower, morph_tag)
) WITHOUT ROWID;
CREATE INDEX idx_infl_surface ON inflections(surface_lower);

CREATE TABLE mwe_lexicon (
    id              INTEGER PRIMARY KEY,
    phrase_lower    TEXT NOT NULL UNIQUE,
    category        TEXT NOT NULL,
    separable       INTEGER DEFAULT 0,
    pos             TEXT,
    ipa_us          TEXT,
    english_cue     TEXT,
    translation_zh  TEXT NOT NULL,
    explanation_zh  TEXT,
    example_en      TEXT,
    tags            TEXT,
    register_tag    TEXT DEFAULT 'everyday',
    subtlex_zipf    REAL
);
CREATE INDEX idx_mwe_phrase ON mwe_lexicon(phrase_lower);

CREATE TABLE ipa_overrides (
    word_lower      TEXT NOT NULL,
    coarse_pos      TEXT NOT NULL DEFAULT 'ANY',
    ipa_us          TEXT,
    ipa_uk          TEXT,
    PRIMARY KEY (word_lower, coarse_pos)
) WITHOUT ROWID;

CREATE TABLE known_words (
    word_lower      TEXT PRIMARY KEY,
    source_flags    INTEGER NOT NULL DEFAULT 16
) WITHOUT ROWID;

CREATE TABLE contractions (
    surface_lower   TEXT PRIMARY KEY,
    expansion       TEXT NOT NULL,
    lemma_lower     TEXT NOT NULL,
    coarse_pos      TEXT NOT NULL,
    note            TEXT
) WITHOUT ROWID;

CREATE TABLE grammar_patterns (
    id              TEXT PRIMARY KEY,
    section         TEXT NOT NULL,
    trigger_text    TEXT NOT NULL,
    payload_json    TEXT NOT NULL
) WITHOUT ROWID;
CREATE INDEX idx_grammar_section ON grammar_patterns(section);

CREATE TABLE lexicon_meta (
    key             TEXT PRIMARY KEY,
    value           TEXT NOT NULL
) WITHOUT ROWID;
"""


def arpabet_to_ipa(arpabet_phones: str) -> str:
    """Deterministically convert space-delimited ARPABET tokens into /IPA/."""
    parts: list[str] = []
    for tok in arpabet_phones.strip().split():
        ipa = ARPABET_TO_IPA.get(tok)
        if ipa:
            parts.append(ipa)
        else:
            base = re.sub(r"[012]$", "", tok)
            parts.append(ARPABET_TO_IPA.get(base, base.lower()))
    return "/" + "".join(parts) + "/" if parts else ""


def format_ipa(raw: str | None) -> str | None:
    if not raw:
        return None
    s = raw.strip()
    if not s:
        return None
    if not s.startswith("/"):
        s = "/" + s
    if not s.endswith("/"):
        s = s + "/"
    return s


def load_json(path: Path) -> Any:
    with path.open("r", encoding="utf-8") as f:
        return json.load(f)


def upsert_entry(conn: sqlite3.Connection, row: dict[str, Any]) -> None:
    conn.execute(
        """
        INSERT INTO entries (
            word, word_lower, ipa_us, ipa_uk, pos_dist, definition_en,
            translation_zh, collins, oxford, tags, bnc_rank, frq_rank,
            subtlex_zipf, exchange, is_gaming_slang, source_flags, cefr, is_archaic_real
        ) VALUES (
            :word, :word_lower, :ipa_us, :ipa_uk, :pos_dist, :definition_en,
            :translation_zh, :collins, :oxford, :tags, :bnc_rank, :frq_rank,
            :subtlex_zipf, :exchange, :is_gaming_slang, :source_flags, :cefr, :is_archaic_real
        )
        ON CONFLICT(word_lower) DO UPDATE SET
            ipa_us = COALESCE(NULLIF(entries.ipa_us, ''), excluded.ipa_us),
            ipa_uk = COALESCE(NULLIF(entries.ipa_uk, ''), excluded.ipa_uk),
            pos_dist = COALESCE(NULLIF(entries.pos_dist, ''), excluded.pos_dist),
            definition_en = CASE
                WHEN entries.definition_en IS NULL OR entries.definition_en = '' THEN excluded.definition_en
                WHEN excluded.definition_en IS NULL OR excluded.definition_en = '' THEN entries.definition_en
                WHEN instr(entries.definition_en, excluded.definition_en) > 0 THEN entries.definition_en
                ELSE entries.definition_en || '; ' || excluded.definition_en
            END,
            translation_zh = CASE
                WHEN entries.translation_zh = '' THEN excluded.translation_zh
                WHEN excluded.translation_zh = '' THEN entries.translation_zh
                WHEN instr(entries.translation_zh, excluded.translation_zh) > 0 THEN entries.translation_zh
                ELSE entries.translation_zh || '；' || excluded.translation_zh
            END,
            collins = MAX(entries.collins, excluded.collins),
            oxford = MAX(entries.oxford, excluded.oxford),
            tags = TRIM(entries.tags || ' ' || excluded.tags),
            bnc_rank = CASE
                WHEN entries.bnc_rank = 0 THEN excluded.bnc_rank
                WHEN excluded.bnc_rank = 0 THEN entries.bnc_rank
                ELSE MIN(entries.bnc_rank, excluded.bnc_rank)
            END,
            frq_rank = CASE
                WHEN entries.frq_rank = 0 THEN excluded.frq_rank
                WHEN excluded.frq_rank = 0 THEN entries.frq_rank
                ELSE MIN(entries.frq_rank, excluded.frq_rank)
            END,
            subtlex_zipf = COALESCE(entries.subtlex_zipf, excluded.subtlex_zipf),
            exchange = COALESCE(NULLIF(entries.exchange, ''), excluded.exchange),
            is_gaming_slang = MAX(entries.is_gaming_slang, excluded.is_gaming_slang),
            source_flags = entries.source_flags | excluded.source_flags,
            cefr = COALESCE(NULLIF(entries.cefr, ''), excluded.cefr),
            is_archaic_real = MAX(entries.is_archaic_real, excluded.is_archaic_real)
        """,
        row,
    )


def ingest_core_seed(conn: sqlite3.Connection, core_path: Path) -> int:
    data = load_json(core_path)
    count = 0
    known_batch: list[tuple[str, int]] = []
    for item in data["entries"]:
        wl = item["word_lower"].strip().lower()
        tags = " ".join(item.get("tags", []))
        upsert_entry(
            conn,
            {
                "word": item["word"],
                "word_lower": wl,
                "ipa_us": item.get("ipa_us"),
                "ipa_uk": item.get("ipa_uk"),
                "pos_dist": item.get("pos_dist"),
                "definition_en": item.get("definition_en"),
                "translation_zh": item["translation_zh"],
                "collins": int(item.get("collins", 0)),
                "oxford": int(item.get("oxford", 0)),
                "tags": tags,
                "bnc_rank": int(item.get("bnc_rank", 0)),
                "frq_rank": int(item.get("frq_rank", 0)),
                "subtlex_zipf": item.get("subtlex_zipf"),
                "exchange": item.get("exchange"),
                "is_gaming_slang": 0,
                "source_flags": SRC_CORE_SEED,
                "cefr": item.get("cefr"),
                "is_archaic_real": 1 if item.get("is_archaic_real") else 0,
            },
        )
        known_batch.append((wl, SRC_CORE_SEED))
        count += 1
    conn.executemany(
        "INSERT INTO known_words(word_lower, source_flags) VALUES (?, ?) "
        "ON CONFLICT(word_lower) DO UPDATE SET source_flags = known_words.source_flags | excluded.source_flags",
        known_batch,
    )
    return count


def ingest_gaming_slang(conn: sqlite3.Connection, slang_path: Path) -> tuple[int, int]:
    data = load_json(slang_path)
    single_count = 0
    mwe_count = 0
    known_batch: list[tuple[str, int]] = []
    mwe_batch: list[tuple[Any, ...]] = []

    pos_map = {
        "NOUN": "n:100",
        "VERB": "v:100",
        "ADJ": "a:100",
        "ADV": "r:100",
        "INTJ": "i:100",
        "PHRASE": "phr:100",
    }

    for item in data["entries"]:
        term = item["term"]
        tl = item["term_lower"].strip().lower()
        kind = item["kind"]
        reg = item.get("register_tag", "gaming_slang")
        genres = " ".join(item.get("genres", []))
        tags = f"gaming {reg} {genres}".strip()
        is_slang = 1 if reg == "gaming_slang" else 0
        is_archaic = 1 if reg == "literary_archaic" else 0

        is_single = kind in ("single", "abbreviation") and " " not in tl and "-" not in tl
        if is_single:
            upsert_entry(
                conn,
                {
                    "word": term,
                    "word_lower": tl,
                    "ipa_us": item.get("ipa_us"),
                    "ipa_uk": None,
                    "pos_dist": pos_map.get(item.get("pos", "NOUN"), "n:100"),
                    "definition_en": item.get("english_cue"),
                    "translation_zh": item["zh"],
                    "collins": 0,
                    "oxford": 0,
                    "tags": tags,
                    "bnc_rank": 0,
                    "frq_rank": 0,
                    "subtlex_zipf": item.get("zipf_est"),
                    "exchange": None,
                    "is_gaming_slang": is_slang,
                    "source_flags": SRC_GAMELEX,
                    "cefr": None,
                    "is_archaic_real": is_archaic,
                },
            )
            known_batch.append((tl, SRC_GAMELEX))
            single_count += 1

        # Add multi-word items, phrasal verbs, idioms, collocations, and hyphenated gaming slang to mwe_lexicon
        if not is_single or kind in ("phrasal_verb", "idiom", "collocation"):
            cat = kind if kind in ("phrasal_verb", "idiom", "collocation") else "gaming_slang"
            mwe_batch.append(
                (
                    tl,
                    cat,
                    1 if item.get("separable") else 0,
                    item.get("pos"),
                    item.get("ipa_us"),
                    item.get("english_cue"),
                    item["zh"],
                    item.get("explanation_zh"),
                    item.get("example_en"),
                    tags,
                    reg,
                    item.get("zipf_est"),
                )
            )
            mwe_count += 1

    conn.executemany(
        "INSERT INTO known_words(word_lower, source_flags) VALUES (?, ?) "
        "ON CONFLICT(word_lower) DO UPDATE SET source_flags = known_words.source_flags | excluded.source_flags",
        known_batch,
    )
    conn.executemany(
        """
        INSERT OR REPLACE INTO mwe_lexicon (
            phrase_lower, category, separable, pos, ipa_us, english_cue,
            translation_zh, explanation_zh, example_en, tags, register_tag, subtlex_zipf
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        mwe_batch,
    )
    return single_count, mwe_count


def ingest_irregular_inflections(conn: sqlite3.Connection, infl_path: Path) -> tuple[int, int]:
    data = load_json(infl_path)
    infl_rows: list[tuple[str, str, str, str, str]] = []
    contr_rows: list[tuple[str, str, str, str, str]] = []
    known_batch: list[tuple[str, int]] = []
    exchange_by_lemma: dict[str, list[str]] = {}

    for verb in data["irregular_verbs"]:
        lemma = verb["lemma"].lower()
        ex_parts: list[str] = []
        for f in verb["forms"]:
            surf = f["surface"].lower()
            tag = f["tag"]
            note = f["note"]
            infl_rows.append((surf, "VERB", lemma, tag, note))
            known_batch.append((surf, SRC_CORE_SEED))
            if tag == "VBD":
                ex_parts.append(f"p:{surf}")
            elif tag == "VBN":
                ex_parts.append(f"d:{surf}")
            elif tag == "VBG":
                ex_parts.append(f"i:{surf}")
            elif tag == "VBZ":
                ex_parts.append(f"3:{surf}")
        if ex_parts:
            exchange_by_lemma[lemma] = ex_parts

    for noun in data["irregular_nouns"]:
        surf = noun["surface"].lower()
        lemma = noun["lemma"].lower()
        infl_rows.append((surf, noun.get("coarse_pos", "NOUN"), lemma, noun["tag"], noun["note"]))
        known_batch.append((surf, SRC_CORE_SEED))

    for comp in data["irregular_comparatives"]:
        surf = comp["surface"].lower()
        lemma = comp["lemma"].lower()
        infl_rows.append((surf, comp["coarse_pos"], lemma, comp["tag"], comp["note"]))
        known_batch.append((surf, SRC_CORE_SEED))

    for arch in data["archaic_pronouns_and_particles"]:
        surf = arch["surface"].lower()
        lemma = arch["lemma"].lower()
        infl_rows.append((surf, arch["coarse_pos"], lemma, arch["tag"], arch["note"]))
        known_batch.append((surf, SRC_CORE_SEED))

    for contr in data["contractions"]:
        surf = contr["surface"].lower()
        lemma = contr["lemma"].lower()
        cpos = contr["coarse_pos"]
        note = contr["note"]
        contr_rows.append((surf, contr["expansion"], lemma, cpos, note))
        infl_rows.append((surf, cpos, lemma, "CONTR", note))

    conn.executemany(
        "INSERT OR REPLACE INTO inflections (surface_lower, coarse_pos, lemma_lower, morph_tag, morph_note) "
        "VALUES (?, ?, ?, ?, ?)",
        infl_rows,
    )
    conn.executemany(
        "INSERT OR REPLACE INTO contractions (surface_lower, expansion, lemma_lower, coarse_pos, note) "
        "VALUES (?, ?, ?, ?, ?)",
        contr_rows,
    )
    conn.executemany(
        "INSERT INTO known_words(word_lower, source_flags) VALUES (?, ?) "
        "ON CONFLICT(word_lower) DO UPDATE SET source_flags = known_words.source_flags | excluded.source_flags",
        known_batch,
    )
    # Backfill entries.exchange on irregular verb lemmas
    for lemma, parts in exchange_by_lemma.items():
        ex_str = "/".join(dict.fromkeys(parts))
        conn.execute(
            "UPDATE entries SET exchange = COALESCE(NULLIF(exchange, ''), ?) WHERE word_lower = ?",
            (ex_str, lemma),
        )
    return len(infl_rows), len(contr_rows)


def ingest_grammar_patterns(conn: sqlite3.Connection, gp_path: Path) -> int:
    data = load_json(gp_path)
    rows: list[tuple[str, str, str, str]] = []

    for idx, item in enumerate(data.get("subordinators", [])):
        rows.append((f"sub:{idx}:{item['trigger']}", "subordinator", item["trigger"], json.dumps(item, ensure_ascii=False)))
    for idx, item in enumerate(data.get("relative_markers", [])):
        rows.append((f"rel:{idx}:{item['trigger']}", "relative_marker", item["trigger"], json.dumps(item, ensure_ascii=False)))
    for item in data.get("inversion_triggers", []):
        rows.append((f"inv:{item['id']}", "inversion_trigger", ",".join(item["leading_tokens"]), json.dumps(item, ensure_ascii=False)))
    for idx, item in enumerate(data.get("conditional_and_fixed_frames", [])):
        rows.append((f"frm:{idx}:{item['frame']}", "fixed_frame", item["frame"], json.dumps(item, ensure_ascii=False)))
    for key in ("passive_and_participial_markers", "archaic_syntax_markers", "phrasal_verb_particles"):
        if key in data:
            rows.append((f"cfg:{key}", key, key, json.dumps(data[key], ensure_ascii=False)))
    for item in data.get("tense_aspect_templates", []):
        rows.append((f"tam:{item['key']}", "tense_aspect", item["key"], json.dumps(item, ensure_ascii=False)))

    conn.executemany(
        "INSERT OR REPLACE INTO grammar_patterns (id, section, trigger_text, payload_json) VALUES (?, ?, ?, ?)",
        rows,
    )
    return len(rows)


def ingest_ipa_overrides(conn: sqlite3.Connection) -> int:
    conn.executemany(
        "INSERT OR REPLACE INTO ipa_overrides (word_lower, coarse_pos, ipa_us, ipa_uk) VALUES (?, ?, ?, ?)",
        DEFAULT_IPA_OVERRIDES,
    )
    return len(DEFAULT_IPA_OVERRIDES)


def ingest_moby_wordlist(conn: sqlite3.Connection, moby_path: Path) -> int:
    if moby_path.suffix == ".gz":
        with gzip.open(moby_path, "rt", encoding="utf-8", errors="ignore") as f:
            words = [w.strip().lower() for w in f if w.strip()]
    else:
        with moby_path.open("r", encoding="utf-8", errors="ignore") as f:
            words = [
                w.strip().lower()
                for w in f
                if w.strip() and w.strip().islower() and w.strip().isalpha() and len(w.strip()) >= 2
            ]
            words.extend(["a", "i"])

    batch = [(w, SRC_MOBY_PD) for w in set(words)]
    conn.executemany(
        "INSERT INTO known_words(word_lower, source_flags) VALUES (?, ?) "
        "ON CONFLICT(word_lower) DO UPDATE SET source_flags = known_words.source_flags | excluded.source_flags",
        batch,
    )
    return len(batch)


def parse_ecdict_exchange(exchange: str, lemma_lower: str) -> list[tuple[str, str, str, str, str]]:
    """Parse ECDICT exchange field (`p:slew/d:slain/i:slaying/3:slays/0:slay/1:d`)."""
    out: list[tuple[str, str, str, str, str]] = []
    if not exchange:
        return out
    parts = [p.strip() for p in exchange.split("/") if ":" in p]
    base_lemma = lemma_lower
    for part in parts:
        k, v = part.split(":", 1)
        if k == "0" and v:
            base_lemma = v.lower()
            break
    for part in parts:
        k, v = part.split(":", 1)
        if k in ECDICT_EXCHANGE_MAP and v:
            cpos, mtag = ECDICT_EXCHANGE_MAP[k]
            out.append((v.lower(), cpos, base_lemma, mtag, f"ECDICT {mtag} of '{base_lemma}'"))
    return out


def ingest_ecdict(conn: sqlite3.Connection, ecdict_csv: Path) -> tuple[int, int, int]:
    """Ingest full skywind3000/ECDICT CSV (770k+ entries)."""
    entries_batch: list[tuple[Any, ...]] = []
    infl_batch: list[tuple[str, str, str, str, str]] = []
    mwe_batch: list[tuple[Any, ...]] = []
    known_batch: list[tuple[str, int]] = []
    n_entries = 0
    n_infl = 0
    n_mwe = 0

    def flush() -> None:
        if entries_batch:
            conn.executemany(
                """
                INSERT INTO entries (
                    word, word_lower, ipa_us, ipa_uk, pos_dist, definition_en,
                    translation_zh, collins, oxford, tags, bnc_rank, frq_rank,
                    subtlex_zipf, exchange, is_gaming_slang, source_flags, cefr, is_archaic_real
                ) VALUES (?, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, 0, ?, NULL, 0)
                ON CONFLICT(word_lower) DO UPDATE SET
                    ipa_us = COALESCE(NULLIF(entries.ipa_us, ''), excluded.ipa_us),
                    pos_dist = COALESCE(NULLIF(entries.pos_dist, ''), excluded.pos_dist),
                    definition_en = COALESCE(NULLIF(entries.definition_en, ''), excluded.definition_en),
                    translation_zh = CASE
                        WHEN entries.translation_zh = '' THEN excluded.translation_zh
                        ELSE entries.translation_zh
                    END,
                    collins = MAX(entries.collins, excluded.collins),
                    oxford = MAX(entries.oxford, excluded.oxford),
                    tags = TRIM(entries.tags || ' ' || excluded.tags),
                    bnc_rank = CASE
                        WHEN entries.bnc_rank = 0 THEN excluded.bnc_rank
                        WHEN excluded.bnc_rank = 0 THEN entries.bnc_rank
                        ELSE MIN(entries.bnc_rank, excluded.bnc_rank)
                    END,
                    frq_rank = CASE
                        WHEN entries.frq_rank = 0 THEN excluded.frq_rank
                        WHEN excluded.frq_rank = 0 THEN entries.frq_rank
                        ELSE MIN(entries.frq_rank, excluded.frq_rank)
                    END,
                    exchange = COALESCE(NULLIF(entries.exchange, ''), excluded.exchange),
                    source_flags = entries.source_flags | excluded.source_flags
                """,
                entries_batch,
            )
            entries_batch.clear()
        if infl_batch:
            conn.executemany(
                "INSERT OR IGNORE INTO inflections (surface_lower, coarse_pos, lemma_lower, morph_tag, morph_note) "
                "VALUES (?, ?, ?, ?, ?)",
                infl_batch,
            )
            infl_batch.clear()
        if mwe_batch:
            conn.executemany(
                """
                INSERT OR IGNORE INTO mwe_lexicon (
                    phrase_lower, category, separable, pos, ipa_us, english_cue,
                    translation_zh, explanation_zh, example_en, tags, register_tag, subtlex_zipf
                ) VALUES (?, ?, 0, ?, ?, ?, ?, NULL, NULL, ?, 'everyday', NULL)
                """,
                mwe_batch,
            )
            mwe_batch.clear()
        if known_batch:
            conn.executemany(
                "INSERT INTO known_words(word_lower, source_flags) VALUES (?, ?) "
                "ON CONFLICT(word_lower) DO UPDATE SET source_flags = known_words.source_flags | excluded.source_flags",
                known_batch,
            )
            known_batch.clear()

    with ecdict_csv.open("r", encoding="utf-8", errors="replace", newline="") as f:
        reader = csv.DictReader(f)
        for row in reader:
            word = (row.get("word") or "").strip()
            if not word:
                continue
            wl = word.lower()
            zh = (row.get("translation") or "").strip().replace("\\n", "; ")
            if not zh:
                continue
            defn = (row.get("definition") or "").strip().replace("\\n", "; ")
            ipa = format_ipa(row.get("phonetic"))
            pos = (row.get("pos") or "").strip()
            collins = int(row.get("collins") or 0) if str(row.get("collins") or "").isdigit() else 0
            oxford = int(row.get("oxford") or 0) if str(row.get("oxford") or "").isdigit() else 0
            tag = (row.get("tag") or "").strip()
            bnc = int(row.get("bnc") or 0) if str(row.get("bnc") or "").isdigit() else 0
            frq = int(row.get("frq") or 0) if str(row.get("frq") or "").isdigit() else 0
            ex = (row.get("exchange") or "").strip()

            if " " in wl:
                mwe_batch.append((wl, "collocation", pos or None, ipa, defn or None, zh, tag or None))
                n_mwe += 1
            else:
                entries_batch.append(
                    (word, wl, ipa, pos or None, defn or None, zh, collins, oxford, tag, bnc, frq, ex or None, SRC_ECDICT)
                )
                known_batch.append((wl, SRC_ECDICT))
                n_entries += 1
                parsed = parse_ecdict_exchange(ex, wl)
                infl_batch.extend(parsed)
                n_infl += len(parsed)

            if len(entries_batch) >= 5000 or len(mwe_batch) >= 5000:
                flush()

    flush()
    return n_entries, n_infl, n_mwe


def ingest_subtlex(conn: sqlite3.Connection, subtlex_path: Path) -> int:
    """Ingest SUBTLEX-US TSV/CSV (`Word`, `SUBTLWF` or `Lg10WF` or `Zipf`) to update Zipf scores."""
    updates: list[tuple[float, str]] = []
    with subtlex_path.open("r", encoding="utf-8", errors="replace", newline="") as f:
        sample = f.read(2048)
        f.seek(0)
        dialect = csv.excel_tab if "\t" in sample else csv.excel
        reader = csv.DictReader(f, dialect=dialect)
        for row in reader:
            word = (row.get("Word") or row.get("word") or "").strip().lower()
            if not word:
                continue
            zipf: float | None = None
            if row.get("Zipf"):
                try:
                    zipf = float(row["Zipf"])
                except ValueError:
                    pass
            elif row.get("SUBTLWF"):
                try:
                    fpm = float(row["SUBTLWF"])
                    if fpm > 0:
                        zipf = round(math.log10(fpm) + 3.0, 3)
                except ValueError:
                    pass
            elif row.get("FREQcount"):
                try:
                    cnt = float(row["FREQcount"])
                    if cnt > 0:
                        zipf = round(math.log10((cnt + 1.0) / 51.0) + 3.0, 3)
                except ValueError:
                    pass
            if zipf is not None:
                updates.append((zipf, word))
                if len(updates) >= 5000:
                    conn.executemany("UPDATE entries SET subtlex_zipf = ? WHERE word_lower = ?", updates)
                    updates.clear()
    if updates:
        conn.executemany("UPDATE entries SET subtlex_zipf = ? WHERE word_lower = ?", updates)
    return conn.execute("SELECT COUNT(*) FROM entries WHERE subtlex_zipf IS NOT NULL").fetchone()[0]


def ingest_cmudict(conn: sqlite3.Connection, cmudict_path: Path) -> int:
    """Ingest CMUdict ARPABET pronunciation dictionary into ipa_overrides & entries."""
    batch: list[tuple[str, str, str]] = []
    total = 0
    with cmudict_path.open("r", encoding="latin-1", errors="ignore") as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith(";;;"):
                continue
            if "  " in line:
                word_raw, phones = line.split("  ", 1)
            elif " " in line:
                word_raw, phones = line.split(" ", 1)
            else:
                continue
            # Skip alternate variant markers like WORD(2) unless primary
            if "(" in word_raw:
                continue
            wl = word_raw.strip().lower()
            ipa = arpabet_to_ipa(phones)
            if ipa:
                batch.append((wl, "ANY", ipa))
                total += 1
            if len(batch) >= 5000:
                conn.executemany(
                    "INSERT OR IGNORE INTO ipa_overrides (word_lower, coarse_pos, ipa_us, ipa_uk) VALUES (?, ?, ?, NULL)",
                    batch,
                )
                batch.clear()
    if batch:
        conn.executemany(
            "INSERT OR IGNORE INTO ipa_overrides (word_lower, coarse_pos, ipa_us, ipa_uk) VALUES (?, ?, ?, NULL)",
            batch,
        )
    return total


def ingest_kaikki(conn: sqlite3.Connection, kaikki_path: Path) -> int:
    """Filter English Wiktextract/Kaikki JSONL(.gz) for gaming/slang/archaic/phrasal entries."""
    target_topics = {"video games", "gaming", "role-playing games", "rpg", "slang", "idioms", "phrasal verbs", "archaic"}
    opener = gzip.open if kaikki_path.suffix == ".gz" else open
    added = 0
    with opener(kaikki_path, "rt", encoding="utf-8", errors="ignore") as f:
        for line in f:
            if not line.strip():
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            if obj.get("lang_code") not in (None, "en"):
                continue
            word = (obj.get("word") or "").strip()
            if not word:
                continue
            senses = obj.get("senses") or []
            matched_glosses: list[str] = []
            matched_topics: set[str] = set()
            for s in senses:
                topics = {t.lower() for t in (s.get("topics") or [])}
                cats = {c.lower() for c in (s.get("categories") or [])}
                tags = {t.lower() for t in (s.get("tags") or [])}
                hit = (topics | tags) & target_topics or any(k in c for c in cats for k in ("video game", "slang", "archaic", "phrasal"))
                if hit:
                    matched_topics |= (topics | tags) & target_topics
                    glosses = s.get("glosses") or []
                    if glosses:
                        matched_glosses.append(glosses[0])
            if not matched_glosses:
                continue
            ipa_us = None
            for snd in obj.get("sounds") or []:
                if snd.get("ipa"):
                    ipa_us = format_ipa(snd["ipa"])
                    break
            wl = word.lower()
            defn = "; ".join(matched_glosses[:3])
            is_slang = 1 if ("video games" in matched_topics or "gaming" in matched_topics or "slang" in matched_topics) else 0
            is_archaic = 1 if "archaic" in matched_topics else 0
            if " " in wl:
                conn.execute(
                    """
                    INSERT OR IGNORE INTO mwe_lexicon (
                        phrase_lower, category, separable, pos, ipa_us, english_cue,
                        translation_zh, explanation_zh, example_en, tags, register_tag, subtlex_zipf
                    ) VALUES (?, ?, 0, ?, ?, ?, ?, NULL, NULL, ?, ?, NULL)
                    """,
                    (
                        wl,
                        "gaming_slang" if is_slang else "idiom",
                        obj.get("pos"),
                        ipa_us,
                        defn,
                        defn,
                        " ".join(sorted(matched_topics)),
                        "gaming_slang" if is_slang else "everyday",
                    ),
                )
            else:
                upsert_entry(
                    conn,
                    {
                        "word": word,
                        "word_lower": wl,
                        "ipa_us": ipa_us,
                        "ipa_uk": None,
                        "pos_dist": obj.get("pos"),
                        "definition_en": defn,
                        "translation_zh": defn,
                        "collins": 0,
                        "oxford": 0,
                        "tags": " ".join(sorted(matched_topics)),
                        "bnc_rank": 0,
                        "frq_rank": 0,
                        "subtlex_zipf": None,
                        "exchange": None,
                        "is_gaming_slang": is_slang,
                        "source_flags": SRC_KAIKKI,
                        "cefr": None,
                        "is_archaic_real": is_archaic,
                    },
                )
            added += 1
    return added


def download_full_datasets(cache_dir: Path) -> dict[str, Path]:
    """Download open MIT/BSD dictionaries (ECDICT, CMUdict) when requested via --download-full."""
    cache_dir.mkdir(parents=True, exist_ok=True)
    downloaded: dict[str, Path] = {}

    ecdict_zip = cache_dir / "ecdict.zip"
    ecdict_csv = cache_dir / "ecdict.csv"
    if not ecdict_csv.exists():
        url = "https://github.com/skywind3000/ECDICT/releases/download/1.0.28/ecdict-sqlite-28.zip"
        csv_url = "https://raw.githubusercontent.com/skywind3000/ECDICT/master/ecdict.csv"
        print(f"Downloading ECDICT (MIT) from {csv_url} ...", file=sys.stderr)
        try:
            urllib.request.urlretrieve(csv_url, ecdict_csv)
            downloaded["ecdict"] = ecdict_csv
        except (urllib.error.URLError, OSError) as exc:
            print(f"Warning: failed to download ECDICT ({exc}); trying release zip fallback...", file=sys.stderr)
            try:
                urllib.request.urlretrieve(url, ecdict_zip)
                with zipfile.ZipFile(ecdict_zip, "r") as zf:
                    for name in zf.namelist():
                        if name.endswith(".csv"):
                            zf.extract(name, cache_dir)
                            (cache_dir / name).rename(ecdict_csv)
                            downloaded["ecdict"] = ecdict_csv
                            break
            except Exception as exc2:
                print(f"Warning: ECDICT download unavailable ({exc2}).", file=sys.stderr)
    else:
        downloaded["ecdict"] = ecdict_csv

    cmudict_path = cache_dir / "cmudict.dict"
    if not cmudict_path.exists():
        cmu_url = "https://raw.githubusercontent.com/cmusphinx/cmudict/master/cmudict.dict"
        print(f"Downloading CMUdict (BSD) from {cmu_url} ...", file=sys.stderr)
        try:
            urllib.request.urlretrieve(cmu_url, cmudict_path)
            downloaded["cmudict"] = cmudict_path
        except (urllib.error.URLError, OSError) as exc:
            print(f"Warning: CMUdict download unavailable ({exc}).", file=sys.stderr)
    else:
        downloaded["cmudict"] = cmudict_path

    print(
        "Note: SUBTLEX-US (CC-BY-SA) and Kaikki English Wiktionary JSONL (CC-BY-SA 3.0) can be passed "
        "manually via --subtlex <path> and --kaikki <path>.",
        file=sys.stderr,
    )
    return downloaded


def build_database(args: argparse.Namespace) -> dict[str, Any]:
    data_dir = Path(args.data_dir).resolve()
    output_path = Path(args.output).resolve()
    output_path.parent.mkdir(parents=True, exist_ok=True)

    core_path = data_dir / "core_lexicon_seed.json"
    slang_path = data_dir / "gaming_slang.json"
    infl_path = data_dir / "irregular_inflections.json"
    grammar_path = data_dir / "grammar_patterns.json"
    moby_gz = data_dir / "moby_english_words.txt.gz"
    sys_words = Path("/usr/share/dict/linux.words")

    for req in (core_path, slang_path, infl_path, grammar_path):
        if not req.exists():
            raise FileNotFoundError(f"Required seed file missing: {req}")

    ecdict_path = Path(args.ecdict).resolve() if args.ecdict else None
    subtlex_path = Path(args.subtlex).resolve() if args.subtlex else None
    cmudict_path = Path(args.cmudict).resolve() if args.cmudict else None
    kaikki_path = Path(args.kaikki).resolve() if args.kaikki else None

    if args.download_full:
        dl = download_full_datasets(Path(args.cache_dir).resolve())
        ecdict_path = ecdict_path or dl.get("ecdict")
        cmudict_path = cmudict_path or dl.get("cmudict")

    tmp_fd, tmp_name = tempfile.mkstemp(prefix=".lexicon_", suffix=".db.tmp", dir=str(output_path.parent))
    os.close(tmp_fd)
    tmp_path = Path(tmp_name)

    t0 = time.perf_counter()
    try:
        conn = sqlite3.connect(str(tmp_path))
        conn.executescript(DDL_STATEMENTS)
        conn.execute("BEGIN")

        core_cnt = ingest_core_seed(conn, core_path)
        slang_single_cnt, mwe_cnt = ingest_gaming_slang(conn, slang_path)
        infl_cnt, contr_cnt = ingest_irregular_inflections(conn, infl_path)
        grammar_cnt = ingest_grammar_patterns(conn, grammar_path)
        ipa_cnt = ingest_ipa_overrides(conn)

        moby_cnt = 0
        if not args.skip_moby:
            moby_src = Path(args.moby).resolve() if args.moby else (moby_gz if moby_gz.exists() else sys_words)
            if moby_src.exists():
                moby_cnt = ingest_moby_wordlist(conn, moby_src)

        ecdict_cnt = 0
        if ecdict_path and ecdict_path.exists():
            ecdict_cnt, _, _ = ingest_ecdict(conn, ecdict_path)
        if subtlex_path and subtlex_path.exists():
            ingest_subtlex(conn, subtlex_path)
        if cmudict_path and cmudict_path.exists():
            ipa_cnt += ingest_cmudict(conn, cmudict_path)
        if kaikki_path and kaikki_path.exists():
            ingest_kaikki(conn, kaikki_path)

        total_entries = conn.execute("SELECT COUNT(*) FROM entries").fetchone()[0]
        total_infl = conn.execute("SELECT COUNT(*) FROM inflections").fetchone()[0]
        total_mwe = conn.execute("SELECT COUNT(*) FROM mwe_lexicon").fetchone()[0]
        total_ipa = conn.execute("SELECT COUNT(*) FROM ipa_overrides").fetchone()[0]
        total_known = conn.execute("SELECT COUNT(*) FROM known_words").fetchone()[0]
        total_contr = conn.execute("SELECT COUNT(*) FROM contractions").fetchone()[0]

        meta_rows = [
            ("schema_version", SCHEMA_VERSION),
            ("built_at_utc", datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")),
            ("entries_count", str(total_entries)),
            ("inflections_count", str(total_infl)),
            ("mwe_count", str(total_mwe)),
            ("ipa_overrides_count", str(total_ipa)),
            ("known_words_count", str(total_known)),
            ("contractions_count", str(total_contr)),
            ("grammar_patterns_count", str(grammar_cnt)),
            ("has_ecdict", "1" if ecdict_cnt > 0 else "0"),
            ("license_notice", "See THIRD_PARTY_NOTICES.md (Core/Moby PD + Gaming/Grammar MIT + optional ECDICT MIT / SUBTLEX/Kaikki CC-BY-SA)"),
        ]
        conn.executemany("INSERT OR REPLACE INTO lexicon_meta (key, value) VALUES (?, ?)", meta_rows)
        conn.commit()

        # Optimize for fast read-only mmap querying without WAL sidecars
        conn.execute("PRAGMA journal_mode = DELETE")
        conn.execute("ANALYZE")
        conn.execute("VACUUM")
        conn.close()

        tmp_path.chmod(0o644)
        tmp_path.replace(output_path)
    except Exception:
        if tmp_path.exists():
            tmp_path.unlink(missing_ok=True)
        raise

    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    return {
        "output": str(output_path),
        "size_bytes": output_path.stat().st_size,
        "build_ms": round(elapsed_ms, 2),
        "core_seed_rows": core_cnt,
        "gaming_single_rows": slang_single_cnt,
        "entries_count": total_entries,
        "inflections_count": total_infl,
        "mwe_count": total_mwe,
        "ipa_overrides_count": total_ipa,
        "known_words_count": total_known,
        "contractions_count": total_contr,
        "grammar_patterns_count": grammar_cnt,
        "moby_words_loaded": moby_cnt,
    }


def run_self_test(db_path: Path) -> dict[str, Any]:
    """Verify schema, integrity, morphological lookups, lore isolation, and <30ms query latency."""
    if not db_path.exists():
        raise FileNotFoundError(f"Database not found for self-test: {db_path}")

    uri = f"file:{db_path}?mode=ro"
    conn = sqlite3.connect(uri, uri=True)
    conn.execute("PRAGMA mmap_size = 268435456")

    # 1. Integrity & table/index verification
    qc = conn.execute("PRAGMA quick_check").fetchone()[0]
    if qc != "ok":
        raise AssertionError(f"SQLite quick_check failed: {qc}")

    tables = {
        r[0]
        for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()
    }
    expected_tables = {
        "entries",
        "inflections",
        "mwe_lexicon",
        "ipa_overrides",
        "known_words",
        "contractions",
        "grammar_patterns",
        "lexicon_meta",
    }
    missing_tables = expected_tables - tables
    if missing_tables:
        raise AssertionError(f"Missing tables: {missing_tables}")

    # 2. Verify required columns expected by lexigame-nlp
    entry_cols = {r[1] for r in conn.execute("PRAGMA table_info(entries)").fetchall()}
    for col in (
        "id", "word", "word_lower", "ipa_us", "ipa_uk", "pos_dist", "definition_en",
        "translation_zh", "collins", "oxford", "tags", "bnc_rank", "frq_rank",
        "subtlex_zipf", "exchange", "is_gaming_slang", "source_flags",
    ):
        assert col in entry_cols, f"Missing entries column: {col}"

    # 3. Morphology & irregular inflection checks
    morph_cases = [
        ("slain", "slay", "VBN"),
        ("wrought", "work", "VBN"),
        ("cast", "cast", "VBD"),
        ("beset", "beset", "VBN"),
        ("smitten", "smite", "VBN"),
        ("brethren", "brother", "NNS"),
        ("bound", "bind", "VBN"),
        ("forsaken", "forsake", "VBN"),
        ("besought", "beseech", "VBN"),
        ("better", "good", "JJR"),
        ("won't", "will", "CONTR"),
    ]
    for surface, expected_lemma, expected_tag in morph_cases:
        rows = conn.execute(
            "SELECT lemma_lower, morph_tag FROM inflections WHERE surface_lower = ?",
            (surface,),
        ).fetchall()
        assert any(r[0] == expected_lemma and r[1] == expected_tag for r in rows), (
            f"Inflection miss for {surface}: got {rows}, expected ({expected_lemma}, {expected_tag})"
        )
        ent = conn.execute(
            "SELECT word_lower, ipa_us, definition_en, translation_zh, subtlex_zipf FROM entries WHERE word_lower = ?",
            (expected_lemma,),
        ).fetchone()
        assert ent and ent[2] and ent[3], f"Base lemma missing full definition for {expected_lemma}: {ent}"

    # 4. Archaic-but-real vs invented fantasy proper-noun checks
    for real_word in ("tarnished", "blight", "forsaken", "thwart", "vanquish", "omen", "parchment", "visage", "strife", "oath"):
        row = conn.execute(
            "SELECT word_lower, is_archaic_real, subtlex_zipf FROM entries WHERE word_lower = ?",
            (real_word,),
        ).fetchone()
        assert row is not None and row[2] > 1.5, f"Archaic-real word missing or low Zipf: {real_word}"

    for fake_lore in ("malenia", "elphael", "novigrad", "artorias", "mithril"):
        ent = conn.execute("SELECT 1 FROM entries WHERE word_lower = ?", (fake_lore,)).fetchone()
        kw = conn.execute("SELECT 1 FROM known_words WHERE word_lower = ?", (fake_lore,)).fetchone()
        assert ent is None and kw is None, f"Invented fantasy proper noun leaked into real lexicon: {fake_lore}"

    # 5. Gaming slang + MWE + heteronym IPA checks
    aggro = conn.execute(
        "SELECT is_gaming_slang, ipa_us, translation_zh FROM entries WHERE word_lower = 'aggro'"
    ).fetchone()
    assert aggro and aggro[0] == 1 and aggro[1], f"aggro check failed: {aggro}"

    slay_slang = conn.execute(
        "SELECT is_gaming_slang FROM entries WHERE word_lower = 'slay'"
    ).fetchone()
    assert slay_slang and slay_slang[0] == 0, "slay should be literary/real English (is_gaming_slang=0)"

    ward_off = conn.execute(
        "SELECT category, separable, translation_zh FROM mwe_lexicon WHERE phrase_lower = 'ward off'"
    ).fetchone()
    assert ward_off and ward_off[0] == "phrasal_verb" and ward_off[1] == 1, f"ward off check failed: {ward_off}"

    bow_n = conn.execute("SELECT ipa_us FROM ipa_overrides WHERE word_lower='bow' AND coarse_pos='NOUN'").fetchone()
    bow_v = conn.execute("SELECT ipa_us FROM ipa_overrides WHERE word_lower='bow' AND coarse_pos='VERB'").fetchone()
    assert bow_n and bow_v and bow_n[0] != bow_v[0], "Heteronym bow IPA split failed"

    # 6. Latency benchmark (1,000 indexed lookups)
    probe_words = ["slay", "aggro", "parry", "tarnished", "blight", "citadel", "oath", "usurp", "stamina", "malenia"]
    latencies_ms: list[float] = []
    for i in range(1000):
        w = probe_words[i % len(probe_words)]
        t_start = time.perf_counter()
        conn.execute("SELECT lemma_lower, morph_tag FROM inflections WHERE surface_lower = ?", (w,)).fetchall()
        conn.execute("SELECT word, ipa_us, definition_en, translation_zh, subtlex_zipf FROM entries WHERE word_lower = ?", (w,)).fetchone()
        conn.execute("SELECT 1 FROM known_words WHERE word_lower = ?", (w,)).fetchone()
        latencies_ms.append((time.perf_counter() - t_start) * 1000.0)

    latencies_ms.sort()
    mean_ms = sum(latencies_ms) / len(latencies_ms)
    p95_ms = latencies_ms[int(len(latencies_ms) * 0.95)]
    max_ms = latencies_ms[-1]
    assert p95_ms < 5.0, f"Query p95 latency too high: {p95_ms:.3f} ms"

    counts = {
        "entries": conn.execute("SELECT COUNT(*) FROM entries").fetchone()[0],
        "inflections": conn.execute("SELECT COUNT(*) FROM inflections").fetchone()[0],
        "mwe_lexicon": conn.execute("SELECT COUNT(*) FROM mwe_lexicon").fetchone()[0],
        "ipa_overrides": conn.execute("SELECT COUNT(*) FROM ipa_overrides").fetchone()[0],
        "known_words": conn.execute("SELECT COUNT(*) FROM known_words").fetchone()[0],
        "contractions": conn.execute("SELECT COUNT(*) FROM contractions").fetchone()[0],
        "grammar_patterns": conn.execute("SELECT COUNT(*) FROM grammar_patterns").fetchone()[0],
    }
    conn.close()

    return {
        "status": "PASS",
        "db_path": str(db_path),
        "quick_check": qc,
        "counts": counts,
        "latency_1000_queries_ms": {
            "mean": round(mean_ms, 4),
            "p95": round(p95_ms, 4),
            "max": round(max_ms, 4),
        },
    }


def main() -> int:
    repo_root = Path(__file__).resolve().parent.parent
    default_data = repo_root / "data"
    default_out = default_data / "lexicon.db"

    parser = argparse.ArgumentParser(description="Build and verify LexiGame offline SQLite lexicon.db")
    parser.add_argument("--data-dir", default=str(default_data), help="Directory containing JSON seed datasets")
    parser.add_argument("--output", default=str(default_out), help="Target lexicon.db path")
    parser.add_argument("--moby", default=None, help="Optional path to Moby lowercase wordlist (.txt or .txt.gz)")
    parser.add_argument("--skip-moby", action="store_true", help="Skip loading 355k Moby Public Domain wordlist")
    parser.add_argument("--ecdict", default=None, help="Optional path to full ecdict.csv (770k+ entries)")
    parser.add_argument("--subtlex", default=None, help="Optional path to SUBTLEX-US TSV/CSV")
    parser.add_argument("--cmudict", default=None, help="Optional path to cmudict.dict")
    parser.add_argument("--kaikki", default=None, help="Optional path to Kaikki English Wiktionary JSONL(.gz)")
    parser.add_argument("--download-full", action="store_true", help="Download MIT/BSD ECDICT & CMUdict into cache")
    parser.add_argument("--cache-dir", default=str(default_data / ".cache"), help="Download cache directory")
    parser.add_argument("--self-test", action="store_true", help="Build (if missing) and verify schema, lookups & latency")
    parser.add_argument("--self-test-only", action="store_true", help="Verify an existing lexicon.db without rebuilding")
    args = parser.parse_args()

    out_path = Path(args.output).resolve()
    if not args.self_test_only:
        build_info = build_database(args)
        print(json.dumps({"build": build_info}, indent=2, ensure_ascii=False))

    if args.self_test or args.self_test_only:
        test_info = run_self_test(out_path)
        print(json.dumps({"self_test": test_info}, indent=2, ensure_ascii=False))

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
