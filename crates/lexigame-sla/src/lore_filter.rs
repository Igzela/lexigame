use std::collections::HashSet;

use lexigame_types::{LoreEntityType, LoreUserStatus, Result, WordFamiliarityStatus};
use strsim::levenshtein;

use crate::store::SlaStore;

pub const LORE_AUTO_FILTER_THRESHOLD: f32 = 0.65;
pub const OCR_ARTIFACT_MAX_CONFIDENCE: f32 = 0.72;

static HONORIFIC_AND_LOCATIVE_CUES: &[&str] = &[
    "lord",
    "lady",
    "sir",
    "dame",
    "king",
    "queen",
    "prince",
    "princess",
    "archmage",
    "magister",
    "general",
    "captain",
    "commander",
    "duke",
    "duchess",
    "baron",
    "count",
    "emperor",
    "empress",
    "saint",
    "elder",
    "master",
    "chief",
    "warden",
    "high",
    "of",
    "from",
    "in",
    "at",
    "to",
    "by",
    "into",
    "near",
    "upon",
];

static GAMING_SLANG_BUILTINS: &[&str] = &[
    "aggro", "proc", "nerf", "buff", "debuff", "cooldown", "hitbox", "parry", "stamina", "loot",
    "lore", "mana", "crit", "dps", "aoe", "respawn", "spawn", "kite", "kiting", "gank", "camp",
    "tank", "healer", "mob", "npc", "pvp", "pve", "boss", "quest", "xp", "grinding", "grind",
    "farm", "farming", "craft", "crafting", "stealth", "stun", "dot", "choom",
];

