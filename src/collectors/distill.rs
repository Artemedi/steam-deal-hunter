//! HTML and JSON storefront page distillers for LLM-assisted selector detection.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{json, Value};
use url::Url;

use crate::collectors::base::parse_price_and_currency;

fn price_hint_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\d[\d\s.,]{0,12}\s*(?:₽|руб\.?|rur|rub|₸|kzt|₴|uah|₺|try|\$|usd|€|eur|£|gbp|zł|pln|chf)|(?:₽|₸|₴|₺|\$|€|£|\b(?:usd|eur|rub|rur|kzt|uah|try|gbp|pln|chf))\s*\d[\d\s.,]{0,12})",
        )
        .unwrap()
    })
}

fn strip_noise_tags(snippet: &str, max_chars: usize) -> String {
    static NOISE_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();
    let no_noise = NOISE_RE
        .get_or_init(|| {
            Regex::new(r"(?is)<(?:script|style|svg|noscript)\b[^>]*>.*?</(?:script|style|svg|noscript)>|<!--.*?-->").unwrap()
        })
        .replace_all(snippet, " ");
    let compact = WS_RE
        .get_or_init(|| Regex::new(r"\s{2,}").unwrap())
        .replace_all(&no_noise, " ");
    compact.trim().chars().take(max_chars).collect()
}

fn is_valid_unescaped_css_class(c: &str) -> bool {
    let bytes = c.as_bytes();
    if bytes.len() < 2 || bytes.len() > 48 {
        return false;
    }
    let valid_start = match bytes[0] {
        b'a'..=b'z' | b'A'..=b'Z' | b'_' => true,
        b'-' => matches!(bytes.get(1), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'-')),
        _ => false,
    };
    valid_start
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
}

fn css_token(el: ElementRef<'_>) -> String {
    let tag = el.value().name();
    if let Some(cls) = el.value().attr("class") {
        for c in cls.split_whitespace() {
            if is_valid_unescaped_css_class(c)
                && !matches!(
                    c,
                    "active"
                        | "hover"
                        | "focus"
                        | "selected"
                        | "first"
                        | "last"
                        | "odd"
                        | "even"
                        | "flex"
                        | "grid"
                )
                && !c.starts_with("col-")
                && !c.starts_with("p-")
                && !c.starts_with("m-")
            {
                let cand = format!("{tag}.{c}");
                if Selector::parse(&cand).is_ok() {
                    return cand;
                }
            }
        }
    }
    tag.to_string()
}

fn find_json_arrays(obj: &Value, prefix: &str, depth: usize, out: &mut Vec<(String, Vec<Value>)>) {
    if depth > 4 {
        return;
    }
    match obj {
        Value::Array(arr) => {
            let dicts: Vec<Value> = arr.iter().filter(|v| v.is_object()).cloned().collect();
            if !dicts.is_empty() {
                out.push((prefix.to_string(), dicts));
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                let sub = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                find_json_arrays(v, &sub, depth + 1, out);
            }
        }
        _ => {}
    }
}

fn brand_from_url(base_url: &str) -> String {
    let host = Url::parse(base_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "store".into())
        .replace("www.", "");
    let brand = host.split('.').next().unwrap_or("Store");
    let mut c = brand.chars();
    match c.next() {
        Some(f) => format!("{}{}", f.to_uppercase(), c.as_str()),
        None => "Store".into(),
    }
}

/// Distilled storefront page metadata handed to the LLM or heuristic analyzer.
#[derive(Debug, Clone)]
pub struct DistilledPage {
    pub detected_kind: String,
    pub site_title: String,
    pub detected_currency: String,
    pub candidate_groups: Vec<Value>,
    pub json_sample: Option<Value>,
    pub dom_excerpt: String,
    pub heuristic_config: Value,
    pub is_empty_spa_shell: bool,
}

