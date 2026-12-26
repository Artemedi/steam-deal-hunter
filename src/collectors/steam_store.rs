//! Official Steam Store multi-region price collector.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::Value;

use crate::fx::FxConverter;
use crate::matchers::normalize::{canonicalize_search_query, normalize_text};
use crate::matchers::rules::{
    dlc_only_re, has_sequel_mismatch, has_title_mismatch, query_targets_dlc,
};
use crate::matchers::soa_scorer::fuzz_ratio;
use crate::models::{Offer, SteamRegionalPrice, StoreRunMeta};
use crate::security::DEFAULT_USER_AGENT;

pub const STEAM_SEARCH_URL: &str = "https://store.steampowered.com/api/storesearch/";
pub const DEFAULT_REGIONS: &[&str] = &["RU", "KZ", "UA", "US"];

pub fn is_exact_steam_game(query: &str, name: &str, item_type: &str) -> bool {
    static TAIL_RE: OnceLock<Regex> = OnceLock::new();
    let tail_re = TAIL_RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)^(?:edition|goty|game\s+of\s+(?:the\s+)?year(?:\s+edition)?|remastered|remake|",
            r"complete(?:\s+edition)?|deluxe(?:\s+edition)?|ultimate(?:\s+edition)?|",
            r"definitive(?:\s+edition)?|enhanced(?:\s+edition)?|anniversary(?:\s+edition)?|",
            r"director\s*s?\s+cut)$"
        ))
        .unwrap()
    });
    let qn = normalize_text(query);
    let nn = normalize_text(name);
    if qn.is_empty() || nn.is_empty() {
        return false;
    }
    let is_dlc_q = query_targets_dlc(query);
    let itype = item_type.trim().to_ascii_lowercase();
    for bad in ["soundtrack", "demo", "gamepack", "artbook", "ost"] {
        if nn.contains(bad) && !qn.contains(bad) {
            return false;
        }
    }
    if !is_dlc_q {
        if matches!(itype.as_str(), "music" | "demo") || (itype == "dlc" && qn != nn) {
            return false;
        }
        if dlc_only_re().is_match(name) && qn != nn {
            return false;
        }
    }
    if has_sequel_mismatch(query, name) {
        return false;
    }
    if has_title_mismatch(query, name).is_some() {
        return false;
    }
    if qn == nn {
        return true;
    }
    if let Some(rest) = nn.strip_prefix(&format!("{qn} ")) {
        return tail_re.is_match(rest.trim());
    }
    fuzz_ratio(&qn, &nn) >= 90.0
}

