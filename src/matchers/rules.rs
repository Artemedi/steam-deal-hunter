//! Deterministic prefilter, region/platform classifiers, and account compatibility rules.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

use crate::matchers::normalize::{core_title, normalize_text};
use crate::matchers::soa_scorer::{fuzz_ratio, fuzz_token_set_ratio, fuzz_token_sort_ratio};
use crate::models::{Offer, OfferVerdict, SteamAccount};

/// Map user account region tokens to Steam Store `cc` country codes.
pub fn account_region_to_cc(region: &str) -> &'static str {
    match region.to_ascii_uppercase().as_str() {
        "RU" => "RU",
        "KZ" | "CIS" => "KZ",
        "UA" => "UA",
        "TR" => "TR",
        "AR" => "AR",
        "US" | "GLOBAL" | "UNKNOWN" => "US",
        "EU" => "DE",
        "CH" => "CH",
        _ => "RU",
    }
}

pub fn bonus_footer_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:(?:^|[\n.!?]\s*)\s*(?:бонус|подарок|gift\s*bonus|bonus)\s*[:!\-—]?\s*",
            r"(?:случайн\p{L}*|random|рандом\p{L}*)[^\n]*$",
            r"|(?:бонус|подарок|gift)\s+за\s+(?:положительн\p{L}*\s+)?отзыв[^\n]*$)"
        ))
        .unwrap()
    })
}

pub fn non_steam_title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)\b(?:gog(?:\.com)?|epic\s*games?|egs|rockstar(?:\s+social\s+club|\s+launcher)?|",
            r"ubisoft(?:\s+connect)?|uplay|ea\s*app|origin|battle\.?net|vk\s*play|",
            r"microsoft\s*store|xbox(?:\s+one|\s+series|\s+live)?|playstation|ps[345]|nintendo|switch|",
            r"app\s*store|appstore|iphone|ipad|ios)\b"
        ))
        .unwrap()
    })
}

pub fn non_steam_body_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:платформа|platform|активация(?:\s+ключа)?(?:\s+на\s+сайте)?|launcher|лаунчер|сервис)",
            r"(?:\s*\([^)\n]{1,30}\))?\s*[:\-—]?\s*(?:пк\s+|pc\s+)?",
            r"(?:gog(?:\.com)?|epic\s*games?|rockstar|social\s*club|",
            r"ubisoft|uplay|ea\s*app|origin|battle\.?net|vk\s*play|",
            r"лаунчер\s*ростелеком|ростелеком\s*лаунчер|игр[ыа]?\s*ростелеком\s*лаунчер|",
            r"microsoft\s*store|xbox|ps[45]|playstation|nintendo)"
        ))
        .unwrap()
    })
}

pub fn steam_positive_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(?:steam|стим)\b").unwrap())
}

pub fn hard_account_title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:офф?лайн(?:[\s-]*активаци|\b)|offline(?:[\s-]*activat|\b)|",
            r"общ\p{L}*\s+аккаунт|shared\s*account|",
            r"steam\s*(?:account|аккаунт)|аккаунт\s*steam|аккаунт\s+с\s+игрой|",
            r"(?:готов|личн|нов)\p{L}*\s+аккаунт|аккаунт\s*\+\s*почт|",
            r"семейн\p{L}*\s+доступ|family\s+sharing|полн\p{L}*\s+перепривязк|",
            r"аренда|rental|\brent\b|подписк\p{L}*|смена\s+региона|region\s+change|",
            r"пополнени[ея]\s+баланс|top[\s-]?up|рандомн?\p{L}*\s+ключ|случайн\p{L}*\s+игр|",
            r"steam\s*guard|",
            r"random\s+(?:key|game)|супер\s*кредиты|super\s*credits|\+\s*(?:игр[ыа]|games)\b)"
        ))
        .unwrap()
    })
}

fn standalone_account_title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(?:аккаунт\p{L}*|account)\b").unwrap())
}

fn safe_gift_to_account_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:(?:gift|гифт|подарок|подарком|отправка|доставка).{0,35}на\s+ваш\s+аккаунт|",
            r"на\s+ваш\s+аккаунт.{0,25}(?:gift|гифт|подарок))"
        ))
        .unwrap()
    })
}

pub fn account_body_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:логин\s*[:и/]\s*пароль|login\s*[:/&]\s*password|\bid\s*[-:/]\s*пароль|",
            r"общ\p{L}*\s+аккаунт|общ\p{L}*\s+учетн\p{L}*\s+запис|shared\s+(?:steam\s+)?account|",
            r"вход\s+в\s+офф?лайн|офф?лайн[\s-]*активаци|offline[\s-]*activat|",
            r"офф?лайн\s+режим|автономн\p{L}*\s+режим|offline\s+mode|",
            r"передача\s+аккаунта|я\s+зайду\s+на\s+ваш\s+аккаунт|",
            r"поставляется\s+как\s+(?:[«\x22']?steam[»\x22']?\s+)?аккаунт|",
            r"данные\s+(?:от\s+аккаунта|для\s+входа)|смена\s+почты|родная\s+почта|",
            r"вы\s+получаете\s+аккаунт|семейн\p{L}*\s+библиотек|family\s+sharing|",
            r"изменяем\s+регион|аренда\s+аккаунта|доступ\s+к\s+аккаунту|войти\s+в\s+(?:полученн\p{L}*\s+)?аккаунт|аккаунт\s+steam\s+с\s+игрой|steam\s*guard)"
        ))
        .unwrap()
    })
}

pub fn non_full_game_title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:\btwitch\s*drops?\b|\b(?:closed|open)\s+beta(?:\s+test)?\b|",
            r"\bbeta\s+(?:test|key|access)\b|\bplaytest\b|",
            r"\bбета[\s-]*тест\p{L}*\b|\bтестов\p{L}*\s+доступ\b)"
        ))
        .unwrap()
    })
}

pub fn other_locked_region_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:(?:только|only)\s+(?:для\s+)?(?:европ\p{L}*|eu\b|europe|europa|сша|us\b|usa|north\s+america|\bna\b|uk\b|latam|latin\s+america|asia|ази\p{L}*|china|кита\p{L}*|\bcn\b|аргентин\p{L}*|\bar\b|бразили\p{L}*|\bbr\b)",
            r"|\b(?:eu|europe|europa|us|usa|na|uk|latam|asia|cn|china|ar|argentina|br|brazil)[\s_-]+only\b",
            r"|\bonly[\s_-]+(?:eu|europe|europa|us|usa|na|uk|latam|asia|cn|china)\b)"
        ))
        .unwrap()
    })
}

