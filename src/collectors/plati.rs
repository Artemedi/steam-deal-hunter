//! Plati.Market collector using the Digiseller Elastic API, parallel option enrichment,
//! and legacy `search.ashx` fallback.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use scraper::Html;
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::collectors::base::detect_antibot_challenge;
use crate::matchers::normalize::canonicalize_search_query;
use crate::matchers::rules::hard_prefilter_offer;
use crate::models::{round2, Offer, StoreConfig, StoreRunMeta};
use crate::security::DEFAULT_USER_AGENT;

pub const DIGISELLER_ELASTIC_URL: &str = "https://api.digiseller.com/api/cataloguer/front/products";
pub const DIGISELLER_PRODUCT_URL: &str = "https://api.digiseller.com/api/products";

fn digiseller_enrich_sem() -> &'static Semaphore {
    static SEM: OnceLock<Semaphore> = OnceLock::new();
    SEM.get_or_init(|| Semaphore::new(8))
}

fn decode_basic_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn pick_localized(val: Option<&Value>, preferred: &str) -> String {
    let Some(v) = val else { return String::new() };
    if let Some(s) = v.as_str() {
        return decode_basic_entities(s.trim());
    }
    if let Some(arr) = v.as_array() {
        for loc in [preferred, "en-US"] {
            for entry in arr {
                if entry
                    .get("locale")
                    .and_then(Value::as_str)
                    .is_some_and(|l| l.eq_ignore_ascii_case(loc))
                {
                    let txt = entry
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !txt.is_empty() {
                        return decode_basic_entities(txt);
                    }
                }
            }
        }
        for entry in arr {
            let txt = entry
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if !txt.is_empty() {
                return decode_basic_entities(txt);
            }
        }
    }
    String::new()
}

fn strip_html(raw: &str) -> String {
    if !raw.contains('<') {
        return raw.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    let frag = Html::parse_fragment(raw);
    frag.root_element()
        .text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn plati_match_rank(search_term: &str, title: &str, en_title: &str) -> (u8, u8) {
    static TOK_RE: OnceLock<Regex> = OnceLock::new();
    static GIFT_RE: OnceLock<Regex> = OnceLock::new();
    let tok_re = TOK_RE.get_or_init(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());
    let gift_re = GIFT_RE.get_or_init(|| Regex::new(r"(?i)\b(?:gift|гифт|подарок)\b").unwrap());

    let ql = search_term.to_lowercase();
    let all_q_tokens: Vec<&str> = tok_re.find_iter(&ql).map(|m| m.as_str()).collect();
    let non_stop: Vec<&str> = all_q_tokens
        .iter()
        .copied()
        .filter(|&t| !matches!(t, "the" | "a" | "an" | "of"))
        .collect();
    let q_tokens: Vec<&str> = if non_stop.len() >= 2 {
        non_stop
    } else {
        all_q_tokens.into_iter().filter(|&t| t != "the").collect()
    };
    if q_tokens.is_empty() {
        return (1, 1);
    }
    let hay = format!("{title} {en_title}").to_lowercase();
    let h_tokens: Vec<&str> = tok_re.find_iter(&hay).map(|m| m.as_str()).collect();
    let h_set: HashSet<&str> = h_tokens.iter().copied().collect();
    let all_exact = q_tokens.iter().all(|qt| h_set.contains(qt));
    let phrase_hit = h_tokens.join(" ").contains(&q_tokens.join(" "));
    let is_gift = if gift_re.is_match(&hay) { 0 } else { 1 };
    (
        if all_exact {
            0
        } else if phrase_hit {
            1
        } else {
            2
        },
        is_gift,
    )
}

/// Return `true` if a Digiseller region option variant positively covers Russia.
pub fn is_ru_variant_text(text: &str) -> bool {
    static RU_NEG_RE: OnceLock<Regex> = OnceLock::new();
    static RU_POS_RE: OnceLock<Regex> = OnceLock::new();
    let neg = RU_NEG_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:кроме|без|не\s+для|excl(?:uding|\.)?|no)\s+(?:рф|ру|росси\p{L}*|ru|russia)\b").unwrap()
    });
    let pos =
        RU_POS_RE.get_or_init(|| Regex::new(r"(?i)\b(?:росси\p{L}*|рф|russia|ru)\b").unwrap());
    let low = text.to_lowercase();
    if low.is_empty() {
        return false;
    }
    let cleaned = neg.replace_all(&low, " ");
    pos.is_match(&cleaned)
}