/// High-frequency and literary/archaic standard English core lexicon preserved in Stage 1
/// even when capitalized (`learning-science.md` §2 Stage 1).
static CORE_AND_ARCHAIC_ENGLISH: &[&str] = &[
    // Function & core high-frequency words (plus OCR artifact Levenshtein anchors)
    "a",
    "an",
    "and",
    "are",
    "as",
    "at",
    "be",
    "been",
    "being",
    "between",
    "but",
    "by",
    "can",
    "could",
    "did",
    "do",
    "does",
    "done",
    "down",
    "for",
    "from",
    "had",
    "has",
    "have",
    "he",
    "her",
    "here",
    "him",
    "his",
    "how",
    "i",
    "if",
    "in",
    "into",
    "is",
    "it",
    "its",
    "may",
    "me",
    "might",
    "must",
    "my",
    "no",
    "not",
    "now",
    "of",
    "off",
    "on",
    "one",
    "only",
    "or",
    "our",
    "out",
    "over",
    "shall",
    "she",
    "should",
    "so",
    "some",
    "such",
    "than",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "this",
    "those",
    "though",
    "through",
    "to",
    "too",
    "under",
    "up",
    "upon",
    "us",
    "was",
    "we",
    "were",
    "what",
    "when",
    "where",
    "which",
    "while",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "would",
    "you",
    "your",
    "all",
    "any",
    "both",
    "each",
    "every",
    "few",
    "more",
    "most",
    "much",
    "other",
    "own",
    "same",
    "several",
    "after",
    "again",
    "against",
    "before",
    "behind",
    "below",
    "beneath",
    "beside",
    "beyond",
    "during",
    "except",
    "near",
    "since",
    "until",
    "within",
    "without",
    "always",
    "never",
    "often",
    "seldom",
    "soon",
    "still",
    "yet",
    // Common dialogue & action verbs/nouns/adjectives (including diagnostic & test anchors)
    "allow",
    "ancient",
    "await",
    "battle",
    "bear",
    "beast",
    "become",
    "begin",
    "believe",
    "betray",
    "blade",
    "blood",
    "body",
    "bone",
    "break",
    "bring",
    "burn",
    "call",
    "carry",
    "cast",
    "castle",
    "catch",
    "charge",
    "choose",
    "city",
    "claim",
    "clear",
    "close",
    "cold",
    "come",
    "command",
    "come",
    "cost",
    "create",
    "creep",
    "creeping",
    "cross",
    "crown",
    "cry",
    "curse",
    "cut",
    "damage",
    "dark",
    "darkness",
    "day",
    "dead",
    "death",
    "decide",
    "deep",
    "defeat",
    "defend",
    "destroy",
    "die",
    "door",
    "dragon",
    "draw",
    "dream",
    "drink",
    "drive",
    "drop",
    "duty",
    "earth",
    "east",
    "easy",
    "edge",
    "elder",
    "ember",
    "end",
    "endure",
    "enemy",
    "enter",
    "escape",
    "eternal",
    "evil",
    "eye",
    "face",
    "fade",
    "fail",
    "faith",
    "fall",
    "false",
    "fate",
    "fear",
    "feel",
    "fell",
    "field",
    "fight",
    "find",
    "fire",
    "first",
    "flame",
    "flee",
    "flesh",
    "follow",
    "fool",
    "for",
    "force",
    "forest",
    "forever",
    "forge",
    "forget",
    "forgive",
    "form",
    "forth",
    "fortune",
    "found",
    "free",
    "friend",
    "front",
    "full",
    "future",
    "gate",
    "gather",
    "gaze",
    "general",
    "ghost",
    "gift",
    "give",
    "glory",
    "go",
    "god",
    "gold",
    "good",
    "grace",
    "grave",
    "great",
    "green",
    "ground",
    "grow",
    "guard",
    "guide",
    "guilt",
    "hand",
    "hang",
    "happen",
    "hard",
    "harm",
    "hate",
    "head",
    "heal",
    "hear",
    "heart",
    "heavy",
    "hell",
    "help",
    "hero",
    "hidden",
    "hide",
    "high",
    "hill",
    "history",
    "hold",
    "holy",
    "home",
    "honor",
    "hope",
    "horse",
    "host",
    "hour",
    "house",
    "human",
    "hunger",
    "hunt",
    "hurt",
    "ice",
    "idle",
    "ill",
    "image",
    "iron",
    "island",
    "item",
    "journey",
    "joy",
    "judge",
    "just",
    "keep",
    "key",
    "kill",
    "kind",
    "king",
    "kingdom",
    "knight",
    "know",
    "knowledge",
    "land",
    "last",
    "late",
    "laugh",
    "law",
    "lay",
    "lead",
    "learn",
    "leave",
    "left",
    "legend",
    "less",
    "let",
    "letter",
    "lie",
    "life",
    "light",
    "like",
    "line",
    "listen",
    "little",
    "live",
    "long",
    "look",
    "lord",
    "lose",
    "loss",
    "lost",
    "love",
    "low",
    "luck",
    "magic",
    "maiden",
    "make",
    "man",
    "many",
    "mark",
    "master",
    "matter",
    "mean",
    "meet",
    "memory",
    "men",
    "mercy",
    "message",
    "metal",
    "middle",
    "might",
    "mind",
    "mine",
    "mist",
    "moment",
    "money",
    "moon",
    "morning",
    "mortal",
    "mother",
    "mountain",
    "move",
    "name",
    "narrow",
    "nature",
    "need",
    "new",
    "night",
    "noble",
    "north",
    "note",
    "nothing",
    "oath",
    "offer",
    "old",
    "open",
    "order",
    "pain",
    "pale",
    "part",
    "pass",
    "past",
    "path",
    "pay",
    "peace",
    "people",
    "peril",
    "place",
    "plan",
    "play",
    "please",
    "point",
    "poison",
    "poor",
    "portal",
    "power",
    "pray",
    "prepare",
    "price",
    "pride",
    "priest",
    "prince",
    "prison",
    "promise",
    "protect",
    "prove",
    "pull",
    "pure",
    "purpose",
    "push",
    "put",
    "queen",
    "quest",
    "quick",
    "quiet",
    "quite",
    "rage",
    "rain",
    "raise",
    "reach",
    "read",
    "ready",
    "real",
    "realm",
    "reason",
    "receive",
    "red",
    "refuse",
    "reign",
    "release",
    "relic",
    "remain",
    "remember",
    "remove",
    "render",
    "repeat",
    "reply",
    "rest",
    "restore",
    "return",
    "reveal",
    "revenge",
    "reward",
    "rich",
    "ride",
    "right",
    "ring",
    "rise",
    "ritual",
    "river",
    "road",
    "roam",
    "rock",
    "role",
    "room",
    "root",
    "round",
    "royal",
    "ruin",
    "rule",
    "run",
    "rush",
    "rust",
    "sacred",
    "sad",
    "safe",
    "saint",
    "sake",
    "save",
    "say",
    "scar",
    "sea",
    "seal",
    "search",
    "season",
    "seat",
    "second",
    "secret",
    "see",
    "seek",
    "seem",
    "seize",
    "send",
    "sense",
    "serve",
    "service",
    "set",
    "settle",
    "seven",
    "shade",
    "shadow",
    "shake",
    "shame",
    "shape",
    "share",
    "sharp",
    "shatter",
    "shield",
    "shine",
    "ship",
    "shock",
    "short",
    "shot",
    "show",
    "shut",
    "side",
    "sight",
    "sign",
    "silence",
    "silent",
    "silver",
    "simple",
    "sin",
    "sing",
    "single",
    "sink",
    "sister",
    "sit",
    "site",
    "skill",
    "skin",
    "sky",
    "slaughter",
    "sleep",
    "slow",
    "small",
    "smoke",
    "snow",
    "soft",
    "soil",
    "soldier",
    "solemn",
    "son",
    "song",
    "sorrow",
    "sort",
    "soul",
    "sound",
    "source",
    "south",
    "space",
    "spare",
    "speak",
    "spear",
    "speech",
    "speed",
    "spell",
    "spend",
    "spirit",
    "spoke",
    "spoken",
    "spot",
    "spread",
    "spring",
    "stand",
    "star",
    "start",
    "state",
    "stay",
    "steal",
    "steel",
    "step",
    "stone",
    "stop",
    "storm",
    "story",
    "strange",
    "stranger",
    "stream",
    "street",
    "strength",
    "strike",
    "strong",
    "struck",
    "struggle",
    "study",
    "subject",
    "succeed",
    "sudden",
    "suffer",
    "summon",
    "sun",
    "supply",
    "support",
    "sure",
    "surface",
    "surrender",
    "survive",
    "suspect",
    "swear",
    "sweet",
    "swift",
    "sword",
    "symbol",
    "system",
    "table",
    "take",
    "tale",
    "talk",
    "tall",
    "tame",
    "target",
    "task",
    "taste",
    "teach",
    "tear",
    "tell",
    "temple",
    "terror",
    "test",
    "thank",
    "thick",
    "thief",
    "thin",
    "thing",
    "think",
    "thirst",
    "thorn",
    "thought",
    "thousand",
    "thread",
    "threat",
    "three",
    "throat",
    "throne",
    "throw",
    "thrown",
    "thunder",
    "tide",
    "tie",
    "time",
    "tired",
    "title",
    "today",
    "together",
    "tomb",
    "tomorrow",
    "tongue",
    "tonight",
    "torch",
    "torn",
    "touch",
    "tough",
    "tower",
    "town",
    "trace",
    "track",
    "trade",
    "trail",
    "train",
    "traitor",
    "trap",
    "travel",
    "treasure",
    "treat",
    "tree",
    "tremble",
    "trial",
    "tribe",
    "trick",
    "trigger",
    "triumph",
    "trouble",
    "true",
    "trust",
    "truth",
    "try",
    "turn",
    "twelve",
    "twenty",
    "twice",
    "twin",
    "twist",
    "two",
    "type",
    "ugly",
    "unable",
    "unbroken",
    "uncertain",
    "undead",
    "understand",
    "undo",
    "unfold",
    "unholy",
    "unite",
    "unknown",
    "unless",
    "unlock",
    "until",
    "unseen",
    "unveil",
    "unworthy",
    "urge",
    "use",
    "useful",
    "useless",
    "usual",
    "vain",
    "vale",
    "valley",
    "valor",
    "value",
    "vanish",
    "vast",
    "veil",
    "vein",
    "vengeance",
    "venom",
    "vessel",
    "victory",
    "view",
    "vile",
    "village",
    "villain",
    "virtue",
    "vision",
    "visit",
    "voice",
    "void",
    "vow",
    "wait",
    "wake",
    "walk",
    "wall",
    "wander",
    "want",
    "war",
    "ward",
    "warn",
    "warning",
    "warrior",
    "wash",
    "waste",
    "watch",
    "water",
    "wave",
    "way",
    "weak",
    "wealth",
    "weapon",
    "wear",
    "weary",
    "weather",
    "web",
    "week",
    "weep",
    "weight",
    "welcome",
    "well",
    "west",
    "wet",
    "wheel",
    "whisper",
    "white",
    "whole",
    "wicked",
    "wide",
    "wild",
    "wilderness",
    "will",
    "willing",
    "win",
    "wind",
    "window",
    "wine",
    "wing",
    "winter",
    "wisdom",
    "wise",
    "wish",
    "witch",
    "withdraw",
    "wither",
    "witness",
    "wolf",
    "woman",
    "women",
    "wonder",
    "wood",
    "wooden",
    "word",
    "work",
    "world",
    "worm",
    "worn",
    "worse",
    "worst",
    "worth",
    "worthy",
    "wound",
    "wrath",
    "wreck",
    "wretch",
    "wretched",
    "write",
    "written",
    "wrong",
    "year",
    "yellow",
    "yes",
    "yesterday",
    "yield",
    "young",
    "youth",
    "zeal",
    // Literary / Archaic & B2-C2 vocabulary explicitly protected by Stage 1
    "blight",
    "usurp",
    "covenant",
    "citadel",
    "heresy",
    "sovereign",
    "tarnish",
    "tarnished",
    "forsworn",
    "forsake",
    "forsaken",
    "slay",
    "slain",
    "heed",
    "omen",
    "thwart",
    "beseech",
    "forfeit",
    "forbear",
    "sepulcher",
    "obsequious",
    "reluctant",
    "abyss",
    "arcane",
    "augury",
    "bane",
    "banish",
    "bastion",
    "behold",
    "betroth",
    "cataclysm",
    "chalice",
    "chronicle",
    "consecrate",
    "cower",
    "creed",
    "crimson",
    "crypt",
    "decree",
    "defile",
    "deliverance",
    "desecrate",
    "desolate",
    "destiny",
    "devour",
    "dominion",
    "doom",
    "dread",
    "eclipse",
    "edifice",
    "elusive",
    "emissary",
    "enclave",
    "entreat",
    "ephemeral",
    "epoch",
    "ethereal",
    "exile",
    "fable",
    "falter",
    "fanatic",
    "fealty",
    "fester",
    "fief",
    "fiend",
    "foe",
    "forbid",
    "foul",
    "frenzy",
    "galleon",
    "garrison",
    "gauntlet",
    "ghastly",
    "gloom",
    "grimoire",
    "guise",
    "hallow",
    "hallowed",
    "harbinger",
    "haven",
    "heir",
    "helm",
    "herald",
    "hollow",
    "horde",
    "idol",
    "ignoble",
    "impale",
    "impending",
    "implore",
    "incantation",
    "incursion",
    "iniquity",
    "inscribe",
    "insidious",
    "interdict",
    "invoke",
    "ire",
    "keel",
    "kinsman",
    "labyrinth",
    "lament",
    "lantern",
    "lair",
    "legacy",
    "legion",
    "lore",
    "lurk",
    "malice",
    "mantle",
    "martyr",
    "mire",
    "monolith",
    "mourn",
    "myth",
    "nefarious",
    "nexus",
    "oblivion",
    "obscure",
    "obelisk",
    "oracle",
    "ordain",
    "outcast",
    "overlord",
    "pact",
    "paragon",
    "parchment",
    "penance",
    "perish",
    "pestilence",
    "phantom",
    "piety",
    "pilgrim",
    "plague",
    "pledge",
    "plunder",
    "portent",
    "precept",
    "profane",
    "prophecy",
    "prophet",
    "prowess",
    "purgatory",
    "purge",
    "quell",
    "radiant",
    "rampart",
    "ransom",
    "ravage",
    "rebuke",
    "reckoning",
    "reclaim",
    "redemption",
    "remnant",
    "renounce",
    "repent",
    "requiem",
    "resolute",
    "retribution",
    "revere",
    "reverence",
    "rift",
    "rite",
    "roost",
    "rune",
    "ruthless",
    "sanctuary",
    "sanctum",
    "sanguine",
    "scepter",
    "scourge",
    "scribe",
    "scripture",
    "scythe",
    "seethe",
    "sentinel",
    "seraph",
    "serpent",
    "servitude",
    "shackle",
    "shrine",
    "shroud",
    "siege",
    "sigil",
    "sinister",
    "skirmish",
    "slumber",
    "smite",
    "smitten",
    "solace",
    "solitude",
    "sorcery",
    "spectral",
    "spire",
    "squander",
    "stalwart",
    "staunch",
    "steed",
    "strife",
    "subjugate",
    "succumb",
    "sunder",
    "supplant",
    "supplicate",
    "tempest",
    "tenet",
    "thrall",
    "threshold",
    "tome",
    "torment",
    "traitorous",
    "transgress",
    "treachery",
    "tribute",
    "tyranny",
    "tyrant",
    "umbrage",
    "unfettered",
    "unhallowed",
    "unyielding",
    "usurper",
    "valiant",
    "vanguard",
    "vanquish",
    "vassal",
    "verdict",
    "vestige",
    "vigil",
    "vigilant",
    "vindicator",
    "visage",
    "void",
    "warden",
    "warlord",
    "wield",
    "wraith",
    "wrest",
    "wretched",
    "zealot",
    // Irregulars
    "was",
    "were",
    "been",
    "had",
    "has",
    "did",
    "done",
    "went",
    "gone",
    "came",
    "saw",
    "seen",
    "took",
    "taken",
    "gave",
    "given",
    "got",
    "gotten",
    "made",
    "knew",
    "known",
    "thought",
    "told",
    "found",
    "felt",
    "left",
    "kept",
    "held",
    "brought",
    "began",
    "begun",
    "wrote",
    "written",
    "stood",
    "heard",
    "let",
    "meant",
    "set",
    "met",
    "ran",
    "paid",
    "sat",
    "spoke",
    "spoken",
    "lay",
    "lain",
    "led",
    "read",
    "grew",
    "grown",
    "lost",
    "fell",
    "fallen",
    "sent",
    "built",
    "understood",
    "drawn",
    "drew",
    "broke",
    "broken",
    "spent",
    "cut",
    "rose",
    "risen",
    "drove",
    "driven",
    "bought",
    "wore",
    "worn",
    "chose",
    "chosen",
    "sought",
    "taught",
    "caught",
    "fought",
    "forbade",
    "forbidden",
    "forbore",
    "forborne",
    "forswore",
    "smote",
    "slew",
    "slain",
    "abode",
    "swore",
    "sworn",
    "bore",
    "borne",
    "wove",
    "woven",
    "strode",
    "trod",
    "trodden",
    "beheld",
    "forsook",
    "forsaken",
    "withheld",
    "withstood",
];