pub fn dlc_only_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:\bdlc\b|\badd[\s-]?on\b|\bдополнени[ея]\b|\bсаундтрек\b|\bsoundtrack\b|\bost\b|\bartbook\b|",
            r"\bартбук\b|\bseason\s+pass\b|\bexpansion\s+pass\b|\bupgrade\s+pack\b|",
            r"\bdeluxe\s+upgrade\b|\bweapon\s+exclusive\s+upgrade\s+ticket\b|\bpremium\s+bundle\b|",
            r"\b(?:supporter|starter|skin|cosmetic|character|content|map)\s+pack\b|",
            r"\bkeepers\s+of\s+(?:the\s+)?stone\b|\bphantom\s+liberty\b|\bshadow\s+of\s+(?:the\s+)?erdtree\b|",
            r"\bseparate\s+ways\b|\bblood\s+and\s+wine\b|\bhearts\s+of\s+stone\b|",
            r"\bspace\s+age\b|\btreasures\s+of\s+(?:the\s+)?past\b|\biceborne\b|\bsunbreak\b|",
            r"\bbiotech\b|\bideology\b|\broyalty\b|\banomaly\b|\bdawntrail\b|\bvessel\s+of\s+hatred\b|",
            r"\bburning\s+shores\b|\bfrozen\s+wilds\b|\bashes\s+of\s+ariandel\b|\bringed\s+city\b|\bold\s+hunters\b)"
        ))
        .unwrap()
    })
}

pub fn strict_non_game_addon_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:\bсаундтрек\b|\bsoundtrack\b|\bost\b|\bartbook\b|\bартбук\b|",
            r"\bupgrade\s+pack\b|\bdeluxe\s+upgrade\b|\bdigital\s+deluxe\s+edition\s+dlc\b|",
            r"\bweapon\s+exclusive\s+upgrade\b)"
        ))
        .unwrap()
    })
}

pub fn expanded_edition_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:\b(?:ultimate|deluxe|goty|game\s+of\s+the\s+year|complete|royal|gold|",
            r"definitive|super\s+citizen|super\s+edition|collector'?s?|special\s+edition|",
            r"anniversary|legendary|premium|director'?s?\s+cut|enhanced|supporter|founder'?s?|",
            r"shadow\s+of\s+the\s+erdtree\s+edition|4[\s-]?pack)\b|\+\s*(?:\d+\s*)?dlc\b)"
        ))
        .unwrap()
    })
}

/// Return `true` only when the user's query explicitly targets a DLC, OST, or known expansion.
pub fn query_targets_dlc(query: &str) -> bool {
    dlc_only_re().is_match(query)
}

fn region_compatibility(account_region: &str) -> &'static [&'static str] {
    match account_region.to_ascii_uppercase().as_str() {
        "RU" => &["GLOBAL", "RU_CIS", "RU_ONLY"],
        "KZ" | "CIS" => &["GLOBAL", "RU_CIS", "CIS_NO_RU", "KZ_ONLY"],
        "UA" => &["GLOBAL", "RU_CIS", "CIS_NO_RU", "UA_ONLY"],
        "TR" => &["GLOBAL", "TR_ONLY"],
        "UNKNOWN" => &["GLOBAL"],
        "GLOBAL" => &[
            "GLOBAL",
            "RU_CIS",
            "RU_ONLY",
            "CIS_NO_RU",
            "KZ_ONLY",
            "UA_ONLY",
            "TR_ONLY",
            "OTHER",
        ],
        _ => &["GLOBAL"],
    }
}

/// Expand mixed account-region and offer-region tokens for `custom_regions` filtering.
pub fn expand_custom_regions(regions: &[String]) -> HashSet<String> {
    let mut out = HashSet::new();
    for r in regions {
        let tok = r.trim().to_ascii_uppercase();
        if tok.is_empty() {
            continue;
        }
        out.insert(tok.clone());
        if matches!(
            tok.as_str(),
            "RU" | "KZ" | "UA" | "CIS" | "TR" | "AR" | "US" | "EU" | "CH" | "GLOBAL" | "UNKNOWN"
        ) {
            for &tag in region_compatibility(&tok) {
                out.insert(tag.to_string());
            }
        }
    }
    out
}

/// Check if an `offer_region` tag activates on an account in `account_region`.
pub fn is_region_compatible(account_region: &str, offer_region: &str) -> bool {
    region_compatibility(account_region).contains(&offer_region)
}

/// Check full offer compatibility against a Steam account.
pub fn is_offer_compatible_with_account(
    account: &SteamAccount,
    verdict: &OfferVerdict,
    allow_dlc: bool,
    offer: Option<&Offer>,
) -> bool {
    if !verdict.is_valid_steam_game {
        return false;
    }
    let tier_ok = if allow_dlc {
        matches!(
            verdict.edition_tier.as_str(),
            "standard" | "expanded" | "dlc"
        )
    } else {
        matches!(verdict.edition_tier.as_str(), "standard" | "expanded")
    };
    if !tier_ok {
        return false;
    }
    if let Some(off) = offer {
        if off.source == "steam_official" {
            if account.region.eq_ignore_ascii_case("UNKNOWN") {
                return false;
            }
            if account.region.eq_ignore_ascii_case("GLOBAL") {
                return true;
            }
            if let Some(st_reg) = off
                .raw_meta
                .get("steam_official_region")
                .and_then(|v| v.as_str())
            {
                return st_reg.eq_ignore_ascii_case(account_region_to_cc(&account.region));
            }
            return is_region_compatible(&account.region, &verdict.region_tag);
        }
    }
    if verdict.delivery_type == "gift" && !account.allow_gifts {
        return false;
    }
    if verdict.delivery_type == "key" && !account.allow_keys {
        return false;
    }
    if matches!(
        verdict.delivery_type.as_str(),
        "account_offline" | "service"
    ) {
        return false;
    }
    is_region_compatible(&account.region, &verdict.region_tag)
}

/// Return names of all accounts compatible with `verdict`.
pub fn find_matching_accounts(
    accounts: &[SteamAccount],
    verdict: &OfferVerdict,
    allow_dlc: bool,
    offer: Option<&Offer>,
) -> Vec<String> {
    accounts
        .iter()
        .filter(|a| is_offer_compatible_with_account(a, verdict, allow_dlc, offer))
        .map(|a| a.name.clone())
        .collect()
}

