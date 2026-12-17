use std::path::{Path, PathBuf};
use std::sync::Arc;

use lexigame_types::{
    CardContext, CardState, FsrsCard, FsrsReviewLog, GameLoreEntry, GameplayHintMode,
    InteractionType, ItemType, LexiGameError, LexicalItem, LoreEntityType, LoreUserStatus,
    PromptType, RegisterTag, Result, ReviewRating, SentenceIPlus1Status, SourceMode, StoragePaths,
    UserProfile, FSRS5_DEFAULT_WEIGHTS,
};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};

const SCHEMA_VERSION: i32 = 1;

/// Full 9-table SQLite WAL DDL matching `learning-science.md` §13.1 and Seam 2 (`SourceMode`).
const SCHEMA_DDL_V1: &str = r#"
CREATE TABLE IF NOT EXISTS user_profile (
    id                  INTEGER PRIMARY KEY CHECK (id = 1),
    theta_zipf          REAL NOT NULL DEFAULT 4.00,
    theta_sigma         REAL NOT NULL DEFAULT 0.85,
    cefr_estimate       TEXT NOT NULL DEFAULT 'B1',
    desired_retention   REAL NOT NULL DEFAULT 0.90,
    fsrs_params_json    TEXT NOT NULL,
    fsrs_params_version INTEGER NOT NULL DEFAULT 5,
    gameplay_hint_mode  TEXT NOT NULL DEFAULT 'flow_instant' CHECK (gameplay_hint_mode IN ('flow_instant', 'scaffolded')),
    daily_review_cap    INTEGER NOT NULL DEFAULT 30,
    updated_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS lexical_items (
    item_id             INTEGER PRIMARY KEY AUTOINCREMENT,
    lemma               TEXT NOT NULL,
    surface_display     TEXT NOT NULL,
    item_type           TEXT NOT NULL CHECK (item_type IN ('word', 'phrasal_verb', 'collocation', 'idiom_frame', 'gaming_slang', 'pattern')),
    pos                 TEXT NOT NULL DEFAULT '',
    ipa                 TEXT,
    zipf_score          REAL,
    bnc_coca_band       INTEGER,
    cefr_level          TEXT,
    is_oxford_3k        INTEGER NOT NULL DEFAULT 0,
    is_oxford_5k        INTEGER NOT NULL DEFAULT 0,
    dict_payload_json   TEXT,
    user_known_override INTEGER NOT NULL DEFAULT 0,
    seen_count          INTEGER NOT NULL DEFAULT 0,
    lookup_count        INTEGER NOT NULL DEFAULT 0,
    distinct_games_cnt  INTEGER NOT NULL DEFAULT 0,
    first_seen_at       INTEGER,
    last_seen_at        INTEGER,
    UNIQUE(lemma, item_type, pos)
);

CREATE TABLE IF NOT EXISTS game_lore_lexicon (
    lore_id             INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id             TEXT NOT NULL,
    surface_norm        TEXT NOT NULL,
    entity_type         TEXT NOT NULL DEFAULT 'unknown' CHECK (entity_type IN ('person', 'place', 'item', 'faction', 'neologism', 'unknown')),
    auto_flag_score     REAL NOT NULL DEFAULT 0.0,
    user_status         TEXT NOT NULL DEFAULT 'auto_filtered' CHECK (user_status IN ('auto_filtered', 'ignored_lore', 'accepted_vocab')),
    seen_count          INTEGER NOT NULL DEFAULT 1,
    updated_at          INTEGER NOT NULL,
    UNIQUE(game_id, surface_norm)
);

CREATE TABLE IF NOT EXISTS learning_sessions (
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

CREATE TABLE IF NOT EXISTS encounter_events (
    encounter_id        INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id          INTEGER REFERENCES learning_sessions(session_id) ON DELETE SET NULL,
    game_id             TEXT NOT NULL,
    capture_mode        TEXT NOT NULL CHECK (capture_mode IN ('subtitle_watch', 'screen_snip', 'cursor_snip')),
    raw_sentence        TEXT NOT NULL,
    translated_zh       TEXT,
    clause_breakdown_json TEXT,
    register_tag        TEXT,
    i_plus_1_status     TEXT CHECK (i_plus_1_status IN ('i+0', 'i+1', 'i+2+')),
    sentence_coverage   REAL,
    dwell_ms            INTEGER NOT NULL DEFAULT 0,
    was_full_translated INTEGER NOT NULL DEFAULT 0,
    screenshot_path     TEXT,
    screenshot_sha256   TEXT,
    roi_bbox_json       TEXT,
    ocr_confidence      REAL,
    created_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS encounter_tokens (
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

CREATE TABLE IF NOT EXISTS fsrs_cards (
    card_id             INTEGER PRIMARY KEY AUTOINCREMENT,
    item_id             INTEGER NOT NULL REFERENCES lexical_items(item_id) ON DELETE CASCADE,
    sense_id            TEXT NOT NULL DEFAULT 'default',
    prompt_type         TEXT NOT NULL DEFAULT 'cloze' CHECK (prompt_type IN ('cloze', 'chunk_recall', 'pattern_cloze')),
    state               INTEGER NOT NULL DEFAULT 0 CHECK (state IN (0, 1, 2, 3)),
    step                INTEGER NOT NULL DEFAULT 0,
    stability           REAL NOT NULL DEFAULT 0.0,
    difficulty          REAL NOT NULL DEFAULT 0.0,
    elapsed_days        INTEGER NOT NULL DEFAULT 0,
    scheduled_days      INTEGER NOT NULL DEFAULT 0,
    reps                INTEGER NOT NULL DEFAULT 0,
    lapses              INTEGER NOT NULL DEFAULT 0,
    due_at              INTEGER NOT NULL,
    last_review_at      INTEGER,
    suspended           INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL,
    UNIQUE(item_id, sense_id)
);

CREATE TABLE IF NOT EXISTS card_contexts (
    context_id          INTEGER PRIMARY KEY AUTOINCREMENT,
    card_id             INTEGER NOT NULL REFERENCES fsrs_cards(card_id) ON DELETE CASCADE,
    encounter_id        INTEGER REFERENCES encounter_events(encounter_id) ON DELETE SET NULL,
    game_id             TEXT NOT NULL,
    sentence_text       TEXT NOT NULL,
    cloze_masked_text   TEXT NOT NULL,
    target_span_start   INTEGER NOT NULL,
    target_span_end     INTEGER NOT NULL,
    target_bbox_rel_json TEXT,
    hint_tier0_struct   TEXT,
    hint_tier1_cue      TEXT,
    context_sense_zh    TEXT NOT NULL,
    literal_gloss_zh    TEXT,
    register_tag        TEXT,
    pragmatic_note      TEXT,
    clause_breakdown_json TEXT,
    screenshot_crop_path TEXT,
    tts_audio_path      TEXT,
    tts_voice_key       TEXT,
    is_primary          INTEGER NOT NULL DEFAULT 0,
    times_shown_in_review INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS fsrs_review_logs (
    log_id              INTEGER PRIMARY KEY AUTOINCREMENT,
    card_id             INTEGER NOT NULL REFERENCES fsrs_cards(card_id) ON DELETE CASCADE,
    context_id_shown    INTEGER REFERENCES card_contexts(context_id) ON DELETE SET NULL,
    rating              INTEGER NOT NULL CHECK (rating IN (1, 2, 3, 4)),
    state_before        INTEGER NOT NULL,
    stability_before    REAL NOT NULL,
    difficulty_before   REAL NOT NULL,
    elapsed_days        INTEGER NOT NULL,
    scheduled_days      INTEGER NOT NULL,
    review_duration_ms  INTEGER,
    max_hint_tier_used  INTEGER NOT NULL DEFAULT 0,
    reviewed_at         INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_fsrs_cards_due ON fsrs_cards(suspended, due_at);
CREATE INDEX IF NOT EXISTS idx_encounter_events_game ON encounter_events(game_id, created_at);
CREATE INDEX IF NOT EXISTS idx_encounter_tokens_item ON encounter_tokens(item_id, interaction_type);
CREATE INDEX IF NOT EXISTS idx_lore_lookup ON game_lore_lexicon(game_id, surface_norm);
CREATE INDEX IF NOT EXISTS idx_review_logs_card ON fsrs_review_logs(card_id, reviewed_at);
"#;

/// Session lifecycle record (`learning_sessions` table).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LearningSession {
    pub session_id: i64,
    pub game_id: String,
    pub game_title: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub lines_captured: u32,
    pub lookups_count: u32,
    pub cards_created: u32,
    pub cards_reviewed: u32,
    pub theta_start: Option<f32>,
    pub theta_end: Option<f32>,
}

/// Stabilized OCR utterance / snip encounter (`encounter_events` table).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EncounterEvent {
    pub encounter_id: i64,
    pub session_id: Option<i64>,
    pub game_id: String,
    pub capture_mode: SourceMode,
    pub raw_sentence: String,
    pub translated_zh: Option<String>,
    pub clause_breakdown_json: Option<String>,
    pub register_tag: Option<RegisterTag>,
    pub i_plus_1_status: Option<SentenceIPlus1Status>,
    pub sentence_coverage: Option<f32>,
    pub dwell_ms: u64,
    pub was_full_translated: bool,
    pub screenshot_path: Option<String>,
    pub screenshot_sha256: Option<String>,
    pub roi_bbox_json: Option<String>,
    pub ocr_confidence: Option<f32>,
    pub created_at: i64,
}

/// Input for recording an `encounter_events` row.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEncounterEvent {
    pub session_id: Option<i64>,
    pub game_id: String,
    pub capture_mode: SourceMode,
    pub raw_sentence: String,
    pub translated_zh: Option<String>,
    pub clause_breakdown_json: Option<String>,
    pub register_tag: Option<RegisterTag>,
    pub i_plus_1_status: Option<SentenceIPlus1Status>,
    pub sentence_coverage: Option<f32>,
    pub dwell_ms: u64,
    pub was_full_translated: bool,
    pub screenshot_path: Option<String>,
    pub screenshot_sha256: Option<String>,
    pub roi_bbox_json: Option<String>,
    pub ocr_confidence: Option<f32>,
    pub created_at: i64,
}

/// Token-level encounter link (`encounter_tokens` table).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EncounterToken {
    pub token_id: i64,
    pub encounter_id: i64,
    pub item_id: i64,
    pub surface_form: String,
    pub char_start: usize,
    pub char_end: usize,
    pub interaction_type: InteractionType,
    pub hint_tier_reached: u8,
    pub created_at: i64,
}

/// Input for recording a token encounter.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEncounterToken {
    pub encounter_id: i64,
    pub item_id: i64,
    pub surface_form: String,
    pub char_start: usize,
    pub char_end: usize,
    pub interaction_type: InteractionType,
    pub hint_tier_reached: u8,
    pub created_at: i64,
}

/// Input for upserting a canonical `lexical_items` record.
#[derive(Debug, Clone, PartialEq)]
pub struct NewLexicalItem {
    pub lemma: String,
    pub surface_display: String,
    pub item_type: ItemType,
    pub pos: String,
    pub ipa: Option<String>,
    pub zipf_score: Option<f32>,
    pub bnc_coca_band: Option<u32>,
    pub cefr_level: Option<String>,
    pub is_oxford_3k: bool,
    pub is_oxford_5k: bool,
    pub dict_payload_json: Option<String>,
    pub now_ms: i64,
}

/// Input for inserting a multimodal `card_contexts` row.
#[derive(Debug, Clone, PartialEq)]
pub struct NewCardContext {
    pub encounter_id: Option<i64>,
    pub game_id: String,
    pub sentence_text: String,
    pub cloze_masked_text: String,
    pub target_span_start: usize,
    pub target_span_end: usize,
    pub target_bbox_rel_json: Option<String>,
    pub hint_tier0_struct: Option<String>,
    pub hint_tier1_cue: Option<String>,
    pub context_sense_zh: String,
    pub literal_gloss_zh: Option<String>,
    pub register_tag: Option<RegisterTag>,
    pub pragmatic_note: Option<String>,
    pub clause_breakdown_json: Option<String>,
    pub screenshot_crop_path: Option<String>,
    pub tts_audio_path: Option<String>,
    pub tts_voice_key: Option<String>,
    pub is_primary: bool,
    pub created_at: i64,
}

/// Recurring unsaved encounter nudge (`learning-science.md` §9, Schmidt/Webb/Uchihara).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecurringWordNudge {
    pub item_id: i64,
    pub lemma: String,
    pub surface_display: String,
    pub distinct_encounters: u32,
    pub distinct_sessions: u32,
    pub explicit_click_count: u32,
    pub latest_sentence: Option<String>,
}