static IRREGULAR_LEMMA_MAP: &[(&str, &str)] = &[
    ("slain", "slay"),
    ("slew", "slay"),
    ("forsaken", "forsake"),
    ("forsook", "forsake"),
    ("forsworn", "forswear"),
    ("forswore", "forswear"),
    ("sought", "seek"),
    ("besought", "beseech"),
    ("forborne", "forbear"),
    ("forbore", "forbear"),
    ("tarnished", "tarnish"),
    ("creeping", "creep"),
    ("crept", "creep"),
    ("smitten", "smite"),
    ("smote", "smite"),
    ("fled", "flee"),
    ("sworn", "swear"),
    ("swore", "swear"),
    ("borne", "bear"),
    ("bore", "bear"),
    ("wrought", "work"),
    ("beheld", "behold"),
    ("abode", "abide"),
    ("bidden", "bid"),
    ("bade", "bid"),
    ("chidden", "chide"),
    ("striven", "strive"),
    ("strove", "strive"),
    ("cloven", "cleave"),
    ("cleft", "cleave"),
    ("bound", "bind"),
    ("wound", "wind"),
];

/// Upstream token-level lexical signal (from `lexigame-nlp` `lexicon.db` or offline fallback).
#[derive(Debug, Clone, PartialEq)]
pub struct LoreTokenInput {
    pub raw_text: String,
    pub char_start: usize,
    pub char_end: usize,
    pub ocr_confidence: f32,
    /// If `Some(true)`, upstream lexicon confirms this is a real English word (`Zipf > 1.5`).
    /// If `None`, Stage 1 evaluates using the built-in English/archaic/slang fallback table.
    pub is_in_standard_lexicon: Option<bool>,
    pub zipf_score: Option<f32>,
    pub lemma_hint: Option<String>,
    pub is_gaming_slang: bool,
}

