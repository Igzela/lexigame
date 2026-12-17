use std::collections::HashSet;
use std::sync::OnceLock;

/// Normalizes common Unicode / OCR typography artifacts (curly quotes, ligatures, dashes)
/// into clean ASCII equivalents while keeping semantic content intact.
pub fn normalize_ocr_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\u{2018}' | '\u{2019}' | '\u{02BC}' | '\u{02B9}' | '`' => out.push('\''),
            '\u{201C}' | '\u{201D}' | '\u{00AB}' | '\u{00BB}' => out.push('"'),
            '\u{2013}' | '\u{2014}' | '\u{2212}' => out.push('-'),
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{00A0}' | '\u{2007}' | '\u{202F}' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// Normalizes a single surface word into lowercase lookup form (expanding ligatures & quotes).
pub fn normalize_word_key(word: &str) -> String {
    normalize_ocr_text(word).trim().to_lowercase()
}

/// A lexical token extracted from a sentence with exact 0-based Unicode scalar (`char`)
/// offsets into the original input string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenSpan {
    pub token_index: usize,
    pub raw: String,
    pub clean: String,
    pub clean_lower: String,
    pub possessive_stem: Option<String>,
    /// 0-based `char` offsets of the full non-whitespace chunk in the source sentence.
    pub char_start: usize,
    pub char_end: usize,
    /// 0-based `char` offsets of the stripped core token in the source sentence.
    pub clean_char_start: usize,
    pub clean_char_end: usize,
    pub leading_punct: String,
    pub trailing_punct: String,
    pub preceded_by_comma: bool,
    pub preceded_by_clause_break: bool,
    pub preceded_by_sentence_break: bool,
    pub is_capitalized: bool,
    pub is_all_caps: bool,
    pub has_digit: bool,
    pub has_hyphen: bool,
}

impl TokenSpan {
    /// Returns the lookup stem prioritizing possessive stripping when `possessive_stem` is set,
    /// otherwise `clean_lower`.
    pub fn base_lower(&self) -> &str {
        self.possessive_stem.as_deref().unwrap_or(&self.clean_lower)
    }

    /// Returns true if this token is followed by a comma, semicolon, colon, or sentence terminator.
    pub fn has_clause_ending_punct(&self) -> bool {
        self.trailing_punct
            .chars()
            .any(|c| matches!(c, ',' | ';' | ':' | '.' | '!' | '?'))
    }

    /// Returns true if this token terminates a sentence.
    pub fn has_sentence_ending_punct(&self) -> bool {
        self.trailing_punct
            .chars()
            .any(|c| matches!(c, '.' | '!' | '?'))
    }
}

fn known_apostrophe_keep_prefixes() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        [
            "'tis", "'twas", "'twere", "'twill", "'twould", "'em", "'cause", "'gainst", "'mid",
            "'neath", "'round", "'til", "o'er", "ne'er", "e'er", "e'en",
        ]
        .into_iter()
        .collect()
    })
}

fn non_possessive_s_contractions() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        [
            "it's",
            "he's",
            "she's",
            "that's",
            "what's",
            "who's",
            "there's",
            "here's",
            "where's",
            "when's",
            "why's",
            "how's",
            "let's",
            "everyone's",
            "someone's",
            "anyone's",
            "nobody's",
            "nothing's",
            "everything's",
        ]
        .into_iter()
        .collect()
    })
}

fn is_leading_punct_char(c: char) -> bool {
    matches!(
        c,
        '"' | '('
            | '['
            | '{'
            | '<'
            | '\u{201C}'
            | '\u{201D}'
            | '\u{00AB}'
            | '\u{2018}'
            | '\''
            | '-'
            | '\u{2013}'
            | '\u{2014}'
            | '!'
            | '?'
            | ','
            | '.'
            | ':'
            | ';'
            | '*'
            | '#'
    )
}

fn is_trailing_punct_char(c: char) -> bool {
    matches!(
        c,
        '"' | ')'
            | ']'
            | '}'
            | '>'
            | '\u{201C}'
            | '\u{201D}'
            | '\u{00BB}'
            | '\u{2019}'
            | '\''
            | '-'
            | '\u{2013}'
            | '\u{2014}'
            | '!'
            | '?'
            | ','
            | '.'
            | ':'
            | ';'
            | '*'
            | '%'
    )
}

fn is_token_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{2014}' | '\u{2013}')
}

/// Tokenizes `sentence` into lexical [`TokenSpan`]s preserving exact Unicode scalar (`char`)
/// offsets into the original `sentence` string.
pub fn tokenize_with_spans(sentence: &str) -> Vec<TokenSpan> {
    let mut tokens = Vec::new();
    let chars_with_bytes: Vec<(usize, char)> = sentence.char_indices().collect();
    let total_chars = chars_with_bytes.len();

    let mut i = 0usize;
    let mut next_preceded_by_comma = false;
    let mut next_preceded_by_clause_break = false;
    let mut next_preceded_by_sentence_break = true;

    while i < total_chars {
        let (_, ch) = chars_with_bytes[i];
        if is_token_separator(ch) {
            if matches!(ch, '\u{2014}' | '\u{2013}') {
                next_preceded_by_clause_break = true;
            } else if ch == '\n' {
                next_preceded_by_sentence_break = true;
                next_preceded_by_clause_break = true;
            }
            i += 1;
            continue;
        }

        let start_char = i;
        while i < total_chars && !is_token_separator(chars_with_bytes[i].1) {
            i += 1;
        }
        let end_char = i;

        let start_byte = chars_with_bytes[start_char].0;
        let end_byte = if end_char < total_chars {
            chars_with_bytes[end_char].0
        } else {
            sentence.len()
        };
        let raw = &sentence[start_byte..end_byte];
        let raw_norm_lower = normalize_word_key(raw);

        // Trim leading punctuation while preserving canonical leading-apostrophe contractions ('tis, 'em).
        let mut lead_count = 0usize;
        let raw_chars: Vec<char> = raw.chars().collect();
        while lead_count < raw_chars.len() {
            let remaining_norm =
                normalize_word_key(&raw_chars[lead_count..].iter().collect::<String>());
            let trimmed_trail_norm = remaining_norm
                .trim_end_matches(|c: char| is_trailing_punct_char(c) && c != '\'')
                .to_string();
            if known_apostrophe_keep_prefixes().contains(trimmed_trail_norm.as_str()) {
                break;
            }
            if is_leading_punct_char(raw_chars[lead_count]) {
                lead_count += 1;
            } else {
                break;
            }
        }

        let mut trail_start = raw_chars.len();
        while trail_start > lead_count {
            let c = raw_chars[trail_start - 1];
            // Keep trailing apostrophe for plural possessive like `knights'`? No, strip trailing `'` unless word ends in `'`.
            if is_trailing_punct_char(c) {
                trail_start -= 1;
            } else {
                break;
            }
        }

        // Pure punctuation chunk (e.g. `"..."`, `","`, `"--"`, `"!"`) updates punctuation flags for next word.
        if lead_count >= trail_start {
            if let Some(prev) = tokens.last_mut() {
                let prev_tok: &mut TokenSpan = prev;
                prev_tok.trailing_punct.push_str(raw);
            }
            if raw.chars().any(|c| matches!(c, ',')) {
                next_preceded_by_comma = true;
                next_preceded_by_clause_break = true;
            }
            if raw
                .chars()
                .any(|c| matches!(c, ';' | ':' | '-' | '\u{2013}' | '\u{2014}'))
            {
                next_preceded_by_clause_break = true;
            }
            if raw.chars().any(|c| matches!(c, '.' | '!' | '?')) {
                next_preceded_by_sentence_break = true;
                next_preceded_by_clause_break = true;
            }
            let _ = raw_norm_lower;
            continue;
        }

        let leading_punct: String = raw_chars[..lead_count].iter().collect();
        let trailing_punct: String = raw_chars[trail_start..].iter().collect();
        let clean_raw: String = raw_chars[lead_count..trail_start].iter().collect();
        let clean = normalize_ocr_text(&clean_raw);
        let clean_lower = clean.to_lowercase();

        let possessive_stem = if !non_possessive_s_contractions().contains(clean_lower.as_str()) {
            clean_lower
                .strip_suffix("'s")
                .filter(|stem| !stem.is_empty())
                .map(ToString::to_string)
        } else {
            None
        };

        let mut alpha_chars = clean.chars().filter(|c| c.is_alphabetic());
        let first_alpha = alpha_chars.next();
        let is_capitalized = first_alpha.is_some_and(|c| c.is_uppercase());
        let has_alpha = first_alpha.is_some();
        let is_all_caps = has_alpha
            && clean
                .chars()
                .filter(|c| c.is_alphabetic())
                .all(|c| c.is_uppercase())
            && clean.chars().filter(|c| c.is_alphabetic()).count() > 1;
        let has_digit = clean.chars().any(|c| c.is_ascii_digit());
        let has_hyphen = clean.contains('-');

        let tok_idx = tokens.len();
        tokens.push(TokenSpan {
            token_index: tok_idx,
            raw: raw.to_string(),
            clean,
            clean_lower,
            possessive_stem,
            char_start: start_char,
            char_end: end_char,
            clean_char_start: start_char + lead_count,
            clean_char_end: start_char + trail_start,
            leading_punct,
            trailing_punct: trailing_punct.clone(),
            preceded_by_comma: next_preceded_by_comma,
            preceded_by_clause_break: next_preceded_by_clause_break,
            preceded_by_sentence_break: next_preceded_by_sentence_break,
            is_capitalized,
            is_all_caps,
            has_digit,
            has_hyphen,
        });

        next_preceded_by_comma = trailing_punct.contains(',');
        next_preceded_by_clause_break = trailing_punct
            .chars()
            .any(|c| matches!(c, ',' | ';' | ':' | '.' | '!' | '?'));
        next_preceded_by_sentence_break =
            trailing_punct.chars().any(|c| matches!(c, '.' | '!' | '?'));
    }

    tokens
}

