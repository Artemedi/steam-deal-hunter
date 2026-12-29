//! Shared collector helpers: anti-bot detection, price/currency parsing, and discount parsing.

use std::sync::OnceLock;

use regex::Regex;

/// Detect known anti-bot gates in an HTTP response without attempting to bypass them.
///
/// ```
/// use steam_deal_hunter::collectors::base::detect_antibot_challenge;
/// assert!(detect_antibot_challenge(Some(401), "<script src='/__qrator/qauth.js'></script>").is_some());
/// assert!(detect_antibot_challenge(Some(200), "<html><body>Normal catalog page</body></html>").is_none());
/// ```
pub fn detect_antibot_challenge(status_code: Option<u16>, html: &str) -> Option<String> {
    static MARKERS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let list = MARKERS.get_or_init(|| {
        vec![
            (
                Regex::new(r"(?i)/__qrator/qauth\.js").unwrap(),
                "Qrator anti-bot JS challenge (/__qrator/qauth.js)",
            ),
            (
                Regex::new(r"(?i)qrator").unwrap(),
                "Qrator anti-bot protection",
            ),
            (
                Regex::new(r"(?i)cf-turnstile|challenges\.cloudflare\.com").unwrap(),
                "Cloudflare Turnstile challenge",
            ),
            (
                Regex::new(r"(?i)<title>\s*Just a moment\.\.\.\s*</title>").unwrap(),
                "Cloudflare browser check",
            ),
            (
                Regex::new(r"(?i)ddos-guard").unwrap(),
                "DDoS-Guard anti-bot challenge",
            ),
            (
                Regex::new(r"(?i)smartcaptcha|yandex\.ru/captcha").unwrap(),
                "Yandex SmartCaptcha",
            ),
            (
                Regex::new(r"(?i)g-recaptcha|hcaptcha\.com").unwrap(),
                "CAPTCHA challenge",
            ),
        ]
    });
    let sample_end = html
        .char_indices()
        .nth(20_000)
        .map(|(i, _)| i)
        .unwrap_or(html.len());
    let sample = &html[..sample_end];

    for (re, label) in list {
        if re.is_match(sample) {
            if label.contains("CAPTCHA") && status_code == Some(200) && html.len() > 25_000 {
                continue;
            }
            if *label == "Qrator anti-bot protection"
                && status_code == Some(200)
                && html.len() > 25_000
            {
                continue;
            }
            return Some((*label).to_string());
        }
    }
    if matches!(status_code, Some(401 | 403)) && sample.len() < 8_000 {
        return Some(format!("HTTP {} access gate", status_code.unwrap()));
    }
    None
}

fn currency_patterns() -> &'static [(Regex, &'static str)] {
    static PATS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            (Regex::new(r"(?i)\bbyn\b|бел\.?\s*руб").unwrap(), "BYN"),
            (
                Regex::new(r"(?i)₽|(?:руб\.?|р\.(?:$|[^\p{L}\p{N}_])|\brur\b|\brub\b)").unwrap(),
                "RUB",
            ),
            (Regex::new(r"(?i)₸|(?:\bkzt\b|тг\.?|тенге)").unwrap(), "KZT"),
            (Regex::new(r"(?i)₴|(?:\buah\b|грн\.?)").unwrap(), "UAH"),
            (Regex::new(r"₺|\bTRY\b|(?i:лир\p{L}*)").unwrap(), "TRY"),
            (Regex::new(r"(?i)ARS\s*\$|\bars\b").unwrap(), "ARS"),
            (Regex::new(r"(?i)R\$|\bbrl\b").unwrap(), "BRL"),
            (Regex::new(r"(?i)HK\$|\bhkd\b").unwrap(), "HKD"),
            (Regex::new(r"(?i)NT\$|\btwd\b").unwrap(), "TWD"),
            (Regex::new(r"(?i)(?:CDN|CA)\$|\bcad\b").unwrap(), "CAD"),
            (Regex::new(r"(?i)AU?\$|\baud\b").unwrap(), "AUD"),
            (Regex::new(r"(?i)(?:Mex|MX)\$|\bmxn\b").unwrap(), "MXN"),
            (Regex::new(r"(?i)\bchf\b|\bsfr\.?|\bfr\.").unwrap(), "CHF"),
            (Regex::new(r"(?i)£|\bgbp\b").unwrap(), "GBP"),
            (Regex::new(r"(?i)zł|\bpln\b").unwrap(), "PLN"),
            (Regex::new(r"(?i)€|\beur\b").unwrap(), "EUR"),
            (Regex::new(r"(?i)\$|\busd\b").unwrap(), "USD"),
        ]
    })
}

fn parse_numeric_token(token: &str) -> Option<f64> {
    let mut t = token.trim().to_string();
    if t.is_empty() {
        return None;
    }
    if t.contains(',') && t.contains('.') {
        if t.rfind('.') > t.rfind(',') {
            t = t.replace(',', "");
        } else {
            t = t.replace('.', "").replace(',', ".");
        }
    } else if t.contains(',') {
        let parts: Vec<&str> = t.split(',').collect();
        if parts.len() > 2 || (parts.len() == 2 && parts[1].len() == 3) {
            t = parts.join("");
        } else {
            t = t.replace(',', ".");
        }
    } else if t.contains('.') {
        let parts: Vec<&str> = t.split('.').collect();
        if parts.len() > 2 || (parts.len() == 2 && parts[1].len() == 3) {
            t = parts.join("");
        }
    }
    let val = t.parse::<f64>().ok()?;
    (val > 0.0 && val.is_finite()).then_some(val)
}