/// Thread-safe SQLite WAL persistence handle for `lexigame.db`.
#[derive(Clone)]
pub struct SlaStore {
    conn: Arc<Mutex<Connection>>,
    db_path: Option<PathBuf>,
}

impl std::fmt::Debug for SlaStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlaStore")
            .field("db_path", &self.db_path)
            .finish()
    }
}

pub(crate) fn map_db_err(err: rusqlite::Error) -> LexiGameError {
    LexiGameError::Database(err.to_string())
}

impl SlaStore {
    /// Opens (or creates) `lexigame.db` under `StoragePaths::user_db_path()`,
    /// configures WAL mode + foreign keys, and runs schema migrations.
    pub fn open(paths: &StoragePaths) -> Result<Self> {
        Self::open_path(paths.user_db_path())
    }

    /// Opens (or creates) a file-backed SQLite database at `path`.
    pub fn open_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(&path).map_err(map_db_err)?;
        configure_connection(&conn, true)?;
        migrate_and_seed(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: Some(path),
        })
    }

    /// Opens an isolated in-memory SQLite database (with foreign keys and schema initialized).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(map_db_err)?;
        configure_connection(&conn, false)?;
        migrate_and_seed(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: None,
        })
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    /// Queries the active SQLite `journal_mode` and `foreign_keys` pragma values.
    pub fn pragma_status(&self) -> Result<(String, bool)> {
        let conn = self.conn.lock();
        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .map_err(map_db_err)?;
        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .map_err(map_db_err)?;
        Ok((journal_mode, foreign_keys == 1))
    }

    /// Reads the singleton `user_profile` row (`id = 1`).
    pub fn get_user_profile(&self) -> Result<UserProfile> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT theta_zipf, theta_sigma, cefr_estimate, desired_retention,
                    fsrs_params_json, fsrs_params_version, gameplay_hint_mode,
                    daily_review_cap, updated_at
             FROM user_profile WHERE id = 1",
            [],
            |row| {
                let params_json: String = row.get(4)?;
                let mode_str: String = row.get(6)?;
                let fsrs_params: Vec<f32> = serde_json::from_str(&params_json).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        4,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?;
                let gameplay_hint_mode = match mode_str.as_str() {
                    "scaffolded" => GameplayHintMode::Scaffolded,
                    _ => GameplayHintMode::FlowInstant,
                };
                Ok(UserProfile {
                    theta_zipf: row.get::<_, f64>(0)? as f32,
                    theta_sigma: row.get::<_, f64>(1)? as f32,
                    cefr_estimate: row.get(2)?,
                    desired_retention: row.get::<_, f64>(3)? as f32,
                    fsrs_params,
                    fsrs_params_version: row.get::<_, u8>(5)?,
                    gameplay_hint_mode,
                    daily_review_cap: row.get::<_, u32>(7)?,
                    updated_at: row.get(8)?,
                })
            },
        )
        .map_err(map_db_err)
    }

    /// Updates the singleton `user_profile` row (`id = 1`).
    pub fn update_user_profile(&self, profile: &UserProfile) -> Result<()> {
        if !(1.5..=6.5).contains(&profile.theta_zipf) {
            return Err(LexiGameError::Config(format!(
                "theta_zipf {} out of [1.5, 6.5]",
                profile.theta_zipf
            )));
        }
        if !(0.15..=1.50).contains(&profile.theta_sigma) {
            return Err(LexiGameError::Config(format!(
                "theta_sigma {} out of [0.15, 1.50]",
                profile.theta_sigma
            )));
        }
        if !(0.70..=0.97).contains(&profile.desired_retention) {
            return Err(LexiGameError::Config(format!(
                "desired_retention {} out of [0.70, 0.97]",
                profile.desired_retention
            )));
        }
        let params_json = serde_json::to_string(&profile.fsrs_params)?;
        let mode_str = gameplay_hint_mode_to_str(profile.gameplay_hint_mode);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE user_profile
             SET theta_zipf = ?1,
                 theta_sigma = ?2,
                 cefr_estimate = ?3,
                 desired_retention = ?4,
                 fsrs_params_json = ?5,
                 fsrs_params_version = ?6,
                 gameplay_hint_mode = ?7,
                 daily_review_cap = ?8,
                 updated_at = ?9
             WHERE id = 1",
            params![
                profile.theta_zipf as f64,
                profile.theta_sigma as f64,
                profile.cefr_estimate,
                profile.desired_retention as f64,
                params_json,
                profile.fsrs_params_version as i64,
                mode_str,
                profile.daily_review_cap as i64,
                profile.updated_at,
            ],
        )
        .map_err(map_db_err)?;
        Ok(())
    }

    /// Inserts or updates a canonical `lexical_items` row, returning the full record.
    pub fn upsert_lexical_item(&self, item: &NewLexicalItem) -> Result<LexicalItem> {
        let lemma_norm = item.lemma.trim().to_lowercase();
        let pos_norm = item.pos.trim().to_uppercase();
        let item_type_str = item_type_to_str(item.item_type);
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO lexical_items (
                lemma, surface_display, item_type, pos, ipa, zipf_score,
                bnc_coca_band, cefr_level, is_oxford_3k, is_oxford_5k,
                dict_payload_json, first_seen_at, last_seen_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)
             ON CONFLICT(lemma, item_type, pos) DO UPDATE SET
                surface_display = COALESCE(NULLIF(excluded.surface_display, ''), lexical_items.surface_display),
                ipa = COALESCE(excluded.ipa, lexical_items.ipa),
                zipf_score = COALESCE(excluded.zipf_score, lexical_items.zipf_score),
                bnc_coca_band = COALESCE(excluded.bnc_coca_band, lexical_items.bnc_coca_band),
                cefr_level = COALESCE(excluded.cefr_level, lexical_items.cefr_level),
                is_oxford_3k = MAX(lexical_items.is_oxford_3k, excluded.is_oxford_3k),
                is_oxford_5k = MAX(lexical_items.is_oxford_5k, excluded.is_oxford_5k),
                dict_payload_json = COALESCE(excluded.dict_payload_json, lexical_items.dict_payload_json),
                last_seen_at = MAX(COALESCE(lexical_items.last_seen_at, 0), excluded.last_seen_at)",
            params![
                lemma_norm,
                item.surface_display,
                item_type_str,
                pos_norm,
                item.ipa,
                item.zipf_score.map(|v| v as f64),
                item.bnc_coca_band.map(|v| v as i64),
                item.cefr_level,
                item.is_oxford_3k as i64,
                item.is_oxford_5k as i64,
                item.dict_payload_json,
                item.now_ms,
            ],
        )
        .map_err(map_db_err)?;

        query_lexical_item_by_key(&conn, &lemma_norm, item_type_str, &pos_norm)
    }

    pub fn get_lexical_item(&self, item_id: i64) -> Result<Option<LexicalItem>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT item_id, lemma, surface_display, item_type, pos, ipa, zipf_score,
                    bnc_coca_band, cefr_level, is_oxford_3k, is_oxford_5k, dict_payload_json,
                    user_known_override, seen_count, lookup_count, distinct_games_cnt,
                    first_seen_at, last_seen_at
             FROM lexical_items WHERE item_id = ?1",
            params![item_id],
            row_to_lexical_item,
        )
        .optional()
        .map_err(map_db_err)
    }

    pub fn find_lexical_item_by_lemma(&self, lemma: &str) -> Result<Option<LexicalItem>> {
        let lemma_norm = lemma.trim().to_lowercase();
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT item_id, lemma, surface_display, item_type, pos, ipa, zipf_score,
                    bnc_coca_band, cefr_level, is_oxford_3k, is_oxford_5k, dict_payload_json,
                    user_known_override, seen_count, lookup_count, distinct_games_cnt,
                    first_seen_at, last_seen_at
             FROM lexical_items WHERE lemma = ?1
             ORDER BY item_id ASC LIMIT 1",
            params![lemma_norm],
            row_to_lexical_item,
        )
        .optional()
        .map_err(map_db_err)
    }

    pub fn set_lexical_item_known(&self, item_id: i64, known: bool) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE lexical_items SET user_known_override = ?1 WHERE item_id = ?2",
            params![known as i64, item_id],
        )
        .map_err(map_db_err)?;
        Ok(())
    }

    /// Creates a new learning session row.
    pub fn start_learning_session(
        &self,
        game_id: &str,
        game_title: Option<&str>,
        theta_start: Option<f32>,
        started_at: i64,
    ) -> Result<LearningSession> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO learning_sessions (game_id, game_title, started_at, theta_start)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                game_id,
                game_title,
                started_at,
                theta_start.map(|v| v as f64)
            ],
        )
        .map_err(map_db_err)?;
        let session_id = conn.last_insert_rowid();
        query_learning_session(&conn, session_id)
    }

    pub fn end_learning_session(
        &self,
        session_id: i64,
        ended_at: i64,
        theta_end: Option<f32>,
    ) -> Result<LearningSession> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE learning_sessions SET ended_at = ?1, theta_end = ?2 WHERE session_id = ?3",
            params![ended_at, theta_end.map(|v| v as f64), session_id],
        )
        .map_err(map_db_err)?;
        query_learning_session(&conn, session_id)
    }

    /// Inserts a stabilized OCR encounter event (isolated from `fsrs_cards` / `fsrs_review_logs`).
    pub fn record_encounter_event(&self, event: &NewEncounterEvent) -> Result<i64> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(map_db_err)?;
        tx.execute(
            "INSERT INTO encounter_events (
                session_id, game_id, capture_mode, raw_sentence, translated_zh,
                clause_breakdown_json, register_tag, i_plus_1_status, sentence_coverage,
                dwell_ms, was_full_translated, screenshot_path, screenshot_sha256,
                roi_bbox_json, ocr_confidence, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                event.session_id,
                event.game_id,
                source_mode_to_str(event.capture_mode),
                event.raw_sentence,
                event.translated_zh,
                event.clause_breakdown_json,
                event.register_tag.map(register_tag_to_str),
                event.i_plus_1_status.map(sentence_status_to_str),
                event.sentence_coverage.map(|v| v as f64),
                event.dwell_ms as i64,
                event.was_full_translated as i64,
                event.screenshot_path,
                event.screenshot_sha256,
                event.roi_bbox_json,
                event.ocr_confidence.map(|v| v as f64),
                event.created_at,
            ],
        )
        .map_err(map_db_err)?;
        let encounter_id = tx.last_insert_rowid();
        if let Some(session_id) = event.session_id {
            tx.execute(
                "UPDATE learning_sessions SET lines_captured = lines_captured + 1 WHERE session_id = ?1",
                params![session_id],
            )
            .map_err(map_db_err)?;
        }
        tx.commit().map_err(map_db_err)?;
        Ok(encounter_id)
    }

    pub fn get_encounter_event(&self, encounter_id: i64) -> Result<Option<EncounterEvent>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT encounter_id, session_id, game_id, capture_mode, raw_sentence,
                    translated_zh, clause_breakdown_json, register_tag, i_plus_1_status,
                    sentence_coverage, dwell_ms, was_full_translated, screenshot_path,
                    screenshot_sha256, roi_bbox_json, ocr_confidence, created_at
             FROM encounter_events WHERE encounter_id = ?1",
            params![encounter_id],
            row_to_encounter_event,
        )
        .optional()
        .map_err(map_db_err)
    }

    /// Logs a token-level encounter and updates `lexical_items` encounter counters.
    /// Never mutates `fsrs_cards` or `fsrs_review_logs`.
    pub fn record_encounter_token(&self, token: &NewEncounterToken) -> Result<i64> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(map_db_err)?;
        tx.execute(
            "INSERT INTO encounter_tokens (
                encounter_id, item_id, surface_form, char_start, char_end,
                interaction_type, hint_tier_reached, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                token.encounter_id,
                token.item_id,
                token.surface_form,
                token.char_start as i64,
                token.char_end as i64,
                interaction_type_to_str(token.interaction_type),
                token.hint_tier_reached as i64,
                token.created_at,
            ],
        )
        .map_err(map_db_err)?;
        let token_id = tx.last_insert_rowid();

        let lookup_inc: i64 = i64::from(token.interaction_type == InteractionType::ClickedLookup);
        tx.execute(
            "UPDATE lexical_items
             SET seen_count = seen_count + 1,
                 lookup_count = lookup_count + ?1,
                 first_seen_at = COALESCE(first_seen_at, ?2),
                 last_seen_at = MAX(COALESCE(last_seen_at, 0), ?2),
                 distinct_games_cnt = (
                     SELECT COUNT(DISTINCT ee.game_id)
                     FROM encounter_tokens et
                     JOIN encounter_events ee ON ee.encounter_id = et.encounter_id
                     WHERE et.item_id = lexical_items.item_id
                 )
             WHERE item_id = ?3",
            params![lookup_inc, token.created_at, token.item_id],
        )
        .map_err(map_db_err)?;

        if token.interaction_type == InteractionType::ClickedLookup {
            tx.execute(
                "UPDATE learning_sessions
                 SET lookups_count = lookups_count + 1
                 WHERE session_id = (SELECT session_id FROM encounter_events WHERE encounter_id = ?1)",
                params![token.encounter_id],
            )
            .map_err(map_db_err)?;
        } else if token.interaction_type == InteractionType::MarkedKnown {
            tx.execute(
                "UPDATE lexical_items SET user_known_override = 1 WHERE item_id = ?1",
                params![token.item_id],
            )
            .map_err(map_db_err)?;
        }

        tx.commit().map_err(map_db_err)?;
        Ok(token_id)
    }

    /// Checks whether a given `item_id` already received a `clicked_lookup` update in `session_id`.
    pub fn has_session_lookup(&self, session_id: i64, item_id: i64) -> Result<bool> {
        let conn = self.conn.lock();
        let exists: i64 = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM encounter_tokens et
                    JOIN encounter_events ee ON ee.encounter_id = et.encounter_id
                    WHERE ee.session_id = ?1 AND et.item_id = ?2 AND et.interaction_type = 'clicked_lookup'
                )",
                params![session_id, item_id],
                |r| r.get(0),
            )
            .map_err(map_db_err)?;
        Ok(exists != 0)
    }

    /// Checks whether `surface_norm` has appeared purely in lowercase inside recent `encounter_events`
    /// for the same `game_id` (used by Stage 2 lore heuristic `-0.35`).
    pub fn has_lowercase_sighting(&self, game_id: &str, surface_norm: &str) -> Result<bool> {
        let lower = surface_norm.trim().to_lowercase();
        if lower.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT raw_sentence FROM encounter_events
                 WHERE game_id = ?1
                 ORDER BY encounter_id DESC LIMIT 200",
            )
            .map_err(map_db_err)?;
        let rows = stmt
            .query_map(params![game_id], |r| r.get::<_, String>(0))
            .map_err(map_db_err)?;
        for row in rows {
            let sentence = row.map_err(map_db_err)?;
            for tok in sentence.split(|c: char| !c.is_alphabetic() && c != '\'') {
                let clean = tok.trim_matches('\'');
                if !clean.is_empty() && clean == lower {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Upserts or increments a `game_lore_lexicon` entry for `(game_id, surface_norm)`.
    /// Respects existing `ignored_lore` or `accepted_vocab` user overrides!
    pub fn upsert_game_lore(
        &self,
        game_id: &str,
        surface_norm: &str,
        entity_type: LoreEntityType,
        auto_flag_score: f32,
        default_status: LoreUserStatus,
        updated_at: i64,
    ) -> Result<GameLoreEntry> {
        let norm = surface_norm.trim().to_lowercase();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO game_lore_lexicon (
                game_id, surface_norm, entity_type, auto_flag_score, user_status, seen_count, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)
             ON CONFLICT(game_id, surface_norm) DO UPDATE SET
                entity_type = CASE
                    WHEN game_lore_lexicon.entity_type = 'unknown' THEN excluded.entity_type
                    ELSE game_lore_lexicon.entity_type
                END,
                auto_flag_score = MAX(game_lore_lexicon.auto_flag_score, excluded.auto_flag_score),
                seen_count = game_lore_lexicon.seen_count + 1,
                user_status = CASE
                    WHEN game_lore_lexicon.user_status IN ('ignored_lore', 'accepted_vocab')
                        THEN game_lore_lexicon.user_status
                    ELSE excluded.user_status
                END,
                updated_at = excluded.updated_at",
            params![
                game_id,
                norm,
                lore_entity_type_to_str(entity_type),
                auto_flag_score as f64,
                lore_user_status_to_str(default_status),
                updated_at,
            ],
        )
        .map_err(map_db_err)?;

        query_game_lore(&conn, game_id, &norm)?
            .ok_or_else(|| LexiGameError::Database("failed to read back game_lore_lexicon".into()))
    }

    pub fn get_game_lore(
        &self,
        game_id: &str,
        surface_norm: &str,
    ) -> Result<Option<GameLoreEntry>> {
        let norm = surface_norm.trim().to_lowercase();
        let conn = self.conn.lock();
        query_game_lore(&conn, game_id, &norm)
    }

    /// Stage 4 user 1-click override (`ignored_lore` or `accepted_vocab`).
    pub fn set_game_lore_status(
        &self,
        game_id: &str,
        surface_norm: &str,
        entity_type: LoreEntityType,
        status: LoreUserStatus,
        updated_at: i64,
    ) -> Result<GameLoreEntry> {
        let norm = surface_norm.trim().to_lowercase();
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(map_db_err)?;
        tx.execute(
            "INSERT INTO game_lore_lexicon (
                game_id, surface_norm, entity_type, auto_flag_score, user_status, seen_count, updated_at
             ) VALUES (?1, ?2, ?3, 1.0, ?4, 1, ?5)
             ON CONFLICT(game_id, surface_norm) DO UPDATE SET
                entity_type = CASE
                    WHEN excluded.entity_type != 'unknown' THEN excluded.entity_type
                    ELSE game_lore_lexicon.entity_type
                END,
                user_status = excluded.user_status,
                updated_at = excluded.updated_at",
            params![
                game_id,
                norm,
                lore_entity_type_to_str(entity_type),
                lore_user_status_to_str(status),
                updated_at,
            ],
        )
        .map_err(map_db_err)?;

        if status == LoreUserStatus::IgnoredLore {
            // Retroactively flag matching encounter_tokens in this game as ignored_lore.
            tx.execute(
                "UPDATE encounter_tokens
                 SET interaction_type = 'ignored_lore'
                 WHERE encounter_id IN (SELECT encounter_id FROM encounter_events WHERE game_id = ?1)
                   AND (
                       LOWER(RTRIM(RTRIM(surface_form, 's'), '''')) = ?2
                       OR LOWER(surface_form) = ?2
                       OR LOWER(surface_form) = ?2 || '''s'
                   )",
                params![game_id, norm],
            )
            .map_err(map_db_err)?;
        }

        tx.commit().map_err(map_db_err)?;
        query_game_lore(&conn, game_id, &norm)?
            .ok_or_else(|| LexiGameError::Database("missing game_lore_lexicon after update".into()))
    }

    /// Creates (or returns existing) `fsrs_cards` row for `(item_id, sense_id)`.
    pub fn create_or_get_fsrs_card(
        &self,
        item_id: i64,
        sense_id: &str,
        prompt_type: PromptType,
        now_ms: i64,
    ) -> Result<(FsrsCard, bool)> {
        let conn = self.conn.lock();
        if let Some(existing) = query_fsrs_card_by_key(&conn, item_id, sense_id)? {
            return Ok((existing, false));
        }
        conn.execute(
            "INSERT INTO fsrs_cards (
                item_id, sense_id, prompt_type, state, step, stability, difficulty,
                elapsed_days, scheduled_days, reps, lapses, due_at, last_review_at,
                suspended, created_at
             ) VALUES (?1, ?2, ?3, 0, 0, 0.0, 0.0, 0, 0, 0, 0, ?4, NULL, 0, ?4)",
            params![item_id, sense_id, prompt_type_to_str(prompt_type), now_ms],
        )
        .map_err(map_db_err)?;
        let card = query_fsrs_card_by_key(&conn, item_id, sense_id)?
            .ok_or_else(|| LexiGameError::Database("failed to fetch created fsrs_card".into()))?;
        Ok((card, true))
    }

    pub fn get_fsrs_card(&self, card_id: i64) -> Result<Option<FsrsCard>> {
        let conn = self.conn.lock();
        query_fsrs_card(&conn, card_id)
    }

    pub fn get_fsrs_card_by_item(&self, item_id: i64, sense_id: &str) -> Result<Option<FsrsCard>> {
        let conn = self.conn.lock();
        query_fsrs_card_by_key(&conn, item_id, sense_id)
    }

    pub fn list_fsrs_cards_for_item(&self, item_id: i64) -> Result<Vec<FsrsCard>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT card_id, item_id, sense_id, prompt_type, state, step, stability,
                        difficulty, elapsed_days, scheduled_days, reps, lapses, due_at,
                        last_review_at, suspended, created_at
                 FROM fsrs_cards WHERE item_id = ?1 ORDER BY card_id ASC",
            )
            .map_err(map_db_err)?;
        let rows = stmt
            .query_map(params![item_id], row_to_fsrs_card)
            .map_err(map_db_err)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(map_db_err)
    }

    /// Lists due (and optional New) FSRS cards up to `limit`, ordered due-first then New.
    pub fn list_due_fsrs_cards(&self, now_ms: i64, limit: usize) -> Result<Vec<FsrsCard>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT card_id, item_id, sense_id, prompt_type, state, step, stability,
                        difficulty, elapsed_days, scheduled_days, reps, lapses, due_at,
                        last_review_at, suspended, created_at
                 FROM fsrs_cards
                 WHERE suspended = 0 AND due_at <= ?1
                 ORDER BY CASE WHEN state = 0 THEN 1 ELSE 0 END ASC, due_at ASC, card_id ASC
                 LIMIT ?2",
            )
            .map_err(map_db_err)?;
        let rows = stmt
            .query_map(params![now_ms, limit as i64], row_to_fsrs_card)
            .map_err(map_db_err)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(map_db_err)
    }

    /// Adds a Dual-Coding `card_contexts` row for `card_id`, enforcing deduplication and the
    /// maximum of 5 contexts per card (`learning-science.md` §11).
    pub fn attach_card_context(&self, card_id: i64, ctx: &NewCardContext) -> Result<CardContext> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(map_db_err)?;

        let existing_id: Option<i64> = tx
            .query_row(
                "SELECT context_id FROM card_contexts
                 WHERE card_id = ?1 AND sentence_text = ?2
                   AND target_span_start = ?3 AND target_span_end = ?4
                 LIMIT 1",
                params![
                    card_id,
                    ctx.sentence_text,
                    ctx.target_span_start as i64,
                    ctx.target_span_end as i64
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_db_err)?;

        if let Some(id) = existing_id {
            tx.execute(
                "UPDATE card_contexts
                 SET screenshot_crop_path = COALESCE(?1, screenshot_crop_path),
                     target_bbox_rel_json = COALESCE(?2, target_bbox_rel_json),
                     tts_audio_path = COALESCE(?3, tts_audio_path),
                     clause_breakdown_json = COALESCE(?4, clause_breakdown_json)
                 WHERE context_id = ?5",
                params![
                    ctx.screenshot_crop_path,
                    ctx.target_bbox_rel_json,
                    ctx.tts_audio_path,
                    ctx.clause_breakdown_json,
                    id,
                ],
            )
            .map_err(map_db_err)?;
            tx.commit().map_err(map_db_err)?;
            return query_card_context(&conn, id)?
                .ok_or_else(|| LexiGameError::Database("missing card_context".into()));
        }

        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM card_contexts WHERE card_id = ?1",
                params![card_id],
                |r| r.get(0),
            )
            .map_err(map_db_err)?;

        // Enforce maximum 5 contexts per card by evicting oldest non-primary (or oldest) slot.
        if count >= 5 {
            let victim: Option<i64> = tx
                .query_row(
                    "SELECT context_id FROM card_contexts
                     WHERE card_id = ?1
                     ORDER BY is_primary ASC, times_shown_in_review ASC, context_id ASC
                     LIMIT 1",
                    params![card_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_db_err)?;
            if let Some(victim_id) = victim {
                tx.execute(
                    "DELETE FROM card_contexts WHERE context_id = ?1",
                    params![victim_id],
                )
                .map_err(map_db_err)?;
            }
        }

        let make_primary = ctx.is_primary || count == 0;
        if make_primary {
            tx.execute(
                "UPDATE card_contexts SET is_primary = 0 WHERE card_id = ?1",
                params![card_id],
            )
            .map_err(map_db_err)?;
        }

        tx.execute(
            "INSERT INTO card_contexts (
                card_id, encounter_id, game_id, sentence_text, cloze_masked_text,
                target_span_start, target_span_end, target_bbox_rel_json,
                hint_tier0_struct, hint_tier1_cue, context_sense_zh, literal_gloss_zh,
                register_tag, pragmatic_note, clause_breakdown_json,
                screenshot_crop_path, tts_audio_path, tts_voice_key,
                is_primary, times_shown_in_review, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, 0, ?20)",
            params![
                card_id,
                ctx.encounter_id,
                ctx.game_id,
                ctx.sentence_text,
                ctx.cloze_masked_text,
                ctx.target_span_start as i64,
                ctx.target_span_end as i64,
                ctx.target_bbox_rel_json,
                ctx.hint_tier0_struct,
                ctx.hint_tier1_cue,
                ctx.context_sense_zh,
                ctx.literal_gloss_zh,
                ctx.register_tag.map(register_tag_to_str),
                ctx.pragmatic_note,
                ctx.clause_breakdown_json,
                ctx.screenshot_crop_path,
                ctx.tts_audio_path,
                ctx.tts_voice_key,
                make_primary as i64,
                ctx.created_at,
            ],
        )
        .map_err(map_db_err)?;
        let context_id = tx.last_insert_rowid();
        tx.commit().map_err(map_db_err)?;
        query_card_context(&conn, context_id)?
            .ok_or_else(|| LexiGameError::Database("failed to fetch inserted card_context".into()))
    }

    pub fn list_card_contexts(&self, card_id: i64) -> Result<Vec<CardContext>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT context_id, card_id, encounter_id, game_id, sentence_text,
                        cloze_masked_text, target_span_start, target_span_end,
                        target_bbox_rel_json, hint_tier0_struct, hint_tier1_cue,
                        context_sense_zh, literal_gloss_zh, register_tag, pragmatic_note,
                        clause_breakdown_json, screenshot_crop_path, tts_audio_path,
                        tts_voice_key, is_primary, times_shown_in_review, created_at
                 FROM card_contexts
                 WHERE card_id = ?1
                 ORDER BY is_primary DESC, context_id ASC",
            )
            .map_err(map_db_err)?;
        let rows = stmt
            .query_map(params![card_id], row_to_card_context)
            .map_err(map_db_err)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(map_db_err)
    }

    /// Selects the active context for reviewing `card_id`:
    /// - `reps < 2`: prefers `is_primary = 1`
    /// - `reps >= 2`: rotates away from the last shown context toward unseen / least-shown contexts.
    pub fn select_context_for_review(&self, card_id: i64) -> Result<Option<CardContext>> {
        let conn = self.conn.lock();
        let card = match query_fsrs_card(&conn, card_id)? {
            Some(c) => c,
            None => return Ok(None),
        };
        let mut stmt = conn
            .prepare(
                "SELECT context_id, card_id, encounter_id, game_id, sentence_text,
                        cloze_masked_text, target_span_start, target_span_end,
                        target_bbox_rel_json, hint_tier0_struct, hint_tier1_cue,
                        context_sense_zh, literal_gloss_zh, register_tag, pragmatic_note,
                        clause_breakdown_json, screenshot_crop_path, tts_audio_path,
                        tts_voice_key, is_primary, times_shown_in_review, created_at
                 FROM card_contexts WHERE card_id = ?1 ORDER BY context_id ASC",
            )
            .map_err(map_db_err)?;
        let contexts: Vec<CardContext> = stmt
            .query_map(params![card_id], row_to_card_context)
            .map_err(map_db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(map_db_err)?;

        if contexts.is_empty() {
            return Ok(None);
        }
        if card.reps < 2 || contexts.len() == 1 {
            let chosen = contexts
                .iter()
                .find(|c| c.is_primary)
                .cloned()
                .unwrap_or_else(|| contexts[0].clone());
            return Ok(Some(chosen));
        }

        let last_shown_context_id: Option<i64> = conn
            .query_row(
                "SELECT context_id_shown FROM fsrs_review_logs
                 WHERE card_id = ?1 AND context_id_shown IS NOT NULL
                 ORDER BY reviewed_at DESC, log_id DESC LIMIT 1",
                params![card_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_db_err)?;

        let chosen = contexts
            .iter()
            .min_by_key(|c| {
                let was_last = u8::from(Some(c.context_id) == last_shown_context_id);
                (was_last, c.times_shown_in_review, c.context_id)
            })
            .cloned();
        Ok(chosen)
    }

    /// Atomically persists an updated `FsrsCard` state and appends an immutable `fsrs_review_logs` row.
    pub fn commit_fsrs_review(
        &self,
        updated_card: &FsrsCard,
        log: &FsrsReviewLog,
    ) -> Result<FsrsReviewLog> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(map_db_err)?;
        tx.execute(
            "UPDATE fsrs_cards
             SET state = ?1,
                 step = ?2,
                 stability = ?3,
                 difficulty = ?4,
                 elapsed_days = ?5,
                 scheduled_days = ?6,
                 reps = ?7,
                 lapses = ?8,
                 due_at = ?9,
                 last_review_at = ?10,
                 suspended = ?11
             WHERE card_id = ?12",
            params![
                updated_card.state.as_u8() as i64,
                updated_card.step as i64,
                updated_card.stability,
                updated_card.difficulty,
                updated_card.elapsed_days as i64,
                updated_card.scheduled_days as i64,
                updated_card.reps as i64,
                updated_card.lapses as i64,
                updated_card.due_at,
                updated_card.last_review_at,
                updated_card.suspended as i64,
                updated_card.card_id,
            ],
        )
        .map_err(map_db_err)?;

        tx.execute(
            "INSERT INTO fsrs_review_logs (
                card_id, context_id_shown, rating, state_before, stability_before,
                difficulty_before, elapsed_days, scheduled_days, review_duration_ms,
                max_hint_tier_used, reviewed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                log.card_id,
                log.context_id_shown,
                log.rating.as_u8() as i64,
                log.state_before.as_u8() as i64,
                log.stability_before,
                log.difficulty_before,
                log.elapsed_days as i64,
                log.scheduled_days as i64,
                log.review_duration_ms.map(|v| v as i64),
                log.max_hint_tier_used as i64,
                log.reviewed_at,
            ],
        )
        .map_err(map_db_err)?;
        let log_id = tx.last_insert_rowid();

        if let Some(ctx_id) = log.context_id_shown {
            tx.execute(
                "UPDATE card_contexts
                 SET times_shown_in_review = times_shown_in_review + 1
                 WHERE context_id = ?1",
                params![ctx_id],
            )
            .map_err(map_db_err)?;
        }

        tx.commit().map_err(map_db_err)?;
        let mut out = log.clone();
        out.log_id = log_id;
        Ok(out)
    }

    pub fn count_review_logs(&self) -> Result<usize> {
        let conn = self.conn.lock();
        let cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM fsrs_review_logs", [], |r| r.get(0))
            .map_err(map_db_err)?;
        Ok(cnt.max(0) as usize)
    }

    pub fn list_review_logs(&self, card_id: Option<i64>) -> Result<Vec<FsrsReviewLog>> {
        let conn = self.conn.lock();
        let (sql, param): (&str, Option<i64>) = match card_id {
            Some(cid) => (
                "SELECT log_id, card_id, context_id_shown, rating, state_before,
                        stability_before, difficulty_before, elapsed_days, scheduled_days,
                        review_duration_ms, max_hint_tier_used, reviewed_at
                 FROM fsrs_review_logs WHERE card_id = ?1
                 ORDER BY reviewed_at ASC, log_id ASC",
                Some(cid),
            ),
            None => (
                "SELECT log_id, card_id, context_id_shown, rating, state_before,
                        stability_before, difficulty_before, elapsed_days, scheduled_days,
                        review_duration_ms, max_hint_tier_used, reviewed_at
                 FROM fsrs_review_logs
                 ORDER BY card_id ASC, reviewed_at ASC, log_id ASC",
                None,
            ),
        };
        let mut stmt = conn.prepare(sql).map_err(map_db_err)?;
        let rows = match param {
            Some(cid) => stmt.query_map(params![cid], row_to_review_log),
            None => stmt.query_map([], row_to_review_log),
        }
        .map_err(map_db_err)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(map_db_err)
    }

    /// Detects unsaved vocabulary items appearing `>= min_encounters` (default 3) across distinct
    /// utterances (`encounter_tokens`) OR `>= 2` explicit clicks (`learning-science.md` §9).
    pub fn detect_recurring_nudges(&self, min_encounters: u32) -> Result<Vec<RecurringWordNudge>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT li.item_id,
                        li.lemma,
                        li.surface_display,
                        COUNT(DISTINCT et.encounter_id) AS distinct_encounters,
                        COUNT(DISTINCT ee.session_id) AS distinct_sessions,
                        SUM(CASE WHEN et.interaction_type = 'clicked_lookup' THEN 1 ELSE 0 END) AS click_cnt,
                        (
                            SELECT ee2.raw_sentence
                            FROM encounter_tokens et2
                            JOIN encounter_events ee2 ON ee2.encounter_id = et2.encounter_id
                            WHERE et2.item_id = li.item_id
                            ORDER BY et2.created_at DESC, et2.token_id DESC
                            LIMIT 1
                        ) AS latest_sentence
                 FROM lexical_items li
                 JOIN encounter_tokens et ON et.item_id = li.item_id
                 JOIN encounter_events ee ON ee.encounter_id = et.encounter_id
                 WHERE li.user_known_override = 0
                   AND et.interaction_type != 'ignored_lore'
                   AND NOT EXISTS (SELECT 1 FROM fsrs_cards fc WHERE fc.item_id = li.item_id)
                 GROUP BY li.item_id
                 HAVING COUNT(DISTINCT et.encounter_id) >= ?1
                     OR SUM(CASE WHEN et.interaction_type = 'clicked_lookup' THEN 1 ELSE 0 END) >= 2
                 ORDER BY distinct_encounters DESC, click_cnt DESC, li.item_id ASC",
            )
            .map_err(map_db_err)?;
        let rows = stmt
            .query_map(params![min_encounters as i64], |r| {
                Ok(RecurringWordNudge {
                    item_id: r.get(0)?,
                    lemma: r.get(1)?,
                    surface_display: r.get(2)?,
                    distinct_encounters: r.get::<_, u32>(3)?,
                    distinct_sessions: r.get::<_, u32>(4)?,
                    explicit_click_count: r.get::<_, u32>(5)?,
                    latest_sentence: r.get(6)?,
                })
            })
            .map_err(map_db_err)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(map_db_err)
    }
}