/// Output decision from the 4-stage `LoreFilter` for one token.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoreTokenDecision {
    pub raw_text: String,
    pub clean_surface: String,
    pub surface_norm: String,
    pub lemma: String,
    pub char_start: usize,
    pub char_end: usize,
    pub is_oov: bool,
    pub is_lore: bool,
    pub is_ocr_artifact_suspect: bool,
    pub lore_score: f32,
    pub status: WordFamiliarityStatus,
    pub user_override: Option<LoreUserStatus>,
    pub seen_count_in_game: u32,
}

/// 4-stage proper-noun & fantasy-lore filter (`learning-science.md` §2).
#[derive(Debug, Clone)]
pub struct LoreFilter {
    core_words: HashSet<&'static str>,
    gaming_slang: HashSet<&'static str>,
    honorifics_locatives: HashSet<&'static str>,
}

impl Default for LoreFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl LoreFilter {
    pub fn new() -> Self {
        Self {
            core_words: CORE_AND_ARCHAIC_ENGLISH.iter().copied().collect(),
            gaming_slang: GAMING_SLANG_BUILTINS.iter().copied().collect(),
            honorifics_locatives: HONORIFIC_AND_LOCATIVE_CUES.iter().copied().collect(),
        }
    }

    /// Evaluates a raw sentence using the 4-stage pipeline, updating `game_lore_lexicon` in `store`.
    pub fn evaluate_sentence_text(
        &self,
        store: &SlaStore,
        game_id: &str,
        sentence: &str,
        ocr_confidence: f32,
        now_ms: i64,
    ) -> Result<Vec<LoreTokenDecision>> {
        let tokens = tokenize_sentence_for_lore(sentence, ocr_confidence);
        self.evaluate_tokens(store, game_id, &tokens, now_ms)
    }