/// Fetch official Steam prices across `regions` in parallel.
pub async fn fetch_steam_regional_prices(
    query: &str,
    fx: &FxConverter,
    rates: &HashMap<String, f64>,
    regions: &[String],
) -> (Vec<SteamRegionalPrice>, Vec<Offer>, StoreRunMeta) {
    let t0 = Instant::now();
    let term = canonicalize_search_query(query);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .unwrap_or_default();

    let mut handles = Vec::new();
    for cc in regions {
        let c = client.clone();
        let t = term.clone();
        let cc_s = cc.clone();
        let fx_c = fx.clone();
        let r_c = rates.clone();
        handles.push(tokio::spawn(async move {
            let resp = c
                .get(STEAM_SEARCH_URL)
                .query(&[
                    ("term", t.as_str()),
                    ("l", "russian"),
                    ("cc", cc_s.as_str()),
                ])
                .send()
                .await;
            let resp = match resp {
                Ok(r) => r,
                Err(e) => {
                    return (
                        SteamRegionalPrice {
                            region: cc_s.clone(),
                            note: e.to_string(),
                            ..Default::default()
                        },
                        None,
                        Some(format!("{cc_s}:RequestError")),
                    );
                }
            };
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                return (
                    SteamRegionalPrice {
                        region: cc_s.clone(),
                        note: format!("HTTP {code}"),
                        ..Default::default()
                    },
                    None,
                    Some(format!("{cc_s}:HTTP {code}")),
                );
            }
            let items = resp
                .json::<Value>()
                .await
                .ok()
                .and_then(|v| v["items"].as_array().cloned())
                .unwrap_or_default();
            let chosen = items.into_iter().find(|it| {
                is_exact_steam_game(
                    &t,
                    it.get("name").and_then(Value::as_str).unwrap_or(""),
                    it.get("type").and_then(Value::as_str).unwrap_or(""),
                )
            });
            let Some(it) = chosen else {
                return (
                    SteamRegionalPrice {
                        region: cc_s,
                        note: "Не продаётся напрямую в этом регионе Steam".into(),
                        ..Default::default()
                    },
                    None,
                    None,
                );
            };
            let app_id = it.get("id").and_then(Value::as_i64);
            let item_type = it
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("app")
                .to_ascii_lowercase();
            let title = it
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let url = app_id
                .map(|id| format!("https://store.steampowered.com/app/{id}/"))
                .unwrap_or_default();
            let Some(po) = it.get("price").and_then(Value::as_object) else {
                return (
                    SteamRegionalPrice {
                        region: cc_s,
                        app_id,
                        title,
                        url,
                        note: "Цена не указана / бесплатно / недоступно".into(),
                        ..Default::default()
                    },
                    Some(item_type),
                    None,
                );
            };
            let curr = po
                .get("currency")
                .and_then(Value::as_str)
                .unwrap_or("USD")
                .to_ascii_uppercase();
            let final_v = po.get("final").and_then(Value::as_f64).unwrap_or(0.0) / 100.0;
            let init_v = po.get("initial").and_then(Value::as_f64).unwrap_or(0.0) / 100.0;
            let disc = (init_v > final_v && final_v >= 0.0 && init_v > 0.0)
                .then(|| -((1.0 - final_v / init_v) * 100.0).round() as i32);
            let Some(price_rub) = fx_c.to_rub(Some(final_v), Some(&curr), Some(&r_c)) else {
                return (
                    SteamRegionalPrice {
                        region: cc_s,
                        currency: curr.clone(),
                        app_id,
                        native_price: Some(final_v),
                        title,
                        url,
                        note: format!("Нет курса конвертации для {curr}"),
                        ..Default::default()
                    },
                    Some(item_type),
                    None,
                );
            };
            (
                SteamRegionalPrice {
                    region: cc_s,
                    currency: curr,
                    app_id,
                    native_price: Some(final_v),
                    original_native_price: (init_v > final_v).then_some(init_v),
                    price_rub: Some(price_rub),
                    discount_percent: disc,
                    title,
                    url,
                    available: true,
                    note: "Официальный магазин Steam".into(),
                },
                Some(item_type),
                None,
            )
        }));
    }

    let mut regional_rows = Vec::new();
    let mut offers = Vec::new();
    let mut errors = Vec::new();
    for h in handles {
        let Ok((row, item_type, err)) = h.await else {
            continue;
        };
        if let Some(e) = err {
            errors.push(e);
        }
        if row.available {
            if let Some(pr) = row.price_rub {
                let orig_rub = row
                    .original_native_price
                    .and_then(|o| fx.to_rub(Some(o), Some(&row.currency), Some(rates)));
                let region_tag = match row.region.as_str() {
                    "RU" => "RU_ONLY",
                    "KZ" => "KZ_ONLY",
                    "UA" => "UA_ONLY",
                    "TR" => "TR_ONLY",
                    _ => "OTHER",
                };
                let id_part = row.app_id.map(|id| id.to_string()).unwrap_or_else(|| {
                    row.url
                        .trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or("0")
                        .to_string()
                });
                let mut raw_meta = HashMap::new();
                raw_meta.insert(
                    "steam_official_region".into(),
                    Value::String(row.region.clone()),
                );
                raw_meta.insert("region_tag".into(), Value::String(region_tag.into()));
                if let Some(aid) = row.app_id {
                    raw_meta.insert("steam_app_id".into(), Value::Number(aid.into()));
                }
                raw_meta.insert(
                    "steam_item_type".into(),
                    Value::String(item_type.unwrap_or_else(|| "app".into())),
                );
                offers.push(
                    Offer {
                        offer_id: format!("steam_official:{}:{id_part}", row.region),
                        query: query.to_string(),
                        source: "steam_official".into(),
                        source_name: format!("Steam Store ({})", row.region),
                        title: format!("{} [Steam Official {}]", row.title, row.region),
                        description: format!(
                            "Официальная цена в Steam Store ({}): {} {}.",
                            row.region,
                            row.native_price.unwrap_or(0.0),
                            row.currency
                        ),
                        price_rub: Some(pr),
                        native_price: row.native_price,
                        native_currency: row.currency.clone(),
                        original_price_rub: orig_rub,
                        discount_percent: row.discount_percent,
                        url: row.url.clone(),
                        seller: Some(format!("Steam Official ({})", row.region)),
                        raw_meta,
                        ..Default::default()
                    }
                    .sanitize_url(),
                );
            }
        }
        regional_rows.push(row);
    }

    // When Steam matched an app_id without a price across all regions, query appdetails once
    // to label unreleased ("coming_soon"), free-to-play, or DLC items accurately.
    if offers.is_empty() {
        if let Some((aid, cc)) = regional_rows.iter().find_map(|r| {
            (!r.available)
                .then_some(r.app_id.map(|id| (id, r.region.clone())))
                .flatten()
        }) {
            let ad_url = format!(
                "https://store.steampowered.com/api/appdetails?appids={aid}&cc={cc}&filters=basic,release_date,price_overview"
            );
            if let Ok(resp) = client
                .get(&ad_url)
                .timeout(Duration::from_secs(8))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(body) = resp.json::<Value>().await {
                        let key = aid.to_string();
                        if body
                            .get(&key)
                            .and_then(|v| v.get("success"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                        {
                            if let Some(data) = body.get(&key).and_then(|v| v.get("data")) {
                                let is_dlc = data
                                    .get("type")
                                    .and_then(Value::as_str)
                                    .is_some_and(|s| s.eq_ignore_ascii_case("dlc"));
                                let coming_soon = data
                                    .get("release_date")
                                    .and_then(|rd| rd.get("coming_soon"))
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let rel_date = data
                                    .get("release_date")
                                    .and_then(|rd| rd.get("date"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                let is_free = data
                                    .get("is_free")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let status_note = if coming_soon {
                                    match (is_dlc, rel_date.is_empty()) {
                                        (true, false) => format!("DLC · Ещё не вышло ({rel_date})"),
                                        (true, true) => "DLC · Ещё не вышло".to_string(),
                                        (false, false) => format!("Ещё не вышла ({rel_date})"),
                                        (false, true) => "Ещё не вышла".to_string(),
                                    }
                                } else if is_free {
                                    if is_dlc {
                                        "Бесплатное DLC в Steam".to_string()
                                    } else {
                                        "Бесплатная игра в Steam".to_string()
                                    }
                                } else if is_dlc {
                                    "DLC · Цена не указана".to_string()
                                } else {
                                    String::new()
                                };
                                if !status_note.is_empty() {
                                    for r in &mut regional_rows {
                                        if !r.available && r.app_id == Some(aid) {
                                            r.note = status_note.clone();
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let status = if !offers.is_empty() {
        "ok"
    } else if errors.len() == regions.len() {
        "error"
    } else {
        "empty"
    };
    let meta = StoreRunMeta {
        store_id: "steam_official".into(),
        store_name: "Steam Store (Официальный)".into(),
        kind: "builtin_steam".into(),
        status: status.into(),
        http_status: (!offers.is_empty() || errors.is_empty()).then_some(200),
        latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
        offers_count: offers.len(),
        error_detail: (!errors.is_empty()).then(|| errors.join("; ")),
    };
    (regional_rows, offers, meta)
}