fn configure_connection(conn: &Connection, file_backed: bool) -> Result<()> {
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(map_db_err)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(map_db_err)?;
    if file_backed {
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
            .map_err(map_db_err)?;
    }
    Ok(())
}

fn migrate_and_seed(conn: &Connection) -> Result<()> {
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(map_db_err)?;

    if version < SCHEMA_VERSION {
        conn.execute_batch(SCHEMA_DDL_V1).map_err(map_db_err)?;
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
            .map_err(map_db_err)?;
    }

    // Ensure singleton user_profile row (id = 1) exists with FSRS-5 19-param defaults.
    let weights_json = serde_json::to_string(&FSRS5_DEFAULT_WEIGHTS)?;
    let now_ms = current_epoch_ms();
    conn.execute(
        "INSERT OR IGNORE INTO user_profile (
            id, theta_zipf, theta_sigma, cefr_estimate, desired_retention,
            fsrs_params_json, fsrs_params_version, gameplay_hint_mode,
            daily_review_cap, updated_at
         ) VALUES (1, 4.00, 0.85, 'B1', 0.90, ?1, 5, 'flow_instant', 30, ?2)",
        params![weights_json, now_ms],
    )
    .map_err(map_db_err)?;

    Ok(())
}

pub(crate) fn current_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn query_lexical_item_by_key(
    conn: &Connection,
    lemma: &str,
    item_type: &str,
    pos: &str,
) -> Result<LexicalItem> {
    conn.query_row(
        "SELECT item_id, lemma, surface_display, item_type, pos, ipa, zipf_score,
                bnc_coca_band, cefr_level, is_oxford_3k, is_oxford_5k, dict_payload_json,
                user_known_override, seen_count, lookup_count, distinct_games_cnt,
                first_seen_at, last_seen_at
         FROM lexical_items WHERE lemma = ?1 AND item_type = ?2 AND pos = ?3",
        params![lemma, item_type, pos],
        row_to_lexical_item,
    )
    .map_err(map_db_err)
}

