//! Built-in collectors for Ростелеком Игры, iWillPlay, and anti-bot probes (GGSel/KeysForGamers).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use scraper::{Html, Selector};
use serde_json::Value;
use url::Url;

use crate::collectors::base::{detect_antibot_challenge, parse_discount, parse_price_and_currency};
use crate::matchers::normalize::canonicalize_search_query;
use crate::models::{Offer, StoreConfig, StoreRunMeta};
use crate::security::DEFAULT_USER_AGENT;

fn slug_platform_hint(href: &str, img_src: &str) -> Option<&'static str> {
    let text = format!("{href} {img_src}").to_lowercase();
    for (tok, label) in [
        ("gog-com", "GOG"),
        ("-gog", "GOG"),
        ("epic-games", "Epic Games"),
        ("vk-play", "VK Play"),
        ("rockstar", "Rockstar Social Club"),
        ("ubisoft", "Ubisoft Connect"),
        ("ea-app", "EA App"),
        ("origin", "EA App"),
        ("battle-net", "Battle.net"),
        ("xbox", "Xbox"),
        ("playstation", "PlayStation"),
        ("-ps4", "PlayStation"),
        ("-ps5", "PlayStation"),
        ("nintendo", "Nintendo"),
        ("microsoft-store", "Microsoft Store"),
        ("steam", "Steam"),
    ] {
        if text.contains(tok) {
            return Some(label);
        }
    }
    None
}

fn urlencode_plus(q: &str) -> String {
    url::form_urlencoded::byte_serialize(q.as_bytes()).collect()
}

fn join_url(base: &str, href: &str) -> String {
    Url::parse(base)
        .and_then(|b| b.join(href))
        .map(|u| u.to_string())
        .unwrap_or_else(|_| href.to_string())
}