/// Collapse single horizontal-space thousands separators (`"1 299р."` -> `"1299р."`)
/// without merging distinct numbers like `"1999 599 ₽"` or `"Cyberpunk 2077 999 ₽"`.
fn collapse_space_thousands(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut run_len = 0usize;
    let mut in_thousands = false;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            out.push(c);
            run_len += 1;
            let sep_ok =
                i + 1 < chars.len() && matches!(chars[i + 1], ' ' | '\u{00A0}' | '\u{202F}');
            let group_ok =
                (!in_thousands && (1..=3).contains(&run_len)) || (in_thousands && run_len == 3);
            if sep_ok
                && group_ok
                && i + 4 < chars.len()
                && chars[i + 2].is_ascii_digit()
                && chars[i + 3].is_ascii_digit()
                && chars[i + 4].is_ascii_digit()
                && (i + 5 == chars.len() || !chars[i + 5].is_ascii_digit())
            {
                in_thousands = true;
                run_len = 0;
                i += 2;
                continue;
            }
            i += 1;
        } else {
            run_len = 0;
            in_thousands = false;
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Extract numeric price and currency code from free-form storefront text.
///
/// ```
/// use steam_deal_hunter::collectors::base::parse_price_and_currency;
/// assert_eq!(parse_price_and_currency("1 299,50 руб.", "RUB"), (Some(1299.5), "RUB".to_string()));
/// assert_eq!(parse_price_and_currency("Скидка -30% · 14 900 ₸", "RUB"), (Some(14900.0), "KZT".to_string()));
/// assert_eq!(parse_price_and_currency("ARS$ 1,299.50", "RUB"), (Some(1299.5), "ARS".to_string()));
/// ```
pub fn parse_price_and_currency(text: &str, default_currency: &str) -> (Option<f64>, String) {
    static NUM_RE: OnceLock<Regex> = OnceLock::new();
    let num_re = NUM_RE.get_or_init(|| {
        Regex::new(r"\d{1,3}(?:[.,]\d{3})+(?:[.,]\d{1,2})?|\d+(?:[.,]\d{1,2})?").unwrap()
    });

    let def = default_currency.to_ascii_uppercase();
    if text.trim().is_empty() {
        return (None, def);
    }
    let normalized = text.replace(['\u{00a0}', '\u{202f}'], " ");
    let s = normalized.trim();
    let cleaned = collapse_space_thousands(s);

    let mut currency = def;
    let mut curr_spans: Vec<(usize, usize)> = Vec::new();
    for (pat, code) in currency_patterns() {
        let spans: Vec<(usize, usize)> = pat
            .find_iter(&cleaned)
            .filter(|m| {
                // Ensure text-based RU/KZ/UA tokens are bounded cleanly on the left.
                let prefix = &cleaned[..m.start()];
                let prev_ch = prefix.chars().next_back();
                let tok = m.as_str();
                let starts_symbol = matches!(
                    tok.chars().next(),
                    Some('₽' | '₸' | '₴' | '₺' | '£' | '€' | '$')
                );
                if starts_symbol || tok.starts_with("zł") {
                    true
                } else {
                    prev_ch.is_none_or(|c| !c.is_alphabetic())
                }
            })
            .map(|m| {
                let cs = cleaned[..m.start()].chars().count();
                let ce = cleaned[..m.end()].chars().count();
                (cs, ce)
            })
            .collect();
        if !spans.is_empty() {
            currency = (*code).to_string();
            curr_spans = spans;
            break;
        }
    }

    let mut near_vals = Vec::new();
    let mut any_vals = Vec::new();
    for m in num_re.find_iter(&cleaned) {
        // Ignore partial match directly adjacent to another ASCII digit.
        let prev_d = cleaned[..m.start()]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_digit());
        let next_d = cleaned[m.end()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit());
        if prev_d || next_d {
            continue;
        }
        let tail: String = cleaned[m.end()..].chars().take(3).collect();
        if tail.contains('%') {
            continue;
        }
        let Some(val) = parse_numeric_token(m.as_str()) else {
            continue;
        };
        let ms = cleaned[..m.start()].chars().count();
        let me = cleaned[..m.end()].chars().count();
        let near = curr_spans
            .iter()
            .any(|&(cs, ce)| (cs >= me && cs - me <= 5) || (ms >= ce && ms - ce <= 5));
        if near {
            near_vals.push(val);
        }
        any_vals.push(val);
    }

    if let Some(&v) = near_vals.first() {
        (Some(v), currency)
    } else {
        (any_vals.first().copied(), currency)
    }
}

/// Extract a negative discount percentage (e.g. `"-35%"` -> `Some(-35)`).
///
/// ```
/// assert_eq!(steam_deal_hunter::collectors::base::parse_discount("Скидка −35%"), Some(-35));
/// assert_eq!(steam_deal_hunter::collectors::base::parse_discount("Без скидки"), None);
/// ```
pub fn parse_discount(text: &str) -> Option<i32> {
    static DISC_RE: OnceLock<Regex> = OnceLock::new();
    let re = DISC_RE.get_or_init(|| Regex::new(r"[-−–]\s*(\d{1,3})\s*%").unwrap());
    let cap = re.captures(text)?;
    let pct: i32 = cap[1].parse().ok()?;
    (pct <= 100).then_some(-pct)
}