fn query_learning_session(conn: &Connection, session_id: i64) -> Result<LearningSession> {
    conn.query_row(
        "SELECT session_id, game_id, game_title, started_at, ended_at,
                lines_captured, lookups_count, cards_created, cards_reviewed,
                theta_start, theta_end
         FROM learning_sessions WHERE session_id = ?1",
        params![session_id],
        |row| {
            Ok(LearningSession {
                session_id: row.get(0)?,
                game_id: row.get(1)?,
                game_title: row.get(2)?,
                started_at: row.get(3)?,
                ended_at: row.get(4)?,
                lines_captured: row.get::<_, u32>(5)?,
                lookups_count: row.get::<_, u32>(6)?,
                cards_created: row.get::<_, u32>(7)?,
                cards_reviewed: row.get::<_, u32>(8)?,
                theta_start: row.get::<_, Option<f64>>(9)?.map(|v| v as f32),
                theta_end: row.get::<_, Option<f64>>(10)?.map(|v| v as f32),
            })
        },
    )
    .map_err(map_db_err)
}

fn query_game_lore(
    conn: &Connection,
    game_id: &str,
    surface_norm: &str,
) -> Result<Option<GameLoreEntry>> {
    conn.query_row(
        "SELECT lore_id, game_id, surface_norm, entity_type, auto_flag_score,
                user_status, seen_count, updated_at
         FROM game_lore_lexicon WHERE game_id = ?1 AND surface_norm = ?2",
        params![game_id, surface_norm],
        |row| {
            let entity_str: String = row.get(3)?;
            let status_str: String = row.get(5)?;
            Ok(GameLoreEntry {
                lore_id: row.get(0)?,
                game_id: row.get(1)?,
                surface_norm: row.get(2)?,
                entity_type: str_to_lore_entity_type(&entity_str),
                auto_flag_score: row.get::<_, f64>(4)? as f32,
                user_status: str_to_lore_user_status(&status_str),
                seen_count: row.get::<_, u32>(6)?,
                updated_at: row.get(7)?,
            })
        },
    )
    .optional()
    .map_err(map_db_err)
}