/// Finds the token index overlapping `[char_start, char_end)` (or nearest token if clicked on
/// adjacent punctuation/whitespace).
pub fn find_token_at_char_span(
    tokens: &[TokenSpan],
    clicked_char_span: [usize; 2],
) -> Option<usize> {
    if tokens.is_empty() {
        return None;
    }
    let [c_start, c_end] = clicked_char_span;
    let query_end = c_end.max(c_start + 1);

    // 1. Exact/core span overlap (`clean_char_start..clean_char_end`).
    if let Some(idx) = tokens
        .iter()
        .position(|t| t.clean_char_start < query_end && c_start < t.clean_char_end)
    {
        return Some(idx);
    }

    // 2. Raw span overlap (`char_start..char_end`, includes trailing/leading punctuation).
    if let Some(idx) = tokens
        .iter()
        .position(|t| t.char_start < query_end && c_start < t.char_end)
    {
        return Some(idx);
    }

    // 3. Nearest token midpoint if cursor landed in whitespace between words.
    let mid = (c_start + query_end) / 2;
    tokens
        .iter()
        .enumerate()
        .min_by_key(|(_, t)| {
            let t_mid = (t.clean_char_start + t.clean_char_end) / 2;
            t_mid.abs_diff(mid)
        })
        .map(|(idx, _)| idx)
}