/// Extract per-`mcardId` platform and region metadata from `igrovoy.rt.ru` Next.js RSC payload.
///
/// Returns `mcard_id -> (platform_override, region_sentence)`.
pub fn parse_igrovoy_rt_rsc_products(
    body: &str,
) -> HashMap<String, (Option<String>, Option<String>)> {
    static NEXT_F_RE: OnceLock<Regex> = OnceLock::new();
    const CIS_NAMES: &[&str] = &[
        "снг",
        "казахстан",
        "украина",
        "беларусь",
        "белоруссия",
        "армения",
        "азербайджан",
        "узбекистан",
        "кыргызстан",
        "киргизия",
        "грузия",
        "молдова",
        "таджикистан",
        "туркменистан",
    ];
    const CIS_REFS: &[&str] = &[
        "sng", "kz", "ua", "by", "am", "az", "uz", "kg", "ge", "md", "tj", "tm",
    ];

    let mut out = HashMap::new();
    let re = NEXT_F_RE
        .get_or_init(|| Regex::new(r#"self\.__next_f\.push\(\[1,("(?:\\.|[^"\\])*")\]\)"#).unwrap());
    let mut rsc = String::new();
    for cap in re.captures_iter(body) {
        if let Ok(decoded) = serde_json::from_str::<String>(&cap[1]) {
            rsc.push_str(&decoded);
        }
    }
    if rsc.is_empty() {
        return out;
    }

    const MARKER: &str = r#""catalog":{"products":["#;
    let mut search_from = 0usize;
    while let Some(rel) = rsc[search_from..].find(MARKER) {
        let arr_start = search_from + rel + MARKER.len() - 1;
        search_from = arr_start + 1;
        let Some(Ok(Value::Array(products))) =
            serde_json::Deserializer::from_str(&rsc[arr_start..])
                .into_iter::<Value>()
                .next()
        else {
            continue;
        };

        for p in products {
            let id = p
                .get("mcardId")
                .or_else(|| p.get("mcard_id"))
                .or_else(|| p.get("card_id"))
                .and_then(|v| {
                    v.as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| v.as_str().map(str::to_string))
                });
            let Some(id) = id else {
                continue;
            };

            let is_launcher = p
                .pointer("/markers/is_launcher")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut acts: Vec<String> = Vec::new();
            if let Some(arr) = p.get("system_activations").and_then(Value::as_array) {
                for a in arr {
                    if let Some(name) = a
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if !acts.iter().any(|x| x.eq_ignore_ascii_case(name)) {
                            acts.push(name.to_string());
                        }
                    }
                }
            }
            let platform_override = if is_launcher {
                Some("Лаунчер Ростелеком".to_string())
            } else if !acts.is_empty() {
                if acts.iter().any(|a| a.eq_ignore_ascii_case("steam")) {
                    Some("Steam".to_string())
                } else {
                    Some(acts.join(", "))
                }
            } else {
                None
            };

            let region_sentence =
                p.get("regions")
                    .and_then(Value::as_array)
                    .filter(|r| !r.is_empty())
                    .map(|regs| {
                        let mut has_ru = false;
                        let mut has_ww = false;
                        let mut has_cis = false;
                        for r in regs {
                            let name = r
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .to_lowercase();
                            let ref_id = r
                                .get("ref_id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .to_lowercase();
                            if name == "россия" || ref_id == "ru" {
                                has_ru = true;
                            }
                            if name == "весь мир" || ref_id == "ww" {
                                has_ww = true;
                            }
                            if CIS_NAMES.contains(&name.as_str())
                                || CIS_REFS.contains(&ref_id.as_str())
                            {
                                has_cis = true;
                            }
                        }
                        match (has_ww, has_ru, has_cis) {
                            (true, true, _) => {
                                "Регион активации: Весь мир (Global, Россия).".to_string()
                            }
                            (true, false, _) => {
                                "Регион активации: Global кроме РФ (без РФ).".to_string()
                            }
                            (false, true, true) => {
                                "Регион активации: Россия и СНГ (RU+CIS).".to_string()
                            }
                            (false, true, false) => {
                                "Регион активации: только для России (RU ONLY).".to_string()
                            }
                            (false, false, true) => {
                                "Регион активации: СНГ кроме РФ (без РФ).".to_string()
                            }
                            (false, false, false) => "Регион активации: ONLY EUROPA.".to_string(),
                        }
                    });

            out.insert(id, (platform_override, region_sentence));
        }
    }

    out
}

/// Collect offers from `igrovoy.rt.ru`.
pub async fn collect_igrovoy_rt(query: &str, store: &StoreConfig) -> (Vec<Offer>, StoreRunMeta) {
    static ID_RE: OnceLock<Regex> = OnceLock::new();
    let t0 = Instant::now();
    let term = canonicalize_search_query(query);
    let base_url = "https://igrovoy.rt.ru";
    let url = format!("{base_url}/search?search={}", urlencode_plus(&term));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .unwrap_or_default();

    let (code, body) = match client.get(&url).send().await {
        Ok(r) => (r.status().as_u16(), r.text().await.unwrap_or_default()),
        Err(e) => {
            return (
                Vec::new(),
                StoreRunMeta {
                    store_id: store.id.clone(),
                    store_name: store.name.clone(),
                    kind: store.kind.clone(),
                    status: "error".into(),
                    http_status: None,
                    latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                    offers_count: 0,
                    error_detail: Some(e.to_string()),
                },
            );
        }
    };
    let latency = (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0;
    if let Some(m) = detect_antibot_challenge(Some(code), &body) {
        return (
            Vec::new(),
            StoreRunMeta {
                store_id: store.id.clone(),
                store_name: store.name.clone(),
                kind: store.kind.clone(),
                status: "blocked_antibot".into(),
                http_status: Some(code),
                latency_ms: latency,
                offers_count: 0,
                error_detail: Some(m),
            },
        );
    }
    if code != 200 {
        return (
            Vec::new(),
            StoreRunMeta {
                store_id: store.id.clone(),
                store_name: store.name.clone(),
                kind: store.kind.clone(),
                status: "error".into(),
                http_status: Some(code),
                latency_ms: latency,
                offers_count: 0,
                error_detail: Some(format!("HTTP {code}")),
            },
        );
    }

    let rsc_meta = parse_igrovoy_rt_rsc_products(&body);
    let doc = Html::parse_document(&body);
    let sel_card = Selector::parse("[class*='productCardWrapper']").unwrap();
    let sel_link = Selector::parse("a[href^='/catalog/games/']").unwrap();
    let sel_price = Selector::parse("[class*='productCardPrice']").unwrap();
    let sel_span = Selector::parse("span").unwrap();
    let sel_marker = Selector::parse("[class*='markerText']").unwrap();
    let sel_img_alt = Selector::parse("img[alt]").unwrap();
    let sel_img_src = Selector::parse("img[src]").unwrap();
    let id_re = ID_RE.get_or_init(|| Regex::new(r"/catalog/games/(\d+)/").unwrap());

    let mut seen = HashSet::new();
    let mut offers = Vec::new();
    for card in doc.select(&sel_card) {
        let Some(link) = card.select(&sel_link).next() else {
            continue;
        };
        let href = link.value().attr("href").unwrap_or("").trim();
        if href.is_empty() || !seen.insert(href.to_string()) {
            continue;
        }
        let mut title = link
            .text()
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if title.is_empty() {
            title = card
                .select(&sel_img_alt)
                .next()
                .and_then(|el| el.value().attr("alt"))
                .unwrap_or("")
                .trim()
                .to_string();
        }
        if title.is_empty() {
            continue;
        }
        let mut price_rub = None;
        let mut orig_rub = None;
        if let Some(p_el) = card.select(&sel_price).next() {
            let mut vals = Vec::new();
            for sp in p_el.select(&sel_span) {
                let t = sp.text().collect::<Vec<_>>().join(" ");
                if t.contains('₽') || t.to_lowercase().contains("руб") {
                    if let (Some(v), _) = parse_price_and_currency(&t, "RUB") {
                        vals.push(v);
                    }
                }
            }
            if let Some(&first) = vals.first() {
                price_rub = Some(first);
                if let Some(&second) = vals.get(1) {
                    if second > first {
                        orig_rub = Some(second);
                    }
                }
            } else {
                let t = p_el.text().collect::<Vec<_>>().join(" ");
                price_rub = parse_price_and_currency(&t, "RUB").0;
            }
        }
        let discount = card
            .select(&sel_marker)
            .next()
            .and_then(|el| parse_discount(&el.text().collect::<Vec<_>>().join(" ")));
        let img_src = card
            .select(&sel_img_src)
            .next()
            .and_then(|el| el.value().attr("src"))
            .unwrap_or("");
        let plat_hint = slug_platform_hint(href, img_src);
        let item_id = id_re
            .captures(href)
            .map(|c| c[1].to_string())
            .unwrap_or_else(|| {
                href.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("x")
                    .to_string()
            });
        let (rsc_plat, rsc_reg) = rsc_meta
            .get(&item_id)
            .cloned()
            .unwrap_or((None, None));
        let effective_plat = rsc_plat.or_else(|| plat_hint.map(str::to_string));
        let mut raw_meta = HashMap::new();
        raw_meta.insert("href".into(), Value::String(href.to_string()));
        if let Some(ref ph) = effective_plat {
            raw_meta.insert("slug_platform_hint".into(), Value::String(ph.clone()));
        }
        let mut description = format!(
            "Ростелеком Игры. Платформа (по карточке): {}.",
            effective_plat.as_deref().unwrap_or("неизвестно")
        );
        if let Some(reg_s) = rsc_reg {
            description.push(' ');
            description.push_str(&reg_s);
        }
        offers.push(
            Offer {
                offer_id: format!("{}:{item_id}", store.id),
                query: query.to_string(),
                source: store.id.clone(),
                source_name: store.name.clone(),
                title,
                description,
                price_rub,
                native_price: price_rub,
                native_currency: "RUB".into(),
                original_price_rub: orig_rub,
                discount_percent: discount,
                url: join_url(base_url, href),
                seller: Some("Ростелеком Игры".into()),
                raw_meta,
                ..Default::default()
            }
            .sanitize_url(),
        );
        if offers.len() >= store.limit.max(1) as usize {
            break;
        }
    }
    let cnt = offers.len();
    (
        offers,
        StoreRunMeta {
            store_id: store.id.clone(),
            store_name: store.name.clone(),
            kind: store.kind.clone(),
            status: if cnt > 0 { "ok" } else { "empty" }.into(),
            http_status: Some(200),
            latency_ms: latency,
            offers_count: cnt,
            error_detail: None,
        },
    )
}

/// Collect offers from `iwillplay.ru`.
pub async fn collect_iwillplay(query: &str, store: &StoreConfig) -> (Vec<Offer>, StoreRunMeta) {
    let t0 = Instant::now();
    let term = canonicalize_search_query(query);
    let url = format!(
        "https://iwillplay.ru/games?search={}",
        urlencode_plus(&term)
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .unwrap_or_default();

    let (code, body) = match client.get(&url).send().await {
        Ok(r) => (r.status().as_u16(), r.text().await.unwrap_or_default()),
        Err(e) => {
            return (
                Vec::new(),
                StoreRunMeta {
                    store_id: store.id.clone(),
                    store_name: store.name.clone(),
                    kind: store.kind.clone(),
                    status: "error".into(),
                    http_status: None,
                    latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                    offers_count: 0,
                    error_detail: Some(e.to_string()),
                },
            );
        }
    };
    let latency = (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0;
    if let Some(m) = detect_antibot_challenge(Some(code), &body) {
        return (
            Vec::new(),
            StoreRunMeta {
                store_id: store.id.clone(),
                store_name: store.name.clone(),
                kind: store.kind.clone(),
                status: "blocked_antibot".into(),
                http_status: Some(code),
                latency_ms: latency,
                offers_count: 0,
                error_detail: Some(m),
            },
        );
    }
    if code != 200 {
        return (
            Vec::new(),
            StoreRunMeta {
                store_id: store.id.clone(),
                store_name: store.name.clone(),
                kind: store.kind.clone(),
                status: "error".into(),
                http_status: Some(code),
                latency_ms: latency,
                offers_count: 0,
                error_detail: Some(format!("HTTP {code}")),
            },
        );
    }

    let doc = Html::parse_document(&body);
    let sel_card = Selector::parse(".iwp-card").unwrap();
    let sel_link = Selector::parse("a[href*='/game/']").unwrap();
    let sel_h6 = Selector::parse("h6").unwrap();
    let sel_price = Selector::parse(".price").unwrap();
    let sel_disc = Selector::parse(".bg-warning").unwrap();
    let sel_s = Selector::parse("s").unwrap();
    let sel_cur = Selector::parse("span.text-dark").unwrap();

    let mut seen = HashSet::new();
    let mut offers = Vec::new();
    for card in doc.select(&sel_card) {
        let Some(link) = card.select(&sel_link).next() else {
            continue;
        };
        let href = link.value().attr("href").unwrap_or("").trim();
        if href.is_empty() || !seen.insert(href.to_string()) {
            continue;
        }
        let title = card
            .select(&sel_h6)
            .next()
            .unwrap_or(link)
            .text()
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if title.is_empty() {
            continue;
        }
        let mut price_rub = None;
        let mut orig_rub = None;
        let mut discount = None;
        if let Some(pd) = card.select(&sel_price).next() {
            discount = pd
                .select(&sel_disc)
                .next()
                .and_then(|el| parse_discount(&el.text().collect::<Vec<_>>().join(" ")));
            orig_rub = pd.select(&sel_s).next().and_then(|el| {
                parse_price_and_currency(&el.text().collect::<Vec<_>>().join(" "), "RUB").0
            });
            price_rub = pd
                .select(&sel_cur)
                .next()
                .and_then(|el| {
                    parse_price_and_currency(&el.text().collect::<Vec<_>>().join(" "), "RUB").0
                })
                .or_else(|| {
                    parse_price_and_currency(&pd.text().collect::<Vec<_>>().join(" "), "RUB").0
                });
        }
        let slug = href
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string();
        let mut parts = vec!["Агрегатор цен iwillplay.ru (Steam).".to_string()];
        if let Some(o) = orig_rub {
            parts.push(format!("База Steam: {} ₽.", o as i64));
        }
        if let Some(d) = discount {
            parts.push(format!("Скидка: {d}%."));
        }
        if let Some(p) = price_rub {
            parts.push(format!("От {} ₽.", p as i64));
        }
        let mut raw_meta = HashMap::new();
        raw_meta.insert("slug".into(), Value::String(slug.clone()));
        raw_meta.insert("slug_platform_hint".into(), Value::String("Steam".into()));
        offers.push(
            Offer {
                offer_id: format!("{}:{slug}", store.id),
                query: query.to_string(),
                source: store.id.clone(),
                source_name: store.name.clone(),
                title,
                description: parts.join(" "),
                price_rub,
                native_price: price_rub,
                native_currency: "RUB".into(),
                original_price_rub: orig_rub,
                discount_percent: discount,
                url: join_url("https://iwillplay.ru", href),
                seller: Some("iwillplay.ru (агрегатор)".into()),
                raw_meta,
                ..Default::default()
            }
            .sanitize_url(),
        );
        if offers.len() >= store.limit.max(1) as usize {
            break;
        }
    }
    let cnt = offers.len();
    (
        offers,
        StoreRunMeta {
            store_id: store.id.clone(),
            store_name: store.name.clone(),
            kind: store.kind.clone(),
            status: if cnt > 0 { "ok" } else { "empty" }.into(),
            http_status: Some(200),
            latency_ms: latency,
            offers_count: cnt,
            error_detail: None,
        },
    )
}

/// Single polite probe for `ggsel` / `keysforgamers`; never attempts to bypass anti-bot.
pub async fn collect_antibot_probe(query: &str, store: &StoreConfig) -> (Vec<Offer>, StoreRunMeta) {
    let t0 = Instant::now();
    let term = canonicalize_search_query(query);
    let url = if store.kind == "builtin_ggsel" {
        format!(
            "https://ggsel.net/search/{}",
            url::form_urlencoded::byte_serialize(term.as_bytes())
                .collect::<String>()
                .replace('+', "%20")
        )
    } else {
        format!(
            "https://keysforgamers.com/ru/buy-game-keys?name={}",
            urlencode_plus(&term)
        )
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .unwrap_or_default();

    let (code, body) = match client.get(&url).send().await {
        Ok(r) => (r.status().as_u16(), r.text().await.unwrap_or_default()),
        Err(e) => {
            return (
                Vec::new(),
                StoreRunMeta {
                    store_id: store.id.clone(),
                    store_name: store.name.clone(),
                    kind: store.kind.clone(),
                    status: "error".into(),
                    http_status: None,
                    latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                    offers_count: 0,
                    error_detail: Some(e.to_string()),
                },
            );
        }
    };
    let latency = (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0;
    if let Some(m) = detect_antibot_challenge(Some(code), &body) {
        return (
            Vec::new(),
            StoreRunMeta {
                store_id: store.id.clone(),
                store_name: store.name.clone(),
                kind: store.kind.clone(),
                status: "blocked_antibot".into(),
                http_status: Some(code),
                latency_ms: latency,
                offers_count: 0,
                error_detail: Some(m),
            },
        );
    }
    if store.kind == "builtin_keysforgamers" {
        return (
            Vec::new(),
            StoreRunMeta {
                store_id: store.id.clone(),
                store_name: store.name.clone(),
                kind: store.kind.clone(),
                status: "blocked_antibot".into(),
                http_status: Some(code),
                latency_ms: latency,
                offers_count: 0,
                error_detail: Some(
                    "Vue SPA защищён Cloudflare Turnstile после загрузки JS.".into(),
                ),
            },
        );
    }
    (
        Vec::new(),
        StoreRunMeta {
            store_id: store.id.clone(),
            store_name: store.name.clone(),
            kind: store.kind.clone(),
            status: "empty".into(),
            http_status: Some(code),
            latency_ms: latency,
            offers_count: 0,
            error_detail: Some(
                "Антибот-проверка пройдена, но встроенный парсер для этой площадки отключён."
                    .into(),
            ),
        },
    )
}