fn query_fsrs_card(conn: &Connection, card_id: i64) -> Result<Option<FsrsCard>> {
    conn.query_row(
        "SELECT card_id, item_id, sense_id, prompt_type, state, step, stability,
                difficulty, elapsed_days, scheduled_days, reps, lapses, due_at,
                last_review_at, suspended, created_at
         FROM fsrs_cards WHERE card_id = ?1",
        params![card_id],
        row_to_fsrs_card,
    )
    .optional()
    .map_err(map_db_err)
}

fn query_fsrs_card_by_key(
    conn: &Connection,
    item_id: i64,
    sense_id: &str,
) -> Result<Option<FsrsCard>> {
    conn.query_row(
        "SELECT card_id, item_id, sense_id, prompt_type, state, step, stability,
                difficulty, elapsed_days, scheduled_days, reps, lapses, due_at,
                last_review_at, suspended, created_at
         FROM fsrs_cards WHERE item_id = ?1 AND sense_id = ?2",
        params![item_id, sense_id],
        row_to_fsrs_card,
    )
    .optional()
    .map_err(map_db_err)
}

fn query_card_context(conn: &Connection, context_id: i64) -> Result<Option<CardContext>> {
    conn.query_row(
        "SELECT context_id, card_id, encounter_id, game_id, sentence_text,
                cloze_masked_text, target_span_start, target_span_end,
                target_bbox_rel_json, hint_tier0_struct, hint_tier1_cue,
                context_sense_zh, literal_gloss_zh, register_tag, pragmatic_note,
                clause_breakdown_json, screenshot_crop_path, tts_audio_path,
                tts_voice_key, is_primary, times_shown_in_review, created_at
         FROM card_contexts WHERE context_id = ?1",
        params![context_id],
        row_to_card_context,
    )
    .optional()
    .map_err(map_db_err)
}