/// Distill a JSON API payload into field-path guesses.
pub fn distill_json_for_llm(data: &Value, base_url: &str) -> DistilledPage {
    let brand_cap = brand_from_url(base_url);
    let mut arrays = Vec::new();
    find_json_arrays(data, "", 0, &mut arrays);
    arrays.sort_by_key(|(_, list)| {
        let mut score = list.len().min(20) as i32;
        if let Some(Value::Object(map)) = list.first() {
            if map.keys().any(|k| {
                matches!(
                    k.to_ascii_lowercase().as_str(),
                    "title" | "name" | "product_name" | "game_name"
                )
            }) {
                score += 30;
            }
            if map.keys().any(|k| {
                matches!(
                    k.to_ascii_lowercase().as_str(),
                    "price"
                        | "price_rub"
                        | "price_rur"
                        | "final_price"
                        | "min_price"
                        | "cost"
                        | "amount"
                )
            }) {
                score += 30;
            }
            if map.keys().any(|k| {
                matches!(
                    k.to_ascii_lowercase().as_str(),
                    "url" | "link" | "href" | "slug" | "id"
                )
            }) {
                score += 15;
            }
        }
        -score
    });
    let (best_path, best_items) = arrays.into_iter().next().unwrap_or_default();
    let mut title_f = "";
    let mut price_f = "";
    let mut url_f = "";
    let mut desc_f = "";
    let mut curr = "RUB".to_string();
    if let Some(Value::Object(first)) = best_items.first() {
        for k in ["title", "name", "product_name", "caption"] {
            if first.contains_key(k) {
                title_f = k;
                break;
            }
        }
        for k in [
            "price_rur",
            "price_rub",
            "price",
            "final_price",
            "min_price",
            "cost",
        ] {
            if let Some(v) = first.get(k) {
                price_f = k;
                if let Some(s) = v.as_str() {
                    curr = parse_price_and_currency(s, "RUB").1;
                }
                break;
            }
        }
        if let Some(c) = first.get("currency").and_then(Value::as_str) {
            let cu = c.to_ascii_uppercase();
            if crate::models::SUPPORTED_CURRENCIES.contains(&cu.as_str()) {
                curr = cu;
            }
        }
        for k in ["url", "link", "href", "permalink"] {
            if first.contains_key(k) {
                url_f = k;
                break;
            }
        }
        for k in ["description", "desc", "info", "subtitle"] {
            if first.contains_key(k) {
                desc_f = k;
                break;
            }
        }
    }
    DistilledPage {
        detected_kind: "custom_json".into(),
        site_title: brand_cap.clone(),
        detected_currency: curr.clone(),
        candidate_groups: Vec::new(),
        json_sample: Some(json!({
            "detected_array_path": best_path,
            "total_items_in_array": best_items.len(),
            "sample_items": best_items.into_iter().take(2).collect::<Vec<_>>(),
        })),
        dom_excerpt: String::new(),
        heuristic_config: json!({
            "kind": "custom_json",
            "name": brand_cap,
            "default_currency": curr,
            "items_path": best_path,
            "title_field": title_f,
            "price_field": price_f,
            "url_field": url_f,
            "desc_field": desc_f,
        }),
        is_empty_spa_shell: false,
    }
}

