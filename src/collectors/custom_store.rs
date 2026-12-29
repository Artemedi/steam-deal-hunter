//! Single-pass HTML/CSS and JSON custom storefront collectors.
//!
//! Unlike the legacy Python parser that re-serialized and re-parsed HTML per card,
//! this module traverses `scraper::ElementRef` subtrees in place with zero re-parsing.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use md5::{Digest, Md5};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Value;
use url::Url;

use crate::collectors::base::{detect_antibot_challenge, parse_discount, parse_price_and_currency};
use crate::fx::FxConverter;
use crate::matchers::normalize::canonicalize_search_query;
use crate::models::{Offer, StoreConfig, StoreRunMeta};
use crate::security::safe_fetch_url;

const AUTO_CARD_SELECTORS: &[&str] = &[
    "a.catalog-item",
    ".product-item",
    ".product-card",
    ".game-card",
    ".catalog-item",
    ".goods-item",
    ".item-card",
    "article",
];

fn price_text_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:\d[\d\s.,]{0,12}\s*(?:₽|руб\.?|р\.(?:$|[^\p{L}\p{N}_])|₸|тг\.?|тенге|₴|грн\.?|₺|\$|€|USD|EUR|KZT|UAH|RUB|BYN|£|GBP|zł|PLN|CHF)",
            r"|(?:[$€£]|(?:US|CA|AU|R|HK|NT|ARS)\$|CHF)\s*\d[\d\s.,]{0,12})"
        ))
        .unwrap()
    })
}

fn encode_path_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn format_url(template: &str, query: &str) -> String {
    let clean_q = canonicalize_search_query(query);
    if let Some(pos) = template.find("{query}") {
        let in_query_string = template[..pos].contains('?');
        let enc = if in_query_string {
            url::form_urlencoded::byte_serialize(clean_q.as_bytes()).collect::<String>()
        } else {
            encode_path_query(&clean_q)
        };
        template.replace("{query}", &enc)
    } else {
        template.to_string()
    }
}