fn row_to_lexical_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<LexicalItem> {
    let type_str: String = row.get(3)?;
    Ok(LexicalItem {
        item_id: row.get(0)?,
        lemma: row.get(1)?,
        surface_display: row.get(2)?,
        item_type: str_to_item_type(&type_str),
        pos: row.get(4)?,
        ipa: row.get(5)?,
        zipf_score: row.get::<_, Option<f64>>(6)?.map(|v| v as f32),
        bnc_coca_band: row.get::<_, Option<u32>>(7)?,
        cefr_level: row.get(8)?,
        is_oxford_3k: row.get::<_, i64>(9)? != 0,
        is_oxford_5k: row.get::<_, i64>(10)? != 0,
        dict_payload_json: row.get(11)?,
        user_known_override: row.get::<_, i64>(12)? != 0,
        seen_count: row.get::<_, u32>(13)?,
        lookup_count: row.get::<_, u32>(14)?,
        distinct_games_cnt: row.get::<_, u32>(15)?,
        first_seen_at: row.get(16)?,
        last_seen_at: row.get(17)?,
    })
}

fn row_to_encounter_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<EncounterEvent> {
    let mode_str: String = row.get(3)?;
    let reg_str: Option<String> = row.get(7)?;
    let status_str: Option<String> = row.get(8)?;
    Ok(EncounterEvent {
        encounter_id: row.get(0)?,
        session_id: row.get(1)?,
        game_id: row.get(2)?,
        capture_mode: str_to_source_mode(&mode_str),
        raw_sentence: row.get(4)?,
        translated_zh: row.get(5)?,
        clause_breakdown_json: row.get(6)?,
        register_tag: reg_str.as_deref().map(str_to_register_tag),
        i_plus_1_status: status_str.as_deref().map(str_to_sentence_status),
        sentence_coverage: row.get::<_, Option<f64>>(9)?.map(|v| v as f32),
        dwell_ms: row.get::<_, i64>(10)?.max(0) as u64,
        was_full_translated: row.get::<_, i64>(11)? != 0,
        screenshot_path: row.get(12)?,
        screenshot_sha256: row.get(13)?,
        roi_bbox_json: row.get(14)?,
        ocr_confidence: row.get::<_, Option<f64>>(15)?.map(|v| v as f32),
        created_at: row.get(16)?,
    })
}