    /// Evaluates a token sequence through all 4 stages of `lore_filter`.
    pub fn evaluate_tokens(
        &self,
        store: &SlaStore,
        game_id: &str,
        tokens: &[LoreTokenInput],
        now_ms: i64,
    ) -> Result<Vec<LoreTokenDecision>> {
        let alpha_tokens: Vec<&LoreTokenInput> = tokens
            .iter()
            .filter(|t| t.raw_text.chars().any(|c| c.is_alphabetic()))
            .collect();
        let all_caps_count = alpha_tokens
            .iter()
            .filter(|t| {
                let letters: Vec<char> = t.raw_text.chars().filter(|c| c.is_alphabetic()).collect();
                letters.len() >= 2 && letters.iter().all(|c| c.is_uppercase())
            })
            .count();
        let is_all_caps_ui =
            !alpha_tokens.is_empty() && (all_caps_count as f32 / alpha_tokens.len() as f32) > 0.60;

        // Track lowercase forms occurring within the same sentence as well.
        let mut sentence_lowercase_norms: HashSet<String> = HashSet::new();
        for tok in tokens {
            let (clean, _) = strip_genitive_and_punct(&tok.raw_text);
            if !clean.is_empty()
                && clean.chars().any(|c| c.is_alphabetic())
                && clean.chars().all(|c| !c.is_uppercase())
            {
                sentence_lowercase_norms.insert(clean.to_lowercase());
            }
        }

        let mut decisions = Vec::with_capacity(tokens.len());
        let mut promoted_in_utterance: HashSet<String> = HashSet::new();

        for (idx, tok) in tokens.iter().enumerate() {
            let (clean_surface, has_trailing_genitive) = strip_genitive_and_punct(&tok.raw_text);
            if clean_surface.is_empty() || !clean_surface.chars().any(|c| c.is_alphabetic()) {
                continue;
            }
            let surface_norm = clean_surface.to_lowercase();

            // Check Stage 4 / Stage 3 persisted status first.
            let existing_lore = store.get_game_lore(game_id, &surface_norm)?;
            if let Some(entry) = &existing_lore {
                if entry.user_status == LoreUserStatus::IgnoredLore {
                    decisions.push(LoreTokenDecision {
                        raw_text: tok.raw_text.clone(),
                        clean_surface,
                        surface_norm,
                        lemma: tok
                            .lemma_hint
                            .clone()
                            .unwrap_or_else(|| self.lemmatize_simple(&tok.raw_text)),
                        char_start: tok.char_start,
                        char_end: tok.char_end,
                        is_oov: false,
                        is_lore: true,
                        is_ocr_artifact_suspect: false,
                        lore_score: 1.0,
                        status: WordFamiliarityStatus::ProperNounLore,
                        user_override: Some(LoreUserStatus::IgnoredLore),
                        seen_count_in_game: entry.seen_count,
                    });
                    continue;
                }
            }

            // Stage 1: Canonical Lexical & Game-Slang Lookup Gate
            let lemma = tok
                .lemma_hint
                .as_deref()
                .map(|l| l.trim().to_lowercase())
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| self.lemmatize_simple(&clean_surface));

            let is_slang = tok.is_gaming_slang
                || self.gaming_slang.contains(surface_norm.as_str())
                || self.gaming_slang.contains(lemma.as_str());

            let in_standard_english = match tok.is_in_standard_lexicon {
                Some(true) => tok.zipf_score.map(|z| z > 1.5).unwrap_or(true),
                Some(false) => self.is_known_english_stem(&surface_norm, &lemma),
                None => self.is_known_english_stem(&surface_norm, &lemma),
            };
            let is_oov = !(in_standard_english || is_slang);

            // Stage 4 explicit 'accepted_vocab' override forces non-lore.
            if let Some(entry) = &existing_lore {
                if entry.user_status == LoreUserStatus::AcceptedVocab {
                    decisions.push(LoreTokenDecision {
                        raw_text: tok.raw_text.clone(),
                        clean_surface,
                        surface_norm,
                        lemma,
                        char_start: tok.char_start,
                        char_end: tok.char_end,
                        is_oov,
                        is_lore: false,
                        is_ocr_artifact_suspect: false,
                        lore_score: 0.0,
                        status: WordFamiliarityStatus::TargetIPlus1,
                        user_override: Some(LoreUserStatus::AcceptedVocab),
                        seen_count_in_game: entry.seen_count,
                    });
                    continue;
                }
            }

            // Stage 1 preservation: real English literary/archaic/slang words are NOT auto-filtered as lore.
            if !is_oov {
                decisions.push(LoreTokenDecision {
                    raw_text: tok.raw_text.clone(),
                    clean_surface,
                    surface_norm,
                    lemma,
                    char_start: tok.char_start,
                    char_end: tok.char_end,
                    is_oov: false,
                    is_lore: false,
                    is_ocr_artifact_suspect: false,
                    lore_score: 0.0,
                    status: WordFamiliarityStatus::TargetIPlus1,
                    user_override: None,
                    seen_count_in_game: 0,
                });
                continue;
            }

            // Stage 2: OCR Artifact Guard when ocr_confidence < 0.72
            if tok.ocr_confidence < OCR_ARTIFACT_MAX_CONFIDENCE
                && self.is_near_high_freq_ocr_artifact(&surface_norm)
            {
                decisions.push(LoreTokenDecision {
                    raw_text: tok.raw_text.clone(),
                    clean_surface,
                    surface_norm,
                    lemma,
                    char_start: tok.char_start,
                    char_end: tok.char_end,
                    is_oov: true,
                    is_lore: false,
                    is_ocr_artifact_suspect: true,
                    lore_score: 0.0,
                    status: WordFamiliarityStatus::OcrArtifactSuspect,
                    user_override: None,
                    seen_count_in_game: 0,
                });
                continue;
            }

            // Stage 2: Orthographic, Morpho-Syntactic & Context Scoring
            let is_title_cased = is_title_case(&clean_surface);
            let mut score: f32 = 0.0;

            if idx > 0 && is_title_cased && !is_all_caps_ui {
                score += 0.45;
            }
            if is_oov {
                score += 0.30;
            }

            let prev_cue = idx
                .checked_sub(1)
                .and_then(|p| tokens.get(p))
                .map(|t| strip_genitive_and_punct(&t.raw_text).0.to_lowercase())
                .is_some_and(|w| self.honorifics_locatives.contains(w.as_str()));
            let next_is_genitive = tokens
                .get(idx + 1)
                .is_some_and(|t| t.raw_text == "'s" || t.raw_text == "’s" || t.raw_text == "'");
            if prev_cue || has_trailing_genitive || next_is_genitive {
                score += 0.25;
            }

            let prev_title = idx
                .checked_sub(1)
                .and_then(|p| tokens.get(p))
                .is_some_and(|t| is_title_case(&strip_genitive_and_punct(&t.raw_text).0));
            let next_title = tokens
                .get(idx + 1)
                .is_some_and(|t| is_title_case(&strip_genitive_and_punct(&t.raw_text).0));
            if is_title_cased && !is_all_caps_ui && (prev_title || next_title) {
                score += 0.20;
            }

            let seen_lowercase_before = sentence_lowercase_norms.contains(&surface_norm)
                || store.has_lowercase_sighting(game_id, &surface_norm)?;
            if seen_lowercase_before {
                score -= 0.35;
            }
            score = score.clamp(0.0, 1.0);

            // Stage 3: Game-Scoped Dynamic Lore Promotion (seen >= 2 across utterances OR score >= 0.65)
            let mut seen_count_in_game = existing_lore.as_ref().map(|e| e.seen_count).unwrap_or(0);
            let mut is_lore = score >= LORE_AUTO_FILTER_THRESHOLD;

            if (is_title_cased && !is_all_caps_ui) || is_lore {
                if promoted_in_utterance.insert(surface_norm.clone()) {
                    let will_auto_promote = existing_lore
                        .as_ref()
                        .is_some_and(|e| e.seen_count >= 1 && is_title_cased && !is_all_caps_ui);
                    let effective_score = if will_auto_promote {
                        score.max(LORE_AUTO_FILTER_THRESHOLD)
                    } else {
                        score
                    };
                    let entry = store.upsert_game_lore(
                        game_id,
                        &surface_norm,
                        LoreEntityType::Unknown,
                        effective_score,
                        LoreUserStatus::AutoFiltered,
                        now_ms,
                    )?;
                    seen_count_in_game = entry.seen_count;
                    if (is_title_cased && !is_all_caps_ui && entry.seen_count >= 2)
                        || entry.auto_flag_score >= LORE_AUTO_FILTER_THRESHOLD
                    {
                        is_lore = true;
                        score = entry.auto_flag_score;
                    }
                } else if seen_count_in_game >= 2 && is_title_cased && !is_all_caps_ui {
                    is_lore = true;
                }
            }

            let status = if is_lore {
                WordFamiliarityStatus::ProperNounLore
            } else {
                WordFamiliarityStatus::RarePlus2
            };

            decisions.push(LoreTokenDecision {
                raw_text: tok.raw_text.clone(),
                clean_surface,
                surface_norm,
                lemma,
                char_start: tok.char_start,
                char_end: tok.char_end,
                is_oov: true,
                is_lore,
                is_ocr_artifact_suspect: false,
                lore_score: score,
                status,
                user_override: None,
                seen_count_in_game,
            });
        }

