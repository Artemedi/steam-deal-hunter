//! Lookaround-free text normalization, query canonicalization, and title cleanup.

use std::sync::OnceLock;

use regex::Regex;

/// Convert Roman numeral edition tokens (`ii`..`xx`) to Arabic digits.
pub fn map_roman(token: &str) -> &str {
    match token {
        "ii" => "2",
        "iii" => "3",
        "iv" => "4",
        "v" => "5",
        "vi" => "6",
        "vii" => "7",
        "viii" => "8",
        "ix" => "9",
        "x" => "10",
        "xi" => "11",
        "xii" => "12",
        "xiii" => "13",
        "xiv" => "14",
        "xv" => "15",
        "xvi" => "16",
        "xvii" => "17",
        "xviii" => "18",
        "xix" => "19",
        "xx" => "20",
        other => other,
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn strip_noise_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:^|[^\p{L}\p{N}_])(?:",
            r"steam|gift|key|cd[\s-]?key|pc|пк|гифт|ключ\p{L}*|подарок|подарком|",
            r"росси\p{L}*|рф|ру|снг|ru|cis|global|ww|row|казахстан\p{L}*|kz|",
            r"украин\p{L}*|ua|турци\p{L}*|tr|аргентин\p{L}*|ar|сша|us|usa|европ\p{L}*|eu|",
            r"только|only|для|for|кроме|без|excl(?:uding)?|активаци\p{L}*|регион\p{L}*|лицензи\p{L}*|",
            r"region\s*free|автодоставка|авто|auto|autodelivery|мгновенно|моментально|быстро|",
            r"бонус|bonus|экшен\p{L}*|приключени\p{L}*|стратеги\p{L}*|ролев\p{L}*|хоррор\p{L}*|шутер\p{L}*|",
            r"выбор\s+издания|выбор|select\s+edition|edition|издание|deluxe|ultimate|gold|royal|",
            r"complete|goty|game\s+of\s+the\s+year|definitive|super\s+citizen|standard|стандартное|",
            r"remake|remastered|4[\s-]?pack|все\s+страны|любой\s+регион|без\s+комиссии|официально|предзаказ",
            r")(?:$|[^\p{L}\p{N}_])"
        ))
        .expect("valid strip_noise_re")
    })
}

/// Normalize search punctuation/hyphens/quotes while preserving intra-word apostrophes and `++`.
///
/// ```
/// use steam_deal_hunter::matchers::normalize::canonicalize_search_query;
/// assert_eq!(
///     canonicalize_search_query("Against the Storm - Keepers of the Stone"),
///     canonicalize_search_query("Against the Storm Keepers of the Stone")
/// );
/// assert_eq!(canonicalize_search_query("Baldur’s Gate 3"), "Baldur's Gate 3");
/// assert_eq!(canonicalize_search_query("N++"), "N++");
/// ```
pub fn canonicalize_search_query(query: &str) -> String {
    let chars: Vec<char> = query.trim().chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(query.len());

    for i in 0..len {
        let c = chars[i];
        let prev_w = i > 0 && chars[i - 1].is_alphanumeric();
        let next_w = i + 1 < len && chars[i + 1].is_alphanumeric();

        if matches!(c, '’' | '‘' | '`') {
            if prev_w && next_w {
                out.push('\'');
            } else {
                out.push(' ');
            }
            continue;
        }
        if matches!(c, '®' | '™' | '©' | '«' | '»' | '“' | '”' | '„' | '"') {
            out.push(' ');
            continue;
        }
        if c == '\'' {
            if prev_w && next_w {
                out.push('\'');
            } else {
                out.push(' ');
            }
            continue;
        }
        if matches!(
            c,
            ':' | '-' | '—' | '–' | '―' | '/' | '|' | '•' | '·' | '\\' | '_'
        ) {
            out.push(' ');
            continue;
        }
        if c == '+' {
            let prev_plus = i > 0 && chars[i - 1] == '+';
            let next_plus = i + 1 < len && chars[i + 1] == '+';
            if prev_plus || next_plus {
                out.push('+');
            } else {
                out.push(' ');
            }
            continue;
        }
        out.push(c);
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normalize text for fuzzy comparison (lowercase, remove `"the"`, map Roman numerals).
///
/// ```
/// use steam_deal_hunter::matchers::normalize::normalize_text;
/// assert_eq!(normalize_text("The Witcher III: Wild Hunt"), "witcher 3 wild hunt");
/// ```
pub fn normalize_text(text: &str) -> String {
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    let len = lower.len();
    let mut out = String::with_capacity(text.len());
    for i in 0..len {
        let c = lower[i];
        let prev_w = i > 0 && is_word_char(lower[i - 1]);
        let next_w = i + 1 < len && is_word_char(lower[i + 1]);
        if matches!(c, '’' | '‘' | '`' | '\'') {
            if prev_w && next_w {
                continue;
            }
            out.push(' ');
            continue;
        }
        if matches!(
            c,
            '®' | '™'
                | '©'
                | '«'
                | '»'
                | '“'
                | '”'
                | '„'
                | '"'
                | ':'
                | '-'
                | '—'
                | '–'
                | '―'
                | '/'
                | '·'
                | '•'
                | '|'
                | '+'
                | '_'
                | '.'
                | ','
                | '!'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '\\'
        ) {
            out.push(' ');
            continue;
        }
        out.push(c);
    }
    out.split_whitespace()
        .filter(|t| *t != "the")
        .map(map_roman)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalize a game title for exact owned-library / wishlist matching.
///
/// ```
/// use steam_deal_hunter::matchers::normalize::normalize_game_title;
/// assert_eq!(normalize_game_title("The Witcher III: Wild Hunt®"), "witcher 3 wild hunt");
/// ```
pub fn normalize_game_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    for c in title.to_lowercase().chars() {
        if matches!(c, '®' | '™' | '©') {
            continue;
        }
        if matches!(
            c,
            ':' | '-'
                | '—'
                | '–'
                | '/'
                | '·'
                | '•'
                | '|'
                | '+'
                | '_'
                | '.'
                | ','
                | '!'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '"'
                | '\''
        ) {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.split_whitespace()
        .filter(|t| *t != "the")
        .map(map_roman)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Strip standalone `0%` tokens and storefront noise words to isolate the core game title.
pub fn core_title(text: &str) -> String {
    let norm = normalize_text(text);
    // Remove standalone "0%" tokens not preceded by a word char.
    let mut no_zero_pct = String::with_capacity(norm.len());
    let chars: Vec<char> = norm.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let prev_w = i > 0 && is_word_char(chars[i - 1]);
        if !prev_w && chars[i] == '0' && i + 1 < chars.len() && chars[i + 1] == '%' {
            no_zero_pct.push(' ');
            i += 2;
            continue;
        }
        no_zero_pct.push(chars[i]);
        i += 1;
    }

    // Apply strip_noise_re twice so adjacent noise words separated by one space are both stripped.
    let re = strip_noise_re();
    let mut cur = no_zero_pct;
    for _ in 0..3 {
        let next = re.replace_all(&cur, " ").into_owned();
        if next == cur {
            break;
        }
        cur = next;
    }
    // Strip "4 pack"
    let toks: Vec<&str> = cur.split_whitespace().collect();
    let mut filtered = Vec::with_capacity(toks.len());
    let mut idx = 0;
    while idx < toks.len() {
        if toks[idx] == "4" && idx + 1 < toks.len() && toks[idx + 1] == "pack" {
            idx += 2;
            continue;
        }
        filtered.push(toks[idx]);
        idx += 1;
    }
    filtered.join(" ")
}