/// Detect sequel or spin-off number mismatches (e.g. `"Doom + 2 DLC"` is NOT `"Doom 2"`).
pub fn has_sequel_mismatch(query: &str, title: &str) -> bool {
    static BUNDLE_PLUS_RE: OnceLock<Regex> = OnceLock::new();
    static BUNDLE_PAREN_RE: OnceLock<Regex> = OnceLock::new();
    static NOISE_NUM_RE: OnceLock<Regex> = OnceLock::new();
    static FOUR_PACK_RE: OnceLock<Regex> = OnceLock::new();
    static SEQ_NUM_RE: OnceLock<Regex> = OnceLock::new();

    let bp =
        BUNDLE_PLUS_RE.get_or_init(|| Regex::new(r"(?i)(?:\+|плюс|plus)\s*\d+\s*dlc\b").unwrap());
    let bpar = BUNDLE_PAREN_RE.get_or_init(|| {
        Regex::new(r"(?i)\(\s*\d+\s*(?:dlc|шт|ключ\p{L}*|игр\p{L}*)\s*\)").unwrap()
    });
    let noise_num =
        NOISE_NUM_RE.get_or_init(|| Regex::new(r"\b(?:24\s*7|100|202\d|1000|500|0)\b").unwrap());
    let four_pack = FOUR_PACK_RE.get_or_init(|| Regex::new(r"\b4\s*pack\b").unwrap());
    let seq_num = SEQ_NUM_RE.get_or_init(|| Regex::new(r"\b([1-9]|1\d)\b").unwrap());

    let bp_clean = bp.replace_all(title, " ");
    let cleaned = bpar.replace_all(&bp_clean, " ");
    let qn = normalize_text(query);
    let tn = normalize_text(&cleaned);

    for sp in ["silksong", "nightreign"] {
        if tn.contains(sp) && !qn.contains(sp) {
            return true;
        }
    }

    let q_tokens: Vec<&str> = qn.split_whitespace().collect();
    let t_tokens: Vec<&str> = tn.split_whitespace().collect();
    let q_nums: HashSet<&str> = q_tokens
        .iter()
        .copied()
        .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
        .collect();

    if !q_nums.is_empty() {
        for num in &q_nums {
            if !t_tokens.contains(num) {
                return true;
            }
        }
    }

    let noise_clean = noise_num.replace_all(&tn, " ");
    let t_clean = four_pack.replace_all(&noise_clean, "pack");
    let t_clean_toks: Vec<&str> = t_clean.split_whitespace().collect();

    // Reject when query has a numbered sequel (e.g. "guild wars 3") and title carries
    // a different sequel immediately after the same prefix (e.g. "guild wars 2 - 3 rewards").
    for (k, &qtok) in q_tokens.iter().enumerate() {
        if k == 0 || qtok.is_empty() || !qtok.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let prefix = &q_tokens[..k];
        let exact_slice = &q_tokens[..=k];
        let has_exact_seq = t_clean_toks
            .windows(exact_slice.len())
            .any(|w| w == exact_slice);
        if !has_exact_seq && t_clean_toks.len() > prefix.len() {
            for i in 0..=(t_clean_toks.len() - prefix.len() - 1) {
                if t_clean_toks[i..i + prefix.len()] == *prefix {
                    let next_tok = t_clean_toks[i + prefix.len()];
                    if next_tok != qtok {
                        if let Ok(n) = next_tok.parse::<u32>() {
                            if (1..=20).contains(&n) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
    }

    if !q_tokens.is_empty() && t_clean_toks.len() > q_tokens.len() {
        for i in 0..=(t_clean_toks.len() - q_tokens.len() - 1) {
            if t_clean_toks[i..i + q_tokens.len()] == q_tokens[..] {
                let next_tok = t_clean_toks[i + q_tokens.len()];
                if let Ok(n) = next_tok.parse::<u32>() {
                    if (2..=19).contains(&n) {
                        return true;
                    }
                }
            }
        }
    }

    if q_nums.is_empty() {
        if let Some(&q_last) = q_tokens.last() {
            for w in t_clean_toks.windows(2) {
                if w[0] == q_last && matches!(w[1], "2" | "3" | "4" | "5" | "6" | "7") {
                    return true;
                }
            }
        }
    }
    let _ = seq_num;
    false
}

const PREFIX_MARKETING_LATIN: &[&str] = &[
    "buy",
    "new",
    "hot",
    "top",
    "sale",
    "promo",
    "vip",
    "pro",
    "best",
    "cheap",
    "official",
    "original",
    "instant",
    "fast",
    "auto",
    "autodelivery",
    "delivery",
    "eu",
    "ru",
    "us",
    "uk",
    "kz",
    "ua",
    "tr",
    "cis",
    "sng",
    "ww",
    "row",
    "global",
    "world",
    "worldwide",
    "steam",
    "pc",
    "key",
    "keys",
    "gift",
    "gifts",
    "cd",
    "win",
    "windows",
    "mac",
    "linux",
    "directors",
    "director",
    "cut",
    "anniversary",
    "enhanced",
    "legendary",
    "premium",
    "special",
    "collector",
    "collectors",
    "supporter",
    "founders",
    "founder",
    "definitive",
    "complete",
    "ultimate",
    "deluxe",
    "gold",
    "royal",
    "goty",
    "standard",
    "bundle",
    "collection",
    "trilogy",
    "anthology",
    "franchise",
    "pack",
    "remake",
    "remastered",
    "digital",
    "online",
    "preorder",
    "bonus",
    "cashback",
    "free",
    "select",
    "choose",
    "region",
    "regions",
    "all",
    "countries",
    "russia",
    "russian",
    "ukraine",
    "kazakhstan",
    "turkey",
    "europe",
    "europa",
    "asia",
    "latam",
    "edition",
    "dlc",
];

fn is_ascii_alpha(s: &str) -> bool {
    !s.is_empty() && s.is_ascii() && s.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_plural_pair(a: &str, b: &str) -> bool {
    if a.len() < 4 || b.len() < 4 || a == b || !is_ascii_alpha(a) || !is_ascii_alpha(b) {
        return false;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if long.len() == short.len() + 1 && long.starts_with(short) && long.ends_with('s') {
        return true;
    }
    if long.len() == short.len() + 2 && long.starts_with(short) && long.ends_with("es") {
        return true;
    }
    if short.ends_with('y')
        && long.len() == short.len() + 2
        && long.ends_with("ies")
        && long[..long.len() - 3] == short[..short.len() - 1]
    {
        return true;
    }
    false
}

/// Detect singular/plural mismatches (`"Serial Cleaners"` vs `"Serial Cleaner"`,
/// `"Star Field"` vs `"Starfields"`) and foreign Latin title wrappers (`"Metro Exodus"` for `"EXODUS"`).
pub fn has_title_mismatch(query: &str, title: &str) -> Option<&'static str> {
    static POSS_RE: OnceLock<Regex> = OnceLock::new();
    let poss_re = POSS_RE.get_or_init(|| Regex::new(r"[A-Za-z]+[’‘`']s\b").unwrap());

    let qc = core_title(query);
    let tc = core_title(title);
    if qc.is_empty() || tc.is_empty() {
        return None;
    }
    let q_tokens: Vec<&str> = qc.split_whitespace().collect();
    let t_tokens: Vec<&str> = tc.split_whitespace().collect();
    let t_set: HashSet<&str> = t_tokens.iter().copied().collect();

    let possessive_norms: HashSet<String> = poss_re
        .find_iter(query)
        .map(|m| {
            let s = m.as_str().to_ascii_lowercase();
            let base = s
                .strip_suffix('s')
                .unwrap_or(&s)
                .trim_end_matches(['’', '‘', '`', '\'']);
            format!("{base}s")
        })
        .collect();

    for &qt in &q_tokens {
        if qt.len() < 4 || !is_ascii_alpha(qt) {
            continue;
        }
        if possessive_norms.contains(qt) || t_set.contains(qt) {
            continue;
        }
        if t_tokens.iter().any(|&tt| is_plural_pair(qt, tt)) {
            return Some("prefilter:plural_mismatch");
        }
    }

    // Compound-word plural check: "Star Field" <-> "Starfields", "Starfield" <-> "Star Fields"
    if q_tokens.len() >= 2
        && q_tokens.iter().all(|t| is_ascii_alpha(t))
        && !q_tokens.iter().all(|t| t_set.contains(t))
    {
        let q_compact = q_tokens.join("");
        if t_tokens.iter().any(|&tt| is_plural_pair(&q_compact, tt)) {
            return Some("prefilter:plural_mismatch");
        }
    }
    if q_tokens.len() == 1 {
        let qt = q_tokens[0];
        if qt.len() >= 5
            && is_ascii_alpha(qt)
            && !possessive_norms.contains(qt)
            && !t_set.contains(qt)
        {
            for win in t_tokens.windows(2) {
                if is_ascii_alpha(win[0]) && is_ascii_alpha(win[1]) {
                    let pair = format!("{}{}", win[0], win[1]);
                    if is_plural_pair(qt, &pair) {
                        return Some("prefilter:plural_mismatch");
                    }
                }
            }
        }
    }

    if q_tokens.iter().any(|t| is_ascii_alpha(t)) {
        if let Some(first_idx) = t_tokens.iter().position(|&t| t == q_tokens[0]) {
            let has_prefix = t_tokens[..first_idx].iter().any(|&tok| {
                tok.len() >= 3 && is_ascii_alpha(tok) && !PREFIX_MARKETING_LATIN.contains(&tok)
            });
            if has_prefix {
                return Some("prefilter:different_game_title");
            }
            if q_tokens.len() >= 2 {
                if let Some(&last_q) = q_tokens.last() {
                    if let Some(rel_last) =
                        t_tokens[first_idx + 1..].iter().position(|&t| t == last_q)
                    {
                        let last_idx = first_idx + 1 + rel_last;
                        let has_interleaved =
                            t_tokens[first_idx + 1..last_idx].iter().any(|&tok| {
                                tok.len() >= 3
                                    && is_ascii_alpha(tok)
                                    && tok != "and"
                                    && !q_tokens.contains(&tok)
                                    && !PREFIX_MARKETING_LATIN.contains(&tok)
                            });
                        if has_interleaved {
                            return Some("prefilter:different_game_title");
                        }
                    }
                }
            }
            if q_tokens.len() == 1 {
                let qt = q_tokens[0];
                let extra = t_tokens
                    .iter()
                    .filter(|&&tok| {
                        tok != qt
                            && tok.len() >= 3
                            && is_ascii_alpha(tok)
                            && !PREFIX_MARKETING_LATIN.contains(&tok)
                    })
                    .count();
                let min_extra = if qt.len() >= 4 && is_ascii_alpha(qt) {
                    1
                } else {
                    2
                };
                if extra >= min_extra {
                    return Some("prefilter:different_game_title");
                }
            }
        }
    }
    None
}

fn reject_verdict(
    offer_id: &str,
    stage: &str,
    delivery: &str,
    tier: &str,
    reason: String,
) -> OfferVerdict {
    OfferVerdict {
        offer_id: offer_id.to_string(),
        is_valid_steam_game: false,
        is_compatible_with_account: false,
        edition_tier: tier.to_string(),
        delivery_type: delivery.to_string(),
        region_tag: "OTHER".to_string(),
        filter_stage: stage.to_string(),
        reason,
        matched_accounts: Vec::new(),
    }
}

/// Conservative universal prefilter applied before sending offers to the LLM.
pub fn hard_prefilter_offer(query: &str, offer: &Offer) -> Option<OfferVerdict> {
    if offer.source == "steam_official" {
        return None;
    }
    if offer.url.is_empty() {
        return Some(reject_verdict(
            &offer.offer_id,
            "prefilter",
            "other",
            "other",
            "prefilter:invalid_url".into(),
        ));
    }
    let title = &offer.title;
    if has_sequel_mismatch(query, title) {
        return Some(reject_verdict(
            &offer.offer_id,
            "prefilter",
            "other",
            "other",
            "prefilter:sequel_or_spinoff".into(),
        ));
    }
    if let Some(reason) = has_title_mismatch(query, title) {
        return Some(reject_verdict(
            &offer.offer_id,
            "prefilter",
            "other",
            "other",
            reason.into(),
        ));
    }
    if let Some(hint) = offer
        .raw_meta
        .get("slug_platform_hint")
        .and_then(|v| v.as_str())
    {
        if !hint.is_empty() && !hint.eq_ignore_ascii_case("steam") {
            return Some(reject_verdict(
                &offer.offer_id,
                "prefilter",
                "other",
                "other",
                format!("prefilter:platform_{hint}"),
            ));
        }
    }
    if let Some(m) = non_steam_title_re().find(title) {
        if !steam_positive_re().is_match(title) {
            return Some(reject_verdict(
                &offer.offer_id,
                "prefilter",
                "other",
                "other",
                format!("prefilter:non_steam_{}", m.as_str()),
            ));
        }
    }
    if !non_full_game_title_re().is_match(query) && non_full_game_title_re().is_match(title) {
        return Some(reject_verdict(
            &offer.offer_id,
            "prefilter",
            "other",
            "other",
            "prefilter:beta_or_twitch_drop".into(),
        ));
    }
    if hard_account_title_re().is_match(title)
        || (standalone_account_title_re().is_match(title)
            && !safe_gift_to_account_re().is_match(title))
    {
        return Some(reject_verdict(
            &offer.offer_id,
            "prefilter",
            "account_offline",
            "other",
            "prefilter:account_rental_or_service".into(),
        ));
    }
    if offer.price_rub.is_none_or(|p| p <= 0.0) {
        return Some(reject_verdict(
            &offer.offer_id,
            "prefilter",
            "other",
            "other",
            "prefilter:missing_price".into(),
        ));
    }
    None
}

/// Detect region activation tag from title, sanitized description, and URL slug.
pub fn detect_region_tag_deterministic(title: &str, clean_desc: &str, slug: &str) -> &'static str {
    static RE_RU_ONLY_CIS: OnceLock<Regex> = OnceLock::new();
    static RE_KZ: OnceLock<Regex> = OnceLock::new();
    static RE_UA: OnceLock<Regex> = OnceLock::new();
    static RE_TR: OnceLock<Regex> = OnceLock::new();
    static RE_RU_OPT: OnceLock<Regex> = OnceLock::new();
    static RE_RU_EXCL: OnceLock<Regex> = OnceLock::new();
    static RE_GLOBAL: OnceLock<Regex> = OnceLock::new();
    static RE_RU_ONLY: OnceLock<Regex> = OnceLock::new();
    static RE_RU_CIS: OnceLock<Regex> = OnceLock::new();
    static RE_RU_NEG_WORD: OnceLock<Regex> = OnceLock::new();
    static RE_URL_OR_RU_DOMAIN: OnceLock<Regex> = OnceLock::new();

    let text_lc = format!("{title}\n{clean_desc}").to_lowercase();
    let slug_lc = slug.to_lowercase();
    let blob = format!("{text_lc}\n{slug_lc}");
    let url_dom_re = RE_URL_OR_RU_DOMAIN
        .get_or_init(|| Regex::new(r"https?://\S+|\b[a-z0-9][a-z0-9.-]*\.ru\b").unwrap());
    let text_no_domains = url_dom_re.replace_all(&text_lc, " ");
    let re_ru_only_cis = RE_RU_ONLY_CIS.get_or_init(|| {
        Regex::new(r"(?s)не\s+отправля\p{L}*\s+в\s+стран\p{L}*\s+снг.*кроме\s+росси").unwrap()
    });
    let re_kz = RE_KZ.get_or_init(|| {
        Regex::new(r"(?:только|only)\s+(?:для\s+)?(?:казахстан\p{L}*|kz\b)|\bkz\s+only\b").unwrap()
    });
    let re_ua = RE_UA.get_or_init(|| {
        Regex::new(r"(?:только|only)\s+(?:для\s+)?(?:украин\p{L}*|ua\b)|\bua\s+only\b").unwrap()
    });
    let re_tr = RE_TR.get_or_init(|| {
        Regex::new(r"(?:только|only)\s+(?:для\s+)?(?:турци\p{L}*|tr\b)|\btr\s+only\b").unwrap()
    });
    let re_ru_opt = RE_RU_OPT.get_or_init(|| {
        Regex::new(r"(?:^|[\s;])1[.)]\s*(?:[^\n.;]{0,25})?\(?\s*(?:россия|рф)\b").unwrap()
    });
    let re_ru_neg_word = RE_RU_NEG_WORD.get_or_init(|| {
        Regex::new(r"кроме|без\b|не\s+для|недоступн|не\s+отправл|excl|not\s+for").unwrap()
    });
    let re_ru_excl = RE_RU_EXCL.get_or_init(|| Regex::new(
        r"кроме\s+(?:рф|ру|россии|ru|russia)|без\s+(?:рф|россии)|krome[-_]rf|bez[-_]rf|не\s+для\s+рф|не\s+отправляется\s+на\s+росси|недоступн\p{L}*\s+.*росси|excl(?:uding|\.)?\s*(?:ru|russia|рф)",
    ).unwrap());
    let re_global = RE_GLOBAL.get_or_init(|| Regex::new(r"global|worldwide|\bww\b|\brow\b|region\s*free|все\s+страны|ру\s*\+\s*мир|ru\s*/\s*мир|мир\s+авто").unwrap());
    let re_ru_only = RE_RU_ONLY.get_or_init(|| {
        Regex::new(r"только\s+для\s+росси|для\s+россии|steam\s+gift\s+россия").unwrap()
    });
    let re_ru_cis = RE_RU_CIS
        .get_or_init(|| Regex::new(r"\bрф\b|\bросси[яию]\b|\bru\b|\bснг\b|\bcis\b").unwrap());

    let has_ru_opt = re_ru_opt
        .find_iter(&text_no_domains)
        .any(|m| !re_ru_neg_word.is_match(m.as_str()));

    if re_ru_only_cis.is_match(&blob) {
        return "RU_ONLY";
    }
    if re_kz.is_match(&blob) {
        return "KZ_ONLY";
    }
    if re_ua.is_match(&blob) {
        return "UA_ONLY";
    }
    if re_tr.is_match(&blob) {
        return "TR_ONLY";
    }
    if re_ru_excl.is_match(&blob) && !has_ru_opt {
        return "CIS_NO_RU";
    }
    if other_locked_region_re().is_match(&blob)
        && !re_ru_only.is_match(&text_no_domains)
        && !re_ru_cis.is_match(&text_no_domains)
        && !has_ru_opt
    {
        return "OTHER";
    }
    if re_global.is_match(&blob) {
        return "GLOBAL";
    }
    if re_ru_only.is_match(&text_no_domains) {
        return "RU_ONLY";
    }
    if re_ru_cis.is_match(&text_no_domains) {
        return "RU_CIS";
    }
    "GLOBAL"
}

const TAIL_ALLOWLIST: &[&str] = &[
    "buy",
    "new",
    "hot",
    "top",
    "sale",
    "promo",
    "vip",
    "pro",
    "best",
    "cheap",
    "official",
    "original",
    "instant",
    "fast",
    "auto",
    "autodelivery",
    "delivery",
    "online",
    "digital",
    "directors",
    "cut",
    "anniversary",
    "enhanced",
    "legendary",
    "premium",
    "special",
    "collectors",
    "collector",
    "bundle",
    "collection",
    "trilogy",
    "anthology",
    "franchise",
    "super",
    "citizen",
    "royal",
    "preorder",
    "bonus",
    "free",
    "worldwide",
    "global",
    "russia",
    "cis",
    "europe",
    "turkey",
    "ukraine",
    "kazakhstan",
    "and",
    "the",
    "for",
    "with",
    "from",
    "into",
    "deluxe",
    "ultimate",
    "gold",
    "royal",
    "complete",
    "goty",
    "definitive",
    "standard",
    "remake",
    "remastered",
    "edition",
    "game",
    "year",
    "supporter",
    "founders",
    "founder",
    "cashback",
    "sng",
    "world",
    "select",
    "choose",
    "region",
    "regions",
    "all",
    "countries",
    "russian",
    "europa",
    "cd",
    "keys",
    "gifts",
    "windows",
    "linux",
    "mac",
];

fn trim_alnum_tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Detect unrequested DLC/item packs (`... Pack`) or unrequested multi-word ASCII subtitles
/// (emoji/variation-selector resilient) when searching for a base game.
pub fn is_unrequested_dlc_pack_or_subtitle(query: &str, title: &str) -> Option<&'static str> {
    // Universal "... Pack" rule: reject DLC/item packs when user did not search for "pack",
    // preserving multi-copy packs (2-Pack..6-Pack) and collection/bundle packs.
    static PACK_WORD_RE: OnceLock<Regex> = OnceLock::new();
    static ALLOWED_PACK_RE: OnceLock<Regex> = OnceLock::new();
    let pack_re = PACK_WORD_RE.get_or_init(|| Regex::new(r"(?i)\bpack\b").unwrap());
    let allowed_pack_re = ALLOWED_PACK_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\b[2-6][\s-]?pack\b|\b(?:complete|ultimate|collection|trilogy|anthology|franchise|bundle|mega|super|dual)\s+pack\b)",
        )
        .unwrap()
    });
    if !pack_re.is_match(query) && pack_re.is_match(title) && !allowed_pack_re.is_match(title) {
        return Some("standalone_dlc_pack");
    }

    // Universal unrequested-subtitle rule for multi-word ASCII games:
    // tokenize after stripping leading/trailing non-alphanumeric chars (emojis, variation selectors)
    // and check for >= 2 unknown ASCII words immediately after the full core query sequence,
    // OR >= 1 unknown ASCII word (>=4 chars) after an explicit subtitle separator (`:` or ` - `).
    let q_toks = trim_alnum_tokens(&core_title(query));
    let is_elden_erdtree = query.to_ascii_lowercase().contains("elden ring")
        && title
            .to_ascii_lowercase()
            .contains("shadow of the erdtree edition");
    if q_toks.len() >= 2 && q_toks.iter().any(|t| is_ascii_alpha(t)) && !is_elden_erdtree {
        let t_toks = trim_alnum_tokens(&core_title(title));
        if let Some(pos) = t_toks
            .windows(q_toks.len())
            .position(|w| w == q_toks.as_slice())
        {
            let tail = &t_toks[pos + q_toks.len()..];
            let extra_latin_tail = tail
                .iter()
                .filter(|w| {
                    w.len() >= 3 && is_ascii_alpha(w) && !TAIL_ALLOWLIST.contains(&w.as_str())
                })
                .count();
            if extra_latin_tail >= 2 {
                return Some("unrequested_subtitle_or_dlc");
            }
            // Explicit subtitle separator check (e.g. "Willow Guard: Frostreign",
            // "Heroes of Science and Fiction - Beastmasters").
            let has_explicit_sep_after_query = {
                static SEP_RE: OnceLock<Regex> = OnceLock::new();
                let sep_re = SEP_RE.get_or_init(|| Regex::new(r"(?::|\s+[-–—]\s+)").unwrap());
                let tl = title.to_lowercase();
                if let Some(last_q) = q_toks.last() {
                    if let Some(idx) = tl.find(last_q.as_str()) {
                        let after = &tl[idx + last_q.len()..];
                        let after_trimmed = after.trim_start_matches(|c: char| {
                            !c.is_alphanumeric() && c != ':' && c != '-' && c != '–' && c != '—'
                        });
                        let after_prefix: String = after.chars().take(5).collect();
                        after_trimmed.starts_with(':')
                            || after_trimmed.starts_with('-')
                            || after_trimmed.starts_with('–')
                            || after_trimmed.starts_with('—')
                            || (after.starts_with(' ') && sep_re.is_match(&after_prefix))
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if has_explicit_sep_after_query {
                let extra_sep_word = tail.iter().any(|w| {
                    w.len() >= 4
                        && is_ascii_alpha(w)
                        && !TAIL_ALLOWLIST.contains(&w.as_str())
                        && !PREFIX_MARKETING_LATIN.contains(&w.as_str())
                });
                if extra_sep_word {
                    return Some("unrequested_subtitle_or_dlc");
                }
            }
        }
    }
    None
}

/// Evaluate an offer deterministically without calling an LLM.
pub fn evaluate_offer_deterministic(
    query: &str,
    offer: &Offer,
    allow_dlc: Option<bool>,
) -> OfferVerdict {
    if let Some(pre) = hard_prefilter_offer(query, offer) {
        return pre;
    }
    let title = &offer.title;
    let clean_desc = bonus_footer_re()
        .replace(offer.description.as_str(), "")
        .trim()
        .to_string();
    let slug = offer
        .raw_meta
        .get("href")
        .or_else(|| offer.raw_meta.get("slug"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if let Some(m) = non_steam_body_line_re().find(&clean_desc) {
        if !steam_positive_re().is_match(title) {
            let snip: String = m.as_str().chars().take(30).collect();
            return reject_verdict(
                &offer.offer_id,
                "deterministic",
                "other",
                "other",
                format!("wrong_platform:{snip}"),
            );
        }
    }
    if account_body_re().is_match(&offer.description) || account_body_re().is_match(&clean_desc) {
        return reject_verdict(
            &offer.offer_id,
            "deterministic",
            "account_offline",
            "other",
            "body_account_or_region_swap".into(),
        );
    }
    let is_dlc_target = allow_dlc.unwrap_or_else(|| query_targets_dlc(query));

    let qc = core_title(query);
    let tc = core_title(title);
    let tc_cmp = if is_dlc_target {
        static DLC_STRIP_RE: OnceLock<Regex> = OnceLock::new();
        DLC_STRIP_RE
            .get_or_init(|| Regex::new(r"(?i)\b(?:dlc|дополнени[ея]|addon)\b").unwrap())
            .replace_all(&tc, " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        tc
    };

    let tsr = if !qc.is_empty() && !tc_cmp.is_empty() {
        fuzz_token_set_ratio(&qc, &tc_cmp)
    } else {
        0.0
    };
    let ratio = if !qc.is_empty() && !tc_cmp.is_empty() {
        fuzz_ratio(&qc, &tc_cmp)
    } else {
        0.0
    };
    if tsr < 75.0 && ratio < 72.0 {
        return reject_verdict(
            &offer.offer_id,
            "deterministic",
            "other",
            "other",
            format!("low_similarity:{:.0}", tsr.max(ratio)),
        );
    }
    if qc.split_whitespace().count() == 1 {
        let q_len = qc.chars().count();
        let q_latin = qc.chars().all(|c| c.is_ascii_alphanumeric());
        let q_cyr = qc
            .chars()
            .all(|c| ('\u{0400}'..='\u{04FF}').contains(&c) || c.is_ascii_digit());
        let tc_has_latin = tc_cmp.chars().any(|c| c.is_ascii_alphabetic());
        let tc_has_cyr = tc_cmp
            .chars()
            .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
        let same_script = (q_latin && tc_has_latin) || (q_cyr && tc_has_cyr);
        let exact_tok = tc_cmp.split_whitespace().any(|t| t == qc);
        if (same_script && q_len >= 4 && !exact_tok) || fuzz_token_sort_ratio(&qc, &tc_cmp) < 72.0 {
            return reject_verdict(
                &offer.offer_id,
                "deterministic",
                "other",
                "other",
                "different_game_title".into(),
            );
        }
    }
    let q_sig: Vec<&str> = qc
        .split_whitespace()
        .filter(|t| {
            let is_num = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
            is_num
                || (t.chars().count() >= 2
                    && !matches!(
                        *t,
                        "of" | "in"
                            | "on"
                            | "at"
                            | "to"
                            | "by"
                            | "or"
                            | "is"
                            | "an"
                            | "as"
                            | "and"
                            | "for"
                            | "with"
                            | "from"
                            | "into"
                            | "edition"
                            | "dlc"
                            | "на"
                            | "из"
                            | "за"
                            | "от"
                            | "по"
                            | "во"
                    ))
        })
        .collect();
    if !q_sig.is_empty() {
        let tc_toks: Vec<&str> = tc_cmp.split_whitespace().collect();
        let matched = q_sig
            .iter()
            .filter(|qt| {
                let qlen = qt.chars().count();
                let is_num = !qt.is_empty() && qt.bytes().all(|b| b.is_ascii_digit());
                tc_toks.iter().any(|tt| {
                    if *tt == **qt {
                        true
                    } else if is_num || qlen <= 4 {
                        false
                    } else {
                        fuzz_ratio(qt, tt) >= 86.0
                    }
                })
            })
            .count();
        let ok = if q_sig.len() <= 4 {
            matched == q_sig.len()
        } else {
            (matched as f64 / q_sig.len() as f64) >= 0.80
        };
        if !ok {
            return reject_verdict(
                &offer.offer_id,
                "deterministic",
                "other",
                "other",
                "missing_query_subtitle".into(),
            );
        }
    }
    if strict_non_game_addon_re().is_match(title) && !strict_non_game_addon_re().is_match(query) {
        return reject_verdict(
            &offer.offer_id,
            "deterministic",
            "other",
            "dlc",
            "standalone_ost_or_upgrade".into(),
        );
    }
    if !is_dlc_target {
        static KEEP_BUNDLE_RE: OnceLock<Regex> = OnceLock::new();
        static STANDALONE_ADDON_MARKER_RE: OnceLock<Regex> = OnceLock::new();
        static PLUS_BUNDLE_RE: OnceLock<Regex> = OnceLock::new();
        static EXTRA_DLC_RE: OnceLock<Regex> = OnceLock::new();
        let keep_bundle = KEEP_BUNDLE_RE.get_or_init(|| {
            Regex::new(
                r"(?i)(?:shadow\s+of\s+the\s+erdtree\s+edition|ultimate|complete|goty|royal|gold|deluxe\s+edition|\+\s*6\s*dlc|\+\s*dlc\s+steam\s+ключ)",
            )
            .unwrap()
        });
        let addon_marker = STANDALONE_ADDON_MARKER_RE.get_or_init(|| {
            Regex::new(
                r"(?i)\b(?:season\s+pass|expansion\s+pass|upgrade|soundtrack|ost|artbook|артбук|add[\s-]?on)\b|(?:\b(?:dlc|дополнени[ея])\b)",
            )
            .unwrap()
        });
        let has_plus_bundle = PLUS_BUNDLE_RE
            .get_or_init(|| Regex::new(r"(?i)\+\s*(?:\d+\s*)?dlc\b").unwrap())
            .is_match(title);
        if dlc_only_re().is_match(title)
            && (!keep_bundle.is_match(title) || (addon_marker.is_match(title) && !has_plus_bundle))
        {
            return reject_verdict(
                &offer.offer_id,
                "deterministic",
                "other",
                "dlc",
                "standalone_dlc".into(),
            );
        }
        let extra_dlc = EXTRA_DLC_RE.get_or_init(|| {
            Regex::new(
                r"(?i)digital\s+deluxe\s+edition\s+dlc|weapon\s+exclusive\s+upgrade|treasures\s+of\s+the\s+past|premium\s+bundle",
            )
            .unwrap()
        });
        if extra_dlc.is_match(title) {
            return reject_verdict(
                &offer.offer_id,
                "deterministic",
                "other",
                "dlc",
                "standalone_dlc_title".into(),
            );
        }
        if let Some(dlc_reason) = is_unrequested_dlc_pack_or_subtitle(query, title) {
            return reject_verdict(
                &offer.offer_id,
                "deterministic",
                "other",
                "dlc",
                dlc_reason.into(),
            );
        }
    }
    static GIFT_RE: OnceLock<Regex> = OnceLock::new();
    let delivery = if GIFT_RE
        .get_or_init(|| Regex::new(r"(?i)gift|гифт|подарок|подарком").unwrap())
        .is_match(&format!("{title} {clean_desc}"))
    {
        "gift"
    } else {
        "key"
    };
    let region_tag = detect_region_tag_deterministic(title, &clean_desc, slug);
    let edition = if is_dlc_target {
        "dlc"
    } else if expanded_edition_re().is_match(title) {
        "expanded"
    } else if dlc_only_re().is_match(title) {
        "dlc"
    } else {
        "standard"
    };

    OfferVerdict {
        offer_id: offer.offer_id.clone(),
        is_valid_steam_game: true,
        is_compatible_with_account: false,
        edition_tier: edition.to_string(),
        delivery_type: delivery.to_string(),
        region_tag: region_tag.to_string(),
        filter_stage: "deterministic".to_string(),
        reason: format!("det_ok:{region_tag}"),
        matched_accounts: Vec::new(),
    }
}

/// Detect 1-word pure-Cyrillic queries matched against multi-word subtitled Latin titles
/// (e.g. `"Заря"` vs `"Zarya-1: Mystery on the Moon"`), while keeping simple translations
/// (`"Димрейт"` vs `"Dimraeth"`, `"Былина"` vs `"Bylina"`, `"Ведьмак"` vs `"The Witcher"`).
pub fn is_cross_script_1word_subtitle_mismatch(query: &str, title: &str) -> bool {
    let qc = core_title(query);
    if qc.split_whitespace().count() != 1 || qc.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let q_has_cyr = query
        .chars()
        .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    let q_has_lat = query.chars().any(|c| c.is_ascii_alphabetic());
    let t_has_cyr = title
        .chars()
        .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    let t_has_lat = title.chars().any(|c| c.is_ascii_alphabetic());
    if !(q_has_cyr && !q_has_lat && t_has_lat && !t_has_cyr) {
        return false;
    }
    let tc = core_title(title);
    let sig: Vec<&str> = tc
        .split_whitespace()
        .filter(|w| !PREFIX_MARKETING_LATIN.contains(w) && !TAIL_ALLOWLIST.contains(w))
        .collect();
    let has_num = tc
        .split_whitespace()
        .any(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()));
    sig.len() >= 4 || (has_num && sig.len() >= 3)
}

/// Return `true` when an offer is ambiguous ("gray zone") and should be reviewed by the LLM
/// in `hybrid_all` mode. High-confidence rejects and clean "green-zone" accepts skip the LLM.
pub fn needs_llm_review(
    query: &str,
    offer: &Offer,
    det: &OfferVerdict,
    baseline_rub: Option<f64>,
) -> bool {
    if offer.source == "steam_official" || det.filter_stage == "prefilter" {
        return false;
    }
    if !det.is_valid_steam_game {
        if det.reason.starts_with("body_account")
            || det.reason.starts_with("wrong_platform:")
            || det.reason.starts_with("standalone_ost_or_upgrade")
            || det.reason.starts_with("standalone_dlc")
            || det.reason.starts_with("unrequested_subtitle_or_dlc")
        {
            return false;
        }
        if det.reason.starts_with("low_similarity:")
            || det.reason.starts_with("missing_query_subtitle")
            || det.reason.starts_with("different_game_title")
        {
            let tc = core_title(&offer.title);
            let title_for_script = if tc.is_empty() {
                offer.title.as_str()
            } else {
                tc.as_str()
            };
            let q_has_cyr = query
                .chars()
                .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
            let t_has_cyr = title_for_script
                .chars()
                .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
            let q_has_lat = query.chars().any(|c| c.is_ascii_alphabetic());
            let t_has_lat = title_for_script.chars().any(|c| c.is_ascii_alphabetic());
            let cross_script = (q_has_cyr && !t_has_cyr && t_has_lat)
                || (q_has_lat && !q_has_cyr && t_has_cyr && !t_has_lat);
            if q_has_cyr && !q_has_lat && offer.source == "gamesplanet_eu" {
                return false;
            }
            if cross_script && is_cross_script_1word_subtitle_mismatch(query, &offer.title) {
                return false;
            }
            return cross_script;
        }
        return true;
    }

    if offer.source == "plati" && offer.description.trim().is_empty() {
        return true;
    }

    // Green-zone accept requirements (all must hold to skip LLM):
    // 1. Price sanity vs Steam baseline (not suspiciously cheap <= -65%; when Steam baseline is
    //    absent on unreleased games, still allow green-zone if price >= 150 RUB).
    let Some(p) = offer.price_rub else {
        return true;
    };
    if let Some(base) = baseline_rub {
        if base < 200.0 || p < base * 0.35 {
            return true;
        }
    } else if p < 150.0 {
        return true;
    }
    // 2. Strong title match
    let qc = core_title(query);
    let tc = core_title(&offer.title);
    if qc.is_empty()
        || tc.is_empty()
        || fuzz_token_set_ratio(&qc, &tc) < 96.0
        || fuzz_ratio(&qc, &tc) < 80.0
    {
        return true;
    }
    // 3. Explicit region (not silent fallback to GLOBAL)
    static EXPLICIT_GLOBAL_RE: OnceLock<Regex> = OnceLock::new();
    let blob = format!("{} {}", offer.title, offer.description);
    let explicit_global = EXPLICIT_GLOBAL_RE
        .get_or_init(|| {
            Regex::new(r"(?i)(?:global|worldwide|region\s*free|все\s+страны|\bww\b|\brow\b)")
                .unwrap()
        })
        .is_match(&blob);
    if det.region_tag == "GLOBAL" && !explicit_global {
        return true;
    }
    // 4. Short, clean text without ambiguous triggers
    static AMBIGUOUS_RE: OnceLock<Regex> = OnceLock::new();
    let ambiguous = AMBIGUOUS_RE
        .get_or_init(|| {
            Regex::new(concat!(
                r"(?i)(?:выбор\s+региона|варианты|кроме|без\s+рф|",
                r"аккаунт|account|офф?лайн|offline|логин|почт|аренда|",
                r"\bdlc\b|season|upgrade|deluxe|ultimate|gold)"
            ))
            .unwrap()
        })
        .is_match(&blob);
    offer.description.chars().count() > 220 || ambiguous
}