        Ok(decisions)
    }

    /// Stage 4 one-click override: ignores a lore entity (and all possessive/inflected variants)
    /// in `game_id`.
    pub fn override_ignore_lore(
        &self,
        store: &SlaStore,
        game_id: &str,
        surface: &str,
        entity_type: LoreEntityType,
        now_ms: i64,
    ) -> Result<()> {
        let (clean, _) = strip_genitive_and_punct(surface);
        let norm = clean.to_lowercase();
        store.set_game_lore_status(
            game_id,
            &norm,
            entity_type,
            LoreUserStatus::IgnoredLore,
            now_ms,
        )?;
        Ok(())
    }

    /// Stage 4 one-click override: promotes an erroneously filtered token back to eligible vocab.
    pub fn override_accept_vocab(
        &self,
        store: &SlaStore,
        game_id: &str,
        surface: &str,
        now_ms: i64,
    ) -> Result<()> {
        let (clean, _) = strip_genitive_and_punct(surface);
        let norm = clean.to_lowercase();
        store.set_game_lore_status(
            game_id,
            &norm,
            LoreEntityType::Unknown,
            LoreUserStatus::AcceptedVocab,
            now_ms,
        )?;
        Ok(())
    }

    fn is_known_english_stem(&self, surface_norm: &str, lemma: &str) -> bool {
        if self.core_words.contains(surface_norm) || self.core_words.contains(lemma) {
            return true;
        }
        // Check regular inflection suffixes against known core English stems.
        for suffix in ["ing", "ed", "es", "s", "ly", "er", "est", "ness", "ment"] {
            if let Some(stem) = surface_norm.strip_suffix(suffix) {
                if stem.len() >= 3 && self.core_words.contains(stem) {
                    return true;
                }
                // Handle dropped trailing 'e' (e.g. "usurping" / "creeping" / "forsaking")
                let with_e = format!("{stem}e");
                if stem.len() >= 3 && self.core_words.contains(with_e.as_str()) {
                    return true;
                }
            }
        }
        false
    }

    fn lemmatize_simple(&self, raw: &str) -> String {
        let (clean, _) = strip_genitive_and_punct(raw);
        let lower = clean.to_lowercase();
        for &(form, lemma) in IRREGULAR_LEMMA_MAP {
            if lower == form {
                return lemma.to_string();
            }
        }
        if self.core_words.contains(lower.as_str()) {
            return lower;
        }
        for (suffix, min_stem) in [("ing", 3), ("ed", 3), ("es", 3), ("s", 3)] {
            if let Some(stem) = lower.strip_suffix(suffix) {
                if stem.len() >= min_stem {
                    if self.core_words.contains(stem) {
                        return stem.to_string();
                    }
                    let with_e = format!("{stem}e");
                    if self.core_words.contains(with_e.as_str()) {
                        return with_e;
                    }
                }
            }
        }
        lower
    }

    fn is_near_high_freq_ocr_artifact(&self, surface_norm: &str) -> bool {
        if surface_norm.len() < 3 {
            return false;
        }
        let max_dist = if surface_norm.len() <= 5 { 1 } else { 2 };
        self.core_words.iter().any(|&w| {
            let len_diff = (w.len() as isize - surface_norm.len() as isize).unsigned_abs();
            len_diff <= max_dist && levenshtein(surface_norm, w) <= max_dist
        })
    }
}