fn get_nested<'a>(obj: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(obj);
    }
    let mut cur = obj;
    for part in path.split('.') {
        match cur {
            Value::Object(map) => cur = map.get(part)?,
            Value::Array(arr) => {
                let idx: usize = part.parse().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn md5_prefix(input: &str, chars: usize) -> String {
    let mut h = Md5::new();
    h.update(input.as_bytes());
    let hex = format!("{:x}", h.finalize());
    hex[..chars.min(hex.len())].to_string()
}

fn join_http_url(base: &str, href: &str) -> Option<String> {
    let low = href.trim().to_ascii_lowercase();
    if low.starts_with("javascript:")
        || low.starts_with("data:")
        || low.starts_with("vbscript:")
        || low.starts_with("mailto:")
        || low.starts_with("file:")
    {
        return None;
    }
    let resolved = if href.trim().is_empty() {
        base.to_string()
    } else {
        Url::parse(base)
            .and_then(|b| b.join(href.trim()))
            .ok()?
            .to_string()
    };
    let rl = resolved.to_ascii_lowercase();
    (rl.starts_with("http://") || rl.starts_with("https://")).then_some(resolved)
}

/// Collect visible text under `root`, skipping any descendant element matching `skip`.
fn extract_text_excluding<F>(root: ElementRef<'_>, skip: &F, buf: &mut String)
where
    F: Fn(ElementRef<'_>) -> bool,
{
    for child in root.children() {
        match child.value() {
            Node::Text(t) => {
                let s = t.trim();
                if !s.is_empty() {
                    if !buf.is_empty() {
                        buf.push(' ');
                    }
                    buf.push_str(s);
                }
            }
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(child) {
                    if !skip(el) {
                        extract_text_excluding(el, skip, buf);
                    }
                }
            }
            _ => {}
        }
    }
}

fn el_has_class_substr(el: ElementRef<'_>, sub: &str) -> bool {
    el.value()
        .attr("class")
        .is_some_and(|c| c.to_ascii_lowercase().contains(sub))
}

fn el_matches_selector(el: ElementRef<'_>, sel: Option<&Selector>) -> bool {
    sel.is_some_and(|s| s.matches(&el))
}

fn element_full_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_auto_cards<'a>(doc: &'a Html, query: &str) -> Vec<ElementRef<'a>> {
    let pre = price_text_re();
    for sel_str in AUTO_CARD_SELECTORS {
        if let Ok(sel) = Selector::parse(sel_str) {
            let found: Vec<ElementRef<'a>> = doc
                .select(&sel)
                .filter(|el| pre.is_match(&element_full_text(*el)))
                .collect();
            if !found.is_empty() {
                return found;
            }
        }
    }
    let q_first = query
        .split_whitespace()
        .next()
        .map(str::to_lowercase)
        .unwrap_or_default();
    let sel_a = Selector::parse("a[href]").unwrap();
    let mut cards = Vec::new();
    let mut seen = HashSet::new();
    for a in doc.select(&sel_a) {
        let href = a.value().attr("href").unwrap_or("").trim();
        if href.is_empty()
            || href.starts_with('#')
            || href.starts_with("javascript:")
            || href.starts_with("mailto:")
        {
            continue;
        }
        let text = element_full_text(a);
        if text.is_empty() {
            continue;
        }
        let container = if pre.is_match(&text) {
            a
        } else if let Some(parent) = a.parent().and_then(ElementRef::wrap) {
            if element_full_text(parent).chars().count() < 380 {
                parent
            } else {
                continue;
            }
        } else {
            continue;
        };
        if !seen.insert(container.id()) {
            continue;
        }
        let ctext = element_full_text(container);
        if !pre.is_match(&ctext) {
            continue;
        }
        if !q_first.is_empty()
            && !ctext.to_lowercase().contains(&q_first)
            && !href.to_lowercase().contains(&q_first)
        {
            continue;
        }
        cards.push(container);
    }
    cards
}

/// Parse custom HTML storefront markup using single-pass DOM traversal (no re-parsing).
pub fn parse_custom_html(
    html: &str,
    base_url: &str,
    query: &str,
    store: &StoreConfig,
    fx: &FxConverter,
    rates: &HashMap<String, float_type_alias::F64>,
) -> Vec<Offer> {
    let doc = Html::parse_document(html);
    let custom_card_sel = (!store.card_selector.trim().is_empty())
        .then(|| Selector::parse(store.card_selector.trim()).ok())
        .flatten();
    let candidates = match &custom_card_sel {
        Some(sel) => doc.select(sel).collect(),
        None => extract_auto_cards(&doc, query),
    };

    let link_sel = (!store.link_selector.trim().is_empty())
        .then(|| Selector::parse(store.link_selector.trim()).ok())
        .flatten();
    let fallback_a = {
        static S: OnceLock<Selector> = OnceLock::new();
        S.get_or_init(|| Selector::parse("a[href]").unwrap())
    };
    let title_sel = (!store.title_selector.trim().is_empty())
        .then(|| Selector::parse(store.title_selector.trim()).ok())
        .flatten();
    let fallback_title = {
        static S: OnceLock<Selector> = OnceLock::new();
        S.get_or_init(|| {
            Selector::parse("h1, h2, h3, h4, h5, [class*='name'], [class*='title']").unwrap()
        })
    };
    let price_sel = (!store.price_selector.trim().is_empty())
        .then(|| Selector::parse(store.price_selector.trim()).ok())
        .flatten();
    let fallback_price = {
        static S: OnceLock<Selector> = OnceLock::new();
        S.get_or_init(|| Selector::parse("[class*='price'], [class*='cost']").unwrap())
    };
    let desc_sel = (!store.desc_selector.trim().is_empty())
        .then(|| Selector::parse(store.desc_selector.trim()).ok())
        .flatten();
    let img_alt_sel = {
        static S: OnceLock<Selector> = OnceLock::new();
        S.get_or_init(|| Selector::parse("img[alt]").unwrap())
    };

    let mut offers = Vec::new();
    let mut seen_urls = HashSet::new();
    let lim = store.limit.max(1) as usize;

    for node in candidates {
        let title_el = title_sel
            .as_ref()
            .and_then(|s| node.select(s).next())
            .or_else(|| node.select(fallback_title).next());

        let valid_href = |el: ElementRef<'_>| -> Option<String> {
            let h = el.value().attr("href")?.trim();
            let low = h.to_ascii_lowercase();
            if h.is_empty()
                || low.starts_with('#')
                || low.starts_with("javascript:")
                || low.starts_with("mailto:")
            {
                None
            } else {
                Some(h.to_string())
            }
        };

        let link = link_sel
            .as_ref()
            .and_then(|ls| node.select(ls).find(|el| valid_href(*el).is_some()))
            .or_else(|| title_el.filter(|el| valid_href(*el).is_some()))
            .or_else(|| (node.value().name() == "a" && valid_href(node).is_some()).then_some(node))
            .or_else(|| node.select(fallback_a).find(|el| valid_href(*el).is_some()));
        let Some(href) = link.and_then(valid_href) else {
            continue;
        };
        let Some(full_url) = join_http_url(base_url, &href) else {
            continue;
        };
        if !seen_urls.insert(full_url.clone()) {
            continue;
        }

        let mut title = String::new();
        if let Some(te) = title_el {
            let mut buf = String::new();
            extract_text_excluding(
                te,
                &|child| {
                    if desc_sel.is_some() {
                        el_matches_selector(child, desc_sel.as_ref())
                    } else {
                        el_has_class_substr(child, "genre")
                            || el_has_class_substr(child, "activation")
                    }
                },
                &mut buf,
            );
            title = buf.split_whitespace().collect::<Vec<_>>().join(" ");
            if title.is_empty() {
                title = element_full_text(te);
            }
        }
        if title.is_empty() {
            if let Some(l) = link {
                title = element_full_text(l);
            }
        }
        title = title.chars().take(140).collect();
        if title.chars().count() < 2 {
            continue;
        }

        let price_node = price_sel
            .as_ref()
            .and_then(|s| node.select(s).next())
            .or_else(|| node.select(fallback_price).next())
            .unwrap_or(node);
        let mut price_buf = String::new();
        extract_text_excluding(
            price_node,
            &|el| matches!(el.value().name(), "s" | "del" | "strike"),
            &mut price_buf,
        );
        let (native_price, native_curr) =
            parse_price_and_currency(&price_buf, &store.default_currency);
        let price_rub = fx.to_rub(native_price, Some(&native_curr), Some(rates));
        let card_text = element_full_text(node);
        let discount = parse_discount(&card_text);

        let mut desc = String::new();
        if let Some(ref ds) = desc_sel {
            if let Some(del_el) = node.select(ds).next() {
                let mut parts: Vec<String> = del_el
                    .select(img_alt_sel)
                    .filter_map(|img| img.value().attr("alt"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .take(3)
                    .map(str::to_string)
                    .collect();
                let dt = element_full_text(del_el);
                if !dt.is_empty() {
                    parts.push(dt);
                }
                desc = parts.join(" · ");
            }
        }
        if desc.is_empty() {
            let imgs: Vec<&str> = node
                .select(img_alt_sel)
                .filter_map(|img| img.value().attr("alt"))
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != title)
                .take(5)
                .collect();
            if !imgs.is_empty() {
                desc.push_str(&format!("Теги карточки: {}. ", imgs.join(", ")));
            }
            desc.push_str(&card_text.chars().take(350).collect::<String>());
        }

        let uid = md5_prefix(&format!("{}:{full_url}:{title}", store.id), 10);
        let slug = full_url
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/').map(|(_, p)| p))
            .unwrap_or("")
            .chars()
            .take(120)
            .collect();
        let mut raw_meta = HashMap::new();
        raw_meta.insert("slug".into(), Value::String(slug));

        offers.push(
            Offer {
                offer_id: format!("{}:{uid}", store.id),
                query: query.to_string(),
                source: store.id.clone(),
                source_name: store.name.clone(),
                title,
                description: desc.chars().take(700).collect(),
                price_rub,
                native_price,
                native_currency: native_curr,
                discount_percent: discount,
                url: full_url,
                seller: Some(store.name.clone()),
                raw_meta,
                ..Default::default()
            }
            .sanitize_url(),
        );
        if offers.len() >= lim {
            break;
        }
    }
    offers
}

mod float_type_alias {
    pub type F64 = f64;
}

/// Parse custom JSON storefront payload using dot-separated field paths.
pub fn parse_custom_json(
    data: &Value,
    base_url: &str,
    query: &str,
    store: &StoreConfig,
    fx: &FxConverter,
    rates: &HashMap<String, f64>,
) -> Vec<Offer> {
    let mut items_val = if !store.items_path.trim().is_empty() {
        get_nested(data, store.items_path.trim())
    } else {
        Some(data)
    };
    if let Some(Value::Object(map)) = items_val {
        for key in ["items", "results", "data", "products", "games", "content"] {
            if let Some(v) = map.get(key) {
                if v.is_array() {
                    items_val = Some(v);
                    break;
                }
            }
        }
    }
    let Some(Value::Array(items)) = items_val else {
        return Vec::new();
    };

    let lim = store.limit.max(1) as usize;
    let mut offers = Vec::new();
    for (idx, item) in items.iter().take(lim).enumerate() {
        if !item.is_object() {
            continue;
        }
        let title = if !store.title_field.trim().is_empty() {
            get_nested(item, store.title_field.trim())
        } else {
            None
        }
        .or_else(|| item.get("title"))
        .or_else(|| item.get("name"))
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
        .trim()
        .to_string();
        if title.is_empty() {
            continue;
        }

        let mut raw_price = if !store.price_field.trim().is_empty() {
            get_nested(item, store.price_field.trim())
        } else {
            None
        };
        let mut fallback_is_rub = false;
        if raw_price.is_none() {
            for pk in [
                "price_rur",
                "price_rub",
                "price",
                "min_price",
                "final_price",
            ] {
                if item.get(pk).is_some_and(|v| !v.is_null()) {
                    raw_price = item.get(pk);
                    fallback_is_rub = matches!(pk, "price_rur" | "price_rub");
                    break;
                }
            }
        }
        let fallback_curr = if fallback_is_rub {
            "RUB"
        } else {
            store.default_currency.as_str()
        };
        let (native_price, native_curr) = match raw_price {
            Some(Value::String(s)) => parse_price_and_currency(s, fallback_curr),
            Some(Value::Number(n)) => (
                n.as_f64().filter(|&v| v > 0.0),
                if fallback_is_rub {
                    "RUB".to_string()
                } else {
                    item.get("currency")
                        .and_then(Value::as_str)
                        .unwrap_or(&store.default_currency)
                        .to_ascii_uppercase()
                },
            ),
            _ => (None, fallback_curr.to_ascii_uppercase()),
        };
        let price_rub = fx.to_rub(native_price, Some(&native_curr), Some(rates));

        let raw_url = if !store.url_field.trim().is_empty() {
            get_nested(item, store.url_field.trim())
        } else {
            None
        }
        .or_else(|| item.get("url"))
        .or_else(|| item.get("link"))
        .and_then(Value::as_str)
        .unwrap_or("");
        let Some(full_url) = join_http_url(base_url, raw_url) else {
            continue;
        };
        let desc = if !store.desc_field.trim().is_empty() {
            get_nested(item, store.desc_field.trim())
        } else {
            None
        }
        .or_else(|| item.get("description"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .chars()
        .take(900)
        .collect();

        let raw_id: String = item
            .get("id")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .take(48)
            .collect();
        let clean_id = raw_id.trim_matches('_');
        let item_id = if clean_id.is_empty() {
            md5_prefix(&format!("{title}:{idx}"), 8)
        } else {
            clean_id.to_string()
        };
        let seller = item
            .get("seller_name")
            .or_else(|| item.get("seller"))
            .and_then(Value::as_str)
            .unwrap_or(&store.name)
            .to_string();

        offers.push(
            Offer {
                offer_id: format!("{}:{item_id}", store.id),
                query: query.to_string(),
                source: store.id.clone(),
                source_name: store.name.clone(),
                title,
                description: desc,
                price_rub,
                native_price,
                native_currency: native_curr,
                url: full_url,
                seller: Some(seller),
                ..Default::default()
            }
            .sanitize_url(),
        );
    }
    offers
}

/// Fetch and parse a custom HTML or JSON store using SSRF protection.
pub async fn collect_custom_store(
    query: &str,
    store: &StoreConfig,
    fx: &FxConverter,
    rates: &HashMap<String, f64>,
) -> (Vec<Offer>, StoreRunMeta) {
    let t0 = Instant::now();
    let url = format_url(&store.url_template, query);
    let headers: &[(&str, &str)] = if store.kind == "custom_json" {
        &[("Accept", "application/json")]
    } else {
        &[]
    };
    let (code, final_url, _, body) =
        match safe_fetch_url(&url, headers, Duration::from_secs(15), 2_500_000).await {
            Ok(res) => res,
            Err(err) => {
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
                        error_detail: Some(err),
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
    let offers = if store.kind == "custom_json" {
        match serde_json::from_str::<Value>(&body) {
            Ok(data) => parse_custom_json(&data, &final_url, query, store, fx, rates),
            Err(e) => {
                return (
                    Vec::new(),
                    StoreRunMeta {
                        store_id: store.id.clone(),
                        store_name: store.name.clone(),
                        kind: store.kind.clone(),
                        status: "error".into(),
                        http_status: Some(200),
                        latency_ms: latency,
                        offers_count: 0,
                        error_detail: Some(format!("JSONError: {e}")),
                    },
                );
            }
        }
    } else {
        parse_custom_html(&body, &final_url, query, store, fx, rates)
    };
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
            error_detail: (cnt == 0
                && store.card_selector.trim().is_empty()
                && store.items_path.trim().is_empty())
            .then(|| "Карточки товаров не найдены. Укажите CSS-селекторы или JSON-поля.".into()),
        },
    )
}