/// Inspect Digiseller product detail JSON and adjust price for the RU variant when needed.
/// Returns `true` if available, `false` if marked unavailable.
pub fn apply_digiseller_region_options(offer: &mut Offer, product: &Value) -> bool {
    apply_digiseller_region_options_for_region(offer, product, "RU")
}

/// Inspect Digiseller product detail JSON and adjust price for `account_region` when applicable.
pub fn apply_digiseller_region_options_for_region(
    offer: &mut Offer,
    product: &Value,
    account_region: &str,
) -> bool {
    if let Some(av) = product.get("is_available") {
        if av == &Value::Bool(false) || av.as_i64() == Some(0) || av.as_str() == Some("0") {
            return false;
        }
    }
    let info = strip_html(product.get("info").and_then(Value::as_str).unwrap_or(""));
    let add_info = strip_html(
        product
            .get("add_info")
            .and_then(Value::as_str)
            .unwrap_or(""),
    );
    let combined = [info, add_info]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !combined.is_empty() {
        offer.description = combined.chars().take(1400).collect();
    }

    fn is_region_option_variant_text(text: &str) -> bool {
        static REGION_VAR_RE: OnceLock<Regex> = OnceLock::new();
        if is_ru_variant_text(text) {
            return true;
        }
        REGION_VAR_RE
            .get_or_init(|| {
                Regex::new(concat!(
                    r"(?i)(?:казахстан|украин|турци|аргентин|беларус|европ|сша|китай|япони|",
                    r"\bснг\b|\bcis\b|\bkz\b|\bua\b|\btr\b|\beu\b|\bus\b|\busa\b|\bglobal\b|",
                    r"глобал|worldwide|весь\s+мир|все\s+стран|кроме\s+рф|без\s+рф|region\s*free)"
                ))
                .unwrap()
            })
            .is_match(text)
    }

    let Some(options) = product.get("options").and_then(Value::as_array) else {
        return true;
    };
    let mut notes = Vec::new();
    let mut seen_region_opt = false;
    let mut any_ru_opt = false;
    for opt in options {
        let label = opt
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let explicit_region_label = ["регион", "region", "страна"]
            .iter()
            .any(|k| label.contains(k));
        let generic_variant_label = label.contains("выберите вариант");
        if !explicit_region_label && !generic_variant_label {
            continue;
        }
        let Some(variants) = opt.get("variants").and_then(Value::as_array) else {
            continue;
        };
        let vis: Vec<&Value> = variants
            .iter()
            .filter(|v| v.is_object() && v.get("visible").and_then(Value::as_i64).unwrap_or(1) != 0)
            .collect();
        if vis.is_empty() {
            continue;
        }
        let var_texts: Vec<String> = vis
            .iter()
            .filter_map(|v| v.get("text").and_then(Value::as_str))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        // Generic "Выберите вариант" may list editions ("Standard", "Deluxe") rather than regions;
        // only treat it as a region selector when at least one visible option names a region.
        if !explicit_region_label && !var_texts.iter().any(|t| is_region_option_variant_text(t)) {
            continue;
        }
        seen_region_opt = true;
        let def_var = vis
            .iter()
            .find(|v| {
                matches!(v.get("default"), Some(Value::Bool(true)))
                    || v.get("default").and_then(Value::as_i64) == Some(1)
                    || v.get("default").and_then(Value::as_str) == Some("1")
            })
            .unwrap_or(&vis[0]);
        let def_text = def_var.get("text").and_then(Value::as_str).unwrap_or("");
        let ru_var = vis
            .iter()
            .find(|v| is_ru_variant_text(v.get("text").and_then(Value::as_str).unwrap_or("")));

        let has_ru = ru_var.is_some();
        any_ru_opt |= has_ru;
        if let Some(rv) = ru_var {
            if account_region.eq_ignore_ascii_case("RU") && !is_ru_variant_text(def_text) {
                if let Some(base_price) = offer.price_rub {
                    let raw_mod = rv
                        .get("modify_value")
                        .and_then(|v| {
                            v.as_f64()
                                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                        })
                        .unwrap_or(0.0);
                    let sign_str = rv
                        .get("modify")
                        .and_then(Value::as_str)
                        .unwrap_or("+")
                        .trim();
                    let mod_type = rv
                        .get("modify_type")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_ascii_uppercase();
                    let is_neg = sign_str.starts_with('-') || raw_mod < 0.0;
                    let abs_val = raw_mod.abs();
                    if abs_val > 0.0 {
                        let new_price =
                            if mod_type.is_empty() || mod_type == "RUB" || mod_type == "RUR" {
                                let delta = if is_neg { -abs_val } else { abs_val };
                                Some(round2(base_price + delta))
                            } else if mod_type == "%" {
                                let factor =
                                    1.0 + (if is_neg { -abs_val } else { abs_val }) / 100.0;
                                Some(round2(base_price * factor))
                            } else {
                                None
                            };
                        if let Some(np) = new_price.filter(|&p| p > 0.0) {
                            offer.price_rub = Some(np);
                            offer.native_price = Some(np);
                            let sgn = if is_neg { "-" } else { "+" };
                            let unit = if mod_type == "%" { "%" } else { " ₽" };
                            notes.push(format!(
                                "Цена скорректирована под вариант РФ ({sgn}{abs_val:.0}{unit})."
                            ));
                        }
                    }
                }
            }
            notes.push(format!(
                "Варианты региона: {}.",
                var_texts
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        } else if !var_texts.is_empty() {
            notes.push(format!(
                "Варианты региона (без РФ): {}.",
                var_texts
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    if seen_region_opt {
        offer
            .raw_meta
            .insert("digiseller_has_ru_option".into(), Value::Bool(any_ru_opt));
    }
    if !notes.is_empty() {
        let joined = format!("{} {}", notes.join(" "), offer.description);
        offer.description = joined.trim().chars().take(1400).collect();
    }
    true
}

/// Collect offers from Plati.Market via Digiseller Elastic API + legacy `search.ashx` fallback.
pub async fn collect_plati(query: &str, store: &StoreConfig) -> (Vec<Offer>, StoreRunMeta) {
    collect_plati_for_region(query, store, "RU").await
}

pub async fn collect_plati_for_region(
    query: &str,
    store: &StoreConfig,
    account_region: &str,
) -> (Vec<Offer>, StoreRunMeta) {
    let t0 = Instant::now();
    let search_term = canonicalize_search_query(query);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .unwrap_or_default();

    let count = (store.limit * 2).clamp(20, 40).to_string();
    let steam_term = if search_term.to_ascii_lowercase().contains("steam") {
        search_term.clone()
    } else {
        format!("{search_term} Steam")
    };
    let gift_term = if search_term.to_ascii_lowercase().contains("gift") {
        search_term.clone()
    } else {
        format!("{search_term} Steam Gift")
    };

    let fetch_slice = |term: String| {
        let c = client.clone();
        let cnt = count.clone();
        async move {
            let resp = c
                .get(DIGISELLER_ELASTIC_URL)
                .header("Accept", "application/json")
                .query(&[
                    ("ownerId", "plati"),
                    ("productName", term.as_str()),
                    ("currency", "RUB"),
                    ("sortBy", "popular"),
                    ("getProductsRecursive", "true"),
                    ("lang", "ru-RU"),
                    ("page", "1"),
                    ("count", cnt.as_str()),
                ])
                .send()
                .await;
            match resp {
                Ok(r) => {
                    let code = r.status().as_u16();
                    let body = r.text().await.unwrap_or_default();
                    if code != 200 {
                        return (
                            code,
                            Vec::new(),
                            detect_antibot_challenge(Some(code), &body),
                        );
                    }
                    let items = serde_json::from_str::<Value>(&body)
                        .ok()
                        .and_then(|v| v["content"]["items"].as_array().cloned())
                        .unwrap_or_default();
                    (200, items, None)
                }
                Err(e) => (0, Vec::new(), Some(e.to_string())),
            }
        }
    };

    let bare_term = search_term.clone();
    let (r1, r2) = tokio::join!(
        fetch_slice(steam_term.clone()),
        fetch_slice(gift_term.clone())
    );
    let mut elastic_ok = false;
    let mut raw_candidates: HashMap<String, Value> = HashMap::new();
    let mut antibot: Option<StoreRunMeta> = None;
    let mut last_err: Option<String> = None;
    let mut last_status: Option<u16> = None;

    let merge_slice = |(code, items, err): (u16, Vec<Value>, Option<String>),
                       elastic_ok: &mut bool,
                       raw_candidates: &mut HashMap<String, Value>,
                       antibot: &mut Option<StoreRunMeta>,
                       last_err: &mut Option<String>,
                       last_status: &mut Option<u16>| {
        if code == 200 {
            *elastic_ok = true;
            for it in items {
                let pid = it
                    .get("product_id")
                    .map(|v| match v {
                        Value::String(s) => s.trim().to_string(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default();
                if !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) {
                    raw_candidates.entry(pid).or_insert(it);
                }
            }
        } else if let Some(msg) = err {
            if matches!(code, 401 | 403 | 429 | 503) {
                *antibot = Some(StoreRunMeta {
                    store_id: store.id.clone(),
                    store_name: store.name.clone(),
                    kind: store.kind.clone(),
                    status: "blocked_antibot".into(),
                    http_status: Some(code),
                    latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                    offers_count: 0,
                    error_detail: Some(msg),
                });
            } else {
                *last_err = Some(msg);
                if code > 0 {
                    *last_status = Some(code);
                }
            }
        }
    };
    merge_slice(
        r1,
        &mut elastic_ok,
        &mut raw_candidates,
        &mut antibot,
        &mut last_err,
        &mut last_status,
    );
    merge_slice(
        r2,
        &mut elastic_ok,
        &mut raw_candidates,
        &mut antibot,
        &mut last_err,
        &mut last_status,
    );

    // Fallback to bare search_term on Digiseller Elastic when suffixed slices yield no exact clean match
    if elastic_ok && bare_term != steam_term && bare_term != gift_term {
        let has_exact_clean = raw_candidates.values().any(|it| {
            let nr = pick_localized(it.get("name"), "ru-RU");
            let ne = pick_localized(it.get("name"), "en-US");
            let nm = if !nr.is_empty() { &nr } else { &ne };
            !nm.is_empty() && plati_match_rank(&search_term, &nr, &ne).0 == 0
        });
        if !has_exact_clean {
            let r_bare = fetch_slice(bare_term).await;
            merge_slice(
                r_bare,
                &mut elastic_ok,
                &mut raw_candidates,
                &mut antibot,
                &mut last_err,
                &mut last_status,
            );
        }
    }

    if elastic_ok && !raw_candidates.is_empty() {
        let mut pool: Vec<((u8, u8, i64), Offer)> = Vec::new();
        for (pid, it) in raw_candidates {
            let name_ru = pick_localized(it.get("name"), "ru-RU");
            let name_en = pick_localized(it.get("name"), "en-US");
            let name = if !name_ru.is_empty() {
                name_ru.clone()
            } else {
                name_en.clone()
            };
            if name.is_empty() {
                continue;
            }
            let price_rub = it
                .get("price")
                .and_then(|v| {
                    v.as_f64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .map(round2);
            let s_rating = it.get("seller_rating").and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            });
            let n_sold = it
                .get("total_sales")
                .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
            let slug = it
                .get("name_url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .trim_matches('/');
            let url = if !slug.is_empty() {
                format!("https://plati.market/itm/{slug}/{pid}")
            } else {
                format!("https://plati.market/itm/{pid}")
            };
            let rank = plati_match_rank(&search_term, &name_ru, &name_en);
            let price_key = (price_rub.unwrap_or(1e12) * 100.0) as i64;
            let mut raw_meta = HashMap::new();
            raw_meta.insert("digiseller_id".into(), Value::String(pid.clone()));
            raw_meta.insert(
                "name_en".into(),
                Value::String(name_en.chars().take(160).collect()),
            );
            pool.push((
                (rank.0, rank.1, price_key),
                Offer {
                    offer_id: format!("{}:{pid}", store.id),
                    query: query.to_string(),
                    source: store.id.clone(),
                    source_name: store.name.clone(),
                    title: name,
                    price_rub,
                    native_price: price_rub,
                    native_currency: "RUB".into(),
                    url,
                    seller: it
                        .get("seller_name")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    seller_rating: s_rating,
                    num_sold: n_sold,
                    raw_meta,
                    ..Default::default()
                }
                .sanitize_url(),
            ));
        }

        pool.sort_by_key(|(k, _)| *k);
        let mut clean_exact = Vec::new();
        let mut noise = Vec::new();
        for item in pool {
            if item.0 .0 == 0 && hard_prefilter_offer(query, &item.1).is_none() {
                clean_exact.push(item.1);
            } else {
                noise.push(item.1);
            }
        }
        let lim = store.limit.max(1) as usize;
        let enrich_count = clean_exact.len().min(lim);
        let mut tasks = Vec::new();
        for off in clean_exact.iter().take(enrich_count) {
            let pid = off
                .raw_meta
                .get("digiseller_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if pid.is_empty() {
                continue;
            }
            let c = client.clone();
            let reg = account_region.to_string();
            let mut off_clone = off.clone();
            tasks.push(tokio::spawn(async move {
                let _p = digiseller_enrich_sem().acquire().await.ok();
                let url = format!("{DIGISELLER_PRODUCT_URL}/{pid}/data");
                for attempt in 0..2u8 {
                    let res = c
                        .get(&url)
                        .header("Accept", "application/json")
                        .timeout(Duration::from_secs(6))
                        .query(&[("currency", "RUR")])
                        .send()
                        .await;
                    match res {
                        Ok(resp) if resp.status().is_success() => {
                            if let Ok(v) = resp.json::<Value>().await {
                                if let Some(prod) = v.get("product") {
                                    if prod.is_object() {
                                        let avail = apply_digiseller_region_options_for_region(
                                            &mut off_clone,
                                            prod,
                                            &reg,
                                        );
                                        return (off_clone, avail);
                                    }
                                }
                            }
                            return (off_clone, true);
                        }
                        Ok(resp)
                            if (resp.status().as_u16() == 429
                                || resp.status().is_server_error())
                                && attempt == 0 =>
                        {
                            tokio::time::sleep(Duration::from_millis(350)).await;
                        }
                        Err(_) if attempt == 0 => {
                            tokio::time::sleep(Duration::from_millis(350)).await;
                        }
                        _ => break,
                    }
                }
                (off_clone, true)
            }));
        }

        let mut enriched_prefix = Vec::new();
        for t in tasks {
            if let Ok((off, true)) = t.await {
                enriched_prefix.push(off);
            }
        }
        let mut offers = enriched_prefix;
        offers.extend(clean_exact.into_iter().skip(enrich_count));
        offers.extend(noise);
        offers.truncate(lim);

        let count_out = offers.len();
        return (
            offers,
            StoreRunMeta {
                store_id: store.id.clone(),
                store_name: store.name.clone(),
                kind: store.kind.clone(),
                status: if count_out > 0 { "ok" } else { "empty" }.into(),
                http_status: Some(200),
                latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                offers_count: count_out,
                error_detail: None,
            },
        );
    }

    if let Some(meta) = antibot {
        if !elastic_ok {
            return (Vec::new(), meta);
        }
    }

    // Legacy search.ashx fallback
    for base in [
        "https://plati.io/api/search.ashx",
        "https://plati.market/api/search.ashx",
    ] {
        let pagesize = store.limit.max(20).to_string();
        match client
            .get(base)
            .query(&[
                ("query", search_term.as_str()),
                ("pagesize", pagesize.as_str()),
                ("pagenum", "1"),
                ("visibleOnly", "true"),
                ("response", "json"),
            ])
            .send()
            .await
        {
            Ok(resp) => {
                let code = resp.status().as_u16();
                last_status = Some(code);
                let text = resp.text().await.unwrap_or_default();
                if code != 200 {
                    if let Some(m) = detect_antibot_challenge(Some(code), &text) {
                        return (
                            Vec::new(),
                            StoreRunMeta {
                                store_id: store.id.clone(),
                                store_name: store.name.clone(),
                                kind: store.kind.clone(),
                                status: "blocked_antibot".into(),
                                http_status: Some(code),
                                latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                                offers_count: 0,
                                error_detail: Some(m),
                            },
                        );
                    }
                    last_err = Some(format!("HTTP {code}"));
                    continue;
                }
                let items = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v["items"].as_array().cloned())
                    .unwrap_or_default();
                let mut fb_pool = Vec::new();
                for item in items {
                    let id_str = item
                        .get("id")
                        .and_then(|v| match v {
                            Value::String(s) => Some(s.trim().to_string()),
                            Value::Number(n) => Some(n.to_string()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    let name = item
                        .get("name")
                        .or_else(|| item.get("name_eng"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let name_en = item.get("name_eng").and_then(Value::as_str).unwrap_or("");
                    let desc = item
                        .get("description")
                        .or_else(|| item.get("description_eng"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .chars()
                        .take(1400)
                        .collect();
                    let price_rub = item.get("price_rur").and_then(|v| {
                        v.as_f64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    });
                    let url = item
                        .get("url")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("https://plati.market/itm/{id_str}"));
                    let rank = plati_match_rank(&search_term, &name, name_en);
                    fb_pool.push((
                        (rank.0, rank.1, (price_rub.unwrap_or(1e12) * 100.0) as i64),
                        Offer {
                            offer_id: format!("{}:{id_str}", store.id),
                            query: query.to_string(),
                            source: store.id.clone(),
                            source_name: store.name.clone(),
                            title: name,
                            description: desc,
                            price_rub,
                            native_price: price_rub,
                            native_currency: "RUB".into(),
                            url,
                            seller: item
                                .get("seller_name")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            ..Default::default()
                        }
                        .sanitize_url(),
                    ));
                }
                fb_pool.sort_by_key(|(k, _)| *k);
                let offers: Vec<Offer> = fb_pool
                    .into_iter()
                    .take(store.limit.max(1) as usize)
                    .map(|(_, o)| o)
                    .collect();
                let count_out = offers.len();
                if count_out == 0 && base.contains("plati.io") {
                    continue;
                }
                return (
                    offers,
                    StoreRunMeta {
                        store_id: store.id.clone(),
                        store_name: store.name.clone(),
                        kind: store.kind.clone(),
                        status: if count_out > 0 { "ok" } else { "empty" }.into(),
                        http_status: Some(200),
                        latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                        offers_count: count_out,
                        error_detail: None,
                    },
                );
            }
            Err(e) => last_err = Some(e.to_string()),
        }
    }

    (
        Vec::new(),
        StoreRunMeta {
            store_id: store.id.clone(),
            store_name: store.name.clone(),
            kind: store.kind.clone(),
            status: "error".into(),
            http_status: last_status,
            latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
            offers_count: 0,
            error_detail: last_err,
        },
    )
}