/// Distill HTML markup into ranked repeating product-card selector candidates.
pub fn distill_html_for_llm(html: &str, base_url: &str) -> DistilledPage {
    let doc = Html::parse_document(html);
    let brand_cap = brand_from_url(base_url);
    let sel_title = Selector::parse("title").unwrap();
    let site_title = doc
        .select(&sel_title)
        .next()
        .map(|el| {
            el.text()
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .chars()
                .take(100)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| brand_cap.clone());

    let sel_all = Selector::parse("a, article, div, li, tr").unwrap();
    let sel_a = Selector::parse("a[href]").unwrap();
    let sel_t_guess =
        Selector::parse("h1, h2, h3, h4, h5, h6, [class*='name'], [class*='title']").unwrap();
    let sel_p_guess =
        Selector::parse("[class*='price'], [class*='cost'], [class*='amount'], [data-price]")
            .unwrap();
    let sel_d_guess = Selector::parse(
        "[class*='info'], [class*='desc'], [class*='platform'], [class*='region'], [class*='tag']",
    )
    .unwrap();
    let pre = price_hint_re();

    let mut buckets: HashMap<String, Vec<ElementRef<'_>>> = HashMap::new();
    for el in doc.select(&sel_all) {
        let has_cls = el
            .value()
            .attr("class")
            .is_some_and(|c| !c.trim().is_empty());
        if !has_cls && !matches!(el.value().name(), "article" | "tr") {
            continue;
        }
        let txt = el
            .text()
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let tlen = txt.chars().count();
        if !(6..=650).contains(&tlen) || !pre.is_match(&txt) {
            continue;
        }
        let has_link = (el.value().name() == "a" && el.value().attr("href").is_some())
            || el.select(&sel_a).next().is_some();
        if !has_link {
            continue;
        }
        let sig = css_token(el);
        if matches!(sig.as_str(), "div" | "li" | "a") {
            continue;
        }
        buckets.entry(sig).or_default().push(el);
    }

    let mut ranked = Vec::new();
    for (sig, nodes) in buckets {
        let sample = nodes[0];
        let title_sel = sample
            .select(&sel_t_guess)
            .find(|c| {
                let t = c.text().collect::<Vec<_>>().join(" ").trim().to_string();
                let l = t.chars().count();
                (2..=140).contains(&l) && !pre.is_match(&t)
            })
            .map(css_token)
            .unwrap_or_default();
        let mut price_sel = String::new();
        let mut bucket_curr = "RUB".to_string();
        for c in sample.select(&sel_p_guess) {
            let t = c.text().collect::<Vec<_>>().join(" ");
            let (v, curr) = parse_price_and_currency(&t, "RUB");
            if v.is_some() {
                price_sel = css_token(c);
                bucket_curr = curr;
                break;
            }
        }
        let link_sel = if sample.value().name() != "a" {
            sample
                .select(&sel_a)
                .next()
                .map(css_token)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let desc_sel = sample
            .select(&sel_d_guess)
            .map(css_token)
            .find(|tok| *tok != title_sel && *tok != price_sel)
            .unwrap_or_default();
        let mut score = (nodes.len() * 4) as i32
            + if !title_sel.is_empty() { 15 } else { 0 }
            + if !price_sel.is_empty() { 20 } else { 0 };
        let sl = sig.to_ascii_lowercase();
        if [
            "item", "card", "product", "game", "good", "lot", "offer", "row",
        ]
        .iter()
        .any(|k| sl.contains(k))
        {
            score += 18;
        }
        let samples_html: Vec<String> = nodes
            .iter()
            .take(2)
            .map(|n| n.html().chars().take(680).collect())
            .collect();
        ranked.push((
            -score,
            bucket_curr,
            json!({
                "card_selector": sig,
                "count": nodes.len(),
                "score": score,
                "guessed_title_selector": title_sel,
                "guessed_price_selector": price_sel,
                "guessed_link_selector": link_sel,
                "guessed_desc_selector": desc_sel,
                "samples_html": samples_html,
            }),
        ));
    }
    ranked.sort_by_key(|(s, _, _)| *s);
    let detected_curr = ranked
        .first()
        .map(|(_, c, _)| c.clone())
        .unwrap_or_else(|| "RUB".to_string());
    let top: Vec<Value> = ranked.into_iter().take(4).map(|(_, _, v)| v).collect();

    let heur = if let Some(best) = top.first() {
        json!({
            "kind": "custom_html",
            "name": brand_cap,
            "default_currency": detected_curr,
            "card_selector": best["card_selector"],
            "title_selector": best["guessed_title_selector"],
            "price_selector": best["guessed_price_selector"],
            "link_selector": best["guessed_link_selector"],
            "desc_selector": best["guessed_desc_selector"],
        })
    } else {
        json!({
            "kind": "custom_html",
            "name": brand_cap,
            "default_currency": detected_curr,
            "card_selector": "",
            "title_selector": "",
            "price_selector": "",
            "link_selector": "",
            "desc_selector": "",
        })
    };

    let body_text_len = doc
        .select(&Selector::parse("body").unwrap())
        .next()
        .map(|b| {
            b.text()
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .chars()
                .count()
        })
        .unwrap_or(0);
    static SPA_RE: OnceLock<Regex> = OnceLock::new();
    static SKELETON_RE: OnceLock<Regex> = OnceLock::new();
    let is_spa = top.is_empty()
        && ((body_text_len < 420
            && SPA_RE
                .get_or_init(|| Regex::new(r#"(?i)id=["'](?:app|root|__next|__nuxt)["']"#).unwrap())
                .is_match(html))
            || SKELETON_RE
                .get_or_init(|| {
                    Regex::new(
                        r#"(?i)class=["'][^"']*(?:price[^"']*(?:placeholder|skeleton)|(?:placeholder|skeleton)[^"']*price|product-skeleton|card-skeleton)[^"']*["']"#,
                    )
                    .unwrap()
                })
                .is_match(html));

    let main_sel = Selector::parse(
        "main, [role='main'], #content, .content, .catalog, .catalog-content, .search-results, body",
    )
    .unwrap();
    let dom_excerpt = doc
        .select(&main_sel)
        .next()
        .map(|el| strip_noise_tags(&el.html(), 2400))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| strip_noise_tags(html, 2400));

    DistilledPage {
        detected_kind: "custom_html".into(),
        site_title,
        detected_currency: detected_curr,
        candidate_groups: top,
        json_sample: None,
        dom_excerpt,
        heuristic_config: heur,
        is_empty_spa_shell: is_spa,
    }
}