fn row_to_fsrs_card(row: &rusqlite::Row<'_>) -> rusqlite::Result<FsrsCard> {
    let prompt_str: String = row.get(3)?;
    let state_raw: u8 = row.get(4)?;
    Ok(FsrsCard {
        card_id: row.get(0)?,
        item_id: row.get(1)?,
        sense_id: row.get(2)?,
        prompt_type: str_to_prompt_type(&prompt_str),
        state: CardState::from_u8(state_raw).unwrap_or(CardState::New),
        step: row.get::<_, u32>(5)?,
        stability: row.get(6)?,
        difficulty: row.get(7)?,
        elapsed_days: row.get::<_, u32>(8)?,
        scheduled_days: row.get::<_, u32>(9)?,
        reps: row.get::<_, u32>(10)?,
        lapses: row.get::<_, u32>(11)?,
        due_at: row.get(12)?,
        last_review_at: row.get(13)?,
        suspended: row.get::<_, i64>(14)? != 0,
        created_at: row.get(15)?,
    })
}

fn row_to_card_context(row: &rusqlite::Row<'_>) -> rusqlite::Result<CardContext> {
    let reg_str: Option<String> = row.get(13)?;
    Ok(CardContext {
        context_id: row.get(0)?,
        card_id: row.get(1)?,
        encounter_id: row.get(2)?,
        game_id: row.get(3)?,
        sentence_text: row.get(4)?,
        cloze_masked_text: row.get(5)?,
        target_span_start: row.get::<_, i64>(6)?.max(0) as usize,
        target_span_end: row.get::<_, i64>(7)?.max(0) as usize,
        target_bbox_rel_json: row.get(8)?,
        hint_tier0_struct: row.get(9)?,
        hint_tier1_cue: row.get(10)?,
        context_sense_zh: row.get(11)?,
        literal_gloss_zh: row.get(12)?,
        register_tag: reg_str.as_deref().map(str_to_register_tag),
        pragmatic_note: row.get(14)?,
        clause_breakdown_json: row.get(15)?,
        screenshot_crop_path: row.get(16)?,
        tts_audio_path: row.get(17)?,
        tts_voice_key: row.get(18)?,
        is_primary: row.get::<_, i64>(19)? != 0,
        times_shown_in_review: row.get::<_, u32>(20)?,
        created_at: row.get(21)?,
    })
}