/// Tokenizes a plain English sentence into `LoreTokenInput` with exact 0-based `char` offsets.
pub fn tokenize_sentence_for_lore(sentence: &str, ocr_confidence: f32) -> Vec<LoreTokenInput> {
    let mut out = Vec::new();
    let mut current_start_char: Option<usize> = None;
    let mut current_start_byte: usize = 0;

    for (char_idx, (byte_idx, ch)) in sentence.char_indices().enumerate() {
        let is_word_char = ch.is_alphanumeric() || ch == '\'' || ch == '’' || ch == '-';
        if is_word_char {
            if current_start_char.is_none() {
                current_start_char = Some(char_idx);
                current_start_byte = byte_idx;
            }
        } else if let Some(start_c) = current_start_char.take() {
            let raw = &sentence[current_start_byte..byte_idx];
            if !raw.is_empty() {
                out.push(LoreTokenInput {
                    raw_text: raw.to_string(),
                    char_start: start_c,
                    char_end: char_idx,
                    ocr_confidence,
                    is_in_standard_lexicon: None,
                    zipf_score: None,
                    lemma_hint: None,
                    is_gaming_slang: false,
                });
            }
        }
    }

    if let Some(start_c) = current_start_char {
        let total_chars = sentence.chars().count();
        let raw = &sentence[current_start_byte..];
        if !raw.is_empty() {
            out.push(LoreTokenInput {
                raw_text: raw.to_string(),
                char_start: start_c,
                char_end: total_chars,
                ocr_confidence,
                is_in_standard_lexicon: None,
                zipf_score: None,
                lemma_hint: None,
                is_gaming_slang: false,
            });
        }
    }

    out
}

/// Strips outer punctuation and trailing genitive `'s` / `’s` / `'` from a token.
pub fn strip_genitive_and_punct(raw: &str) -> (String, bool) {
    let trimmed = raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’');
    let mut has_genitive = false;
    let base = if let Some(s) = trimmed
        .strip_suffix("'s")
        .or_else(|| trimmed.strip_suffix("’s"))
        .or_else(|| trimmed.strip_suffix("'S"))
        .or_else(|| trimmed.strip_suffix("’S"))
    {
        has_genitive = true;
        s
    } else if trimmed.ends_with('\'') || trimmed.ends_with('’') {
        if trimmed.len() >= 2 && trimmed[..trimmed.len() - 1].ends_with('s') {
            has_genitive = true;
        }
        trimmed.trim_end_matches(['\'', '’'])
    } else {
        trimmed
    };
    let clean = base.trim_matches(|c: char| !c.is_alphanumeric());
    (clean.to_string(), has_genitive)
}

fn is_title_case(s: &str) -> bool {
    let mut chars = s.chars().filter(|c| c.is_alphabetic());
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    chars.any(|c| c.is_lowercase())
}