fn row_to_review_log(row: &rusqlite::Row<'_>) -> rusqlite::Result<FsrsReviewLog> {
    let rating_raw: u8 = row.get(3)?;
    let state_raw: u8 = row.get(4)?;
    Ok(FsrsReviewLog {
        log_id: row.get(0)?,
        card_id: row.get(1)?,
        context_id_shown: row.get(2)?,
        rating: ReviewRating::from_u8(rating_raw).unwrap_or(ReviewRating::Good),
        state_before: CardState::from_u8(state_raw).unwrap_or(CardState::New),
        stability_before: row.get(5)?,
        difficulty_before: row.get(6)?,
        elapsed_days: row.get::<_, u32>(7)?,
        scheduled_days: row.get::<_, u32>(8)?,
        review_duration_ms: row.get::<_, Option<u32>>(9)?,
        max_hint_tier_used: row.get::<_, u8>(10)?,
        reviewed_at: row.get(11)?,
    })
}

fn gameplay_hint_mode_to_str(mode: GameplayHintMode) -> &'static str {
    match mode {
        GameplayHintMode::FlowInstant => "flow_instant",
        GameplayHintMode::Scaffolded => "scaffolded",
    }
}

fn item_type_to_str(t: ItemType) -> &'static str {
    match t {
        ItemType::Word => "word",
        ItemType::PhrasalVerb => "phrasal_verb",
        ItemType::Collocation => "collocation",
        ItemType::IdiomFrame => "idiom_frame",
        ItemType::GamingSlang => "gaming_slang",
        ItemType::Pattern => "pattern",
    }
}

fn str_to_item_type(s: &str) -> ItemType {
    match s {
        "phrasal_verb" => ItemType::PhrasalVerb,
        "collocation" => ItemType::Collocation,
        "idiom_frame" => ItemType::IdiomFrame,
        "gaming_slang" => ItemType::GamingSlang,
        "pattern" => ItemType::Pattern,
        _ => ItemType::Word,
    }
}

fn prompt_type_to_str(p: PromptType) -> &'static str {
    match p {
        PromptType::Cloze => "cloze",
        PromptType::ChunkRecall => "chunk_recall",
        PromptType::PatternCloze => "pattern_cloze",
    }
}

fn str_to_prompt_type(s: &str) -> PromptType {
    match s {
        "chunk_recall" => PromptType::ChunkRecall,
        "pattern_cloze" => PromptType::PatternCloze,
        _ => PromptType::Cloze,
    }
}

fn lore_entity_type_to_str(e: LoreEntityType) -> &'static str {
    match e {
        LoreEntityType::Person => "person",
        LoreEntityType::Place => "place",
        LoreEntityType::Item => "item",
        LoreEntityType::Faction => "faction",
        LoreEntityType::Neologism => "neologism",
        LoreEntityType::Unknown => "unknown",
    }
}

fn str_to_lore_entity_type(s: &str) -> LoreEntityType {
    match s {
        "person" => LoreEntityType::Person,
        "place" => LoreEntityType::Place,
        "item" => LoreEntityType::Item,
        "faction" => LoreEntityType::Faction,
        "neologism" => LoreEntityType::Neologism,
        _ => LoreEntityType::Unknown,
    }
}

fn lore_user_status_to_str(s: LoreUserStatus) -> &'static str {
    match s {
        LoreUserStatus::AutoFiltered => "auto_filtered",
        LoreUserStatus::IgnoredLore => "ignored_lore",
        LoreUserStatus::AcceptedVocab => "accepted_vocab",
    }
}

fn str_to_lore_user_status(s: &str) -> LoreUserStatus {
    match s {
        "ignored_lore" => LoreUserStatus::IgnoredLore,
        "accepted_vocab" => LoreUserStatus::AcceptedVocab,
        _ => LoreUserStatus::AutoFiltered,
    }
}

fn interaction_type_to_str(t: InteractionType) -> &'static str {
    match t {
        InteractionType::PassiveSeen => "passive_seen",
        InteractionType::ClickedLookup => "clicked_lookup",
        InteractionType::SavedCard => "saved_card",
        InteractionType::MarkedKnown => "marked_known",
        InteractionType::IgnoredLore => "ignored_lore",
    }
}

fn source_mode_to_str(m: SourceMode) -> &'static str {
    match m {
        SourceMode::SubtitleWatch => "subtitle_watch",
        SourceMode::ScreenSnip => "screen_snip",
        SourceMode::CursorSnip => "cursor_snip",
    }
}

fn str_to_source_mode(s: &str) -> SourceMode {
    match s {
        "screen_snip" => SourceMode::ScreenSnip,
        "cursor_snip" => SourceMode::CursorSnip,
        _ => SourceMode::SubtitleWatch,
    }
}

fn register_tag_to_str(r: RegisterTag) -> &'static str {
    match r {
        RegisterTag::Everyday => "everyday",
        RegisterTag::LiteraryArchaic => "literary_archaic",
        RegisterTag::GamingSlang => "gaming_slang",
        RegisterTag::Formal => "formal",
        RegisterTag::Colloquial => "colloquial",
    }
}

fn str_to_register_tag(s: &str) -> RegisterTag {
    match s {
        "literary_archaic" => RegisterTag::LiteraryArchaic,
        "gaming_slang" => RegisterTag::GamingSlang,
        "formal" => RegisterTag::Formal,
        "colloquial" => RegisterTag::Colloquial,
        _ => RegisterTag::Everyday,
    }
}

fn sentence_status_to_str(s: SentenceIPlus1Status) -> &'static str {
    match s {
        SentenceIPlus1Status::IPlus0 => "i+0",
        SentenceIPlus1Status::IPlus1 => "i+1",
        SentenceIPlus1Status::IPlus2Plus => "i+2+",
    }
}

fn str_to_sentence_status(s: &str) -> SentenceIPlus1Status {
    match s {
        "i+1" => SentenceIPlus1Status::IPlus1,
        "i+2+" => SentenceIPlus1Status::IPlus2Plus,
        _ => SentenceIPlus1Status::IPlus0,
    }
}
