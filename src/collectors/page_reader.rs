//! Multi-layer storefront page reader, URL-template inference, and DOM/JSON distiller.

use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::collectors::base::detect_antibot_challenge;
pub use crate::collectors::distill::{distill_html_for_llm, distill_json_for_llm, DistilledPage};
use crate::security::{safe_fetch_url, validate_public_http_url_syntax, MAX_FETCH_BYTES};

const SEARCH_PARAM_KEYS: &[&str] = &[
    "q",
    "query",
    "search",
    "term",
    "name",
    "s",
    "keyword",
    "keywords",
    "productname",
];

/// Infer `(url_template, fetch_url, effective_query)` without ever modifying scheme or hostname.
///
/// ```
/// use steam_deal_hunter::collectors::page_reader::infer_url_template_and_query;
/// let (t, _, q) = infer_url_template_and_query("https://shop.example/search?q=Elden+Ring", "Terraria");
/// assert_eq!(t, "https://shop.example/search?q={query}");
/// assert_eq!(q, "Elden Ring");
/// let (t2, _, _) = infer_url_template_and_query("https://terraria.shop/games/terraria", "Terraria");
/// assert!(t2.starts_with("https://terraria.shop/"));
/// ```
pub fn infer_url_template_and_query(
    url_input: &str,
    sample_query: &str,
) -> (String, String, String) {
    let raw = url_input.trim();
    let q = {
        let s = sample_query.trim();
        if s.is_empty() { "Terraria" } else { s }.to_string()
    };
    if raw.is_empty() {
        return (String::new(), String::new(), q);
    }
    if raw.contains("{query}") {
        let enc: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
        return (raw.to_string(), raw.replace("{query}", &enc), q);
    }
    let Ok(parsed) = Url::parse(raw) else {
        return (raw.to_string(), raw.to_string(), q);
    };

    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    for (idx, (k, v)) in pairs.iter().enumerate() {
        if SEARCH_PARAM_KEYS.contains(&k.to_ascii_lowercase().as_str()) && !v.trim().is_empty() {
            let mut parts = Vec::with_capacity(pairs.len());
            for (j, (pk, pv)) in pairs.iter().enumerate() {
                if j == idx {
                    let ek: String = url::form_urlencoded::byte_serialize(pk.as_bytes()).collect();
                    parts.push(format!("{ek}={{query}}"));
                } else {
                    let ek: String = url::form_urlencoded::byte_serialize(pk.as_bytes()).collect();
                    let ev: String = url::form_urlencoded::byte_serialize(pv.as_bytes()).collect();
                    parts.push(format!("{ek}={ev}"));
                }
            }
            let mut tmpl = parsed.clone();
            tmpl.set_query(Some(&parts.join("&")));
            return (tmpl.to_string(), raw.to_string(), v.trim().to_string());
        }
    }

    let q_plus: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
    let q_pct = q_plus.replace('+', "%20");
    for variant in [q_plus.as_str(), q_pct.as_str(), q.as_str()] {
        if variant.is_empty() {
            continue;
        }
        let pat = match Regex::new(&format!("(?i){}", regex::escape(variant))) {
            Ok(r) => r,
            Err(_) => continue,
        };
        if !parsed.path().is_empty() && pat.is_match(parsed.path()) {
            let new_path = pat.replace(parsed.path(), "{query}").into_owned();
            let mut tmpl = parsed.clone();
            tmpl.set_path(&new_path);
            let s = tmpl.to_string().replace("%7Bquery%7D", "{query}");
            return (s, raw.to_string(), q.clone());
        }
        if let Some(qry) = parsed.query() {
            if pat.is_match(qry) {
                let new_q = pat.replace(qry, "{query}").into_owned();
                let mut tmpl = parsed.clone();
                tmpl.set_query(Some(&new_q));
                let s = tmpl.to_string().replace("%7Bquery%7D", "{query}");
                return (s, raw.to_string(), q.clone());
            }
        }
    }
    (raw.to_string(), raw.to_string(), q)
}

/// Result returned by [`read_store_page`].
pub struct PageReadResult {
    pub ok: bool,
    pub layer_used: String,
    pub status_code: Option<u16>,
    pub final_url: String,
    pub url_template: String,
    pub sample_query: String,
    pub raw_body: String,
    pub distilled: Option<DistilledPage>,
    pub antibot_marker: Option<String>,
    pub error: Option<String>,
    pub notes: Vec<String>,
    pub latency_ms: f64,
}

/// Multi-layer storefront page reader with SSRF guard, anti-bot stop, and optional SPA Reader fallback.
pub async fn read_store_page(
    url_input: &str,
    sample_query: &str,
    raw_content: Option<&str>,
    use_reader_fallback: bool,
) -> PageReadResult {
    let t0 = Instant::now();
    let (url_template, fetch_url, eff_query) =
        infer_url_template_and_query(url_input, sample_query);

    if let Some(raw) = raw_content.map(str::trim).filter(|s| !s.is_empty()) {
        let body: String = raw.chars().take(MAX_FETCH_BYTES).collect();
        let base = if fetch_url.is_empty() {
            "https://custom-store.example/".to_string()
        } else {
            fetch_url
        };
        let distilled = match serde_json::from_str::<Value>(&body) {
            Ok(v) => distill_json_for_llm(&v, &base),
            Err(_) => distill_html_for_llm(&body, &base),
        };
        return PageReadResult {
            ok: true,
            layer_used: "pasted_content".into(),
            status_code: Some(200),
            final_url: base,
            url_template: if url_template.is_empty() {
                "https://example.com/search?q={query}".into()
            } else {
                url_template
            },
            sample_query: eff_query,
            raw_body: body,
            distilled: Some(distilled),
            antibot_marker: None,
            error: None,
            notes: vec!["Анализ выполнен по вставленному коду страницы/JSON.".into()],
            latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
        };
    }

    if fetch_url.is_empty() {
        return PageReadResult {
            ok: false,
            layer_used: "direct_httpx".into(),
            status_code: None,
            final_url: String::new(),
            url_template: String::new(),
            sample_query: eff_query,
            raw_body: String::new(),
            distilled: None,
            antibot_marker: None,
            error: Some(
                "Укажите URL страницы поиска магазина (или вставьте HTML/JSON вручную).".into(),
            ),
            notes: Vec::new(),
            latency_ms: 0.0,
        };
    }

    if let Err(e) = validate_public_http_url_syntax(&fetch_url) {
        return PageReadResult {
            ok: false,
            layer_used: "direct_httpx".into(),
            status_code: None,
            final_url: fetch_url,
            url_template,
            sample_query: eff_query,
            raw_body: String::new(),
            distilled: None,
            antibot_marker: None,
            error: Some(e.to_string()),
            notes: Vec::new(),
            latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
        };
    }

    let mut notes = Vec::new();
    if !url_template.is_empty() && !url_template.contains("{query}") {
        notes.push(
            "В URL не найден параметр поиска ({query}) — при поиске будет открываться одна и та же страница. Укажите URL страницы поиска или подставьте {query} вручную."
                .into(),
        );
    }
    let fetch_res = safe_fetch_url(
        &fetch_url,
        &[("Accept", "text/html,application/json;q=0.9,*/*;q=0.8")],
        Duration::from_secs(16),
        MAX_FETCH_BYTES,
    )
    .await;

    let (code, final_url, ctype, body) = match fetch_res {
        Ok(res) => res,
        Err(err) => {
            return PageReadResult {
                ok: false,
                layer_used: "direct_httpx".into(),
                status_code: None,
                final_url: fetch_url,
                url_template,
                sample_query: eff_query,
                raw_body: String::new(),
                distilled: None,
                antibot_marker: None,
                error: Some(err),
                notes,
                latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
            };
        }
    };

    if let Some(marker) = detect_antibot_challenge(Some(code), &body) {
        return PageReadResult {
            ok: false,
            layer_used: "direct_httpx".into(),
            status_code: Some(code),
            final_url,
            url_template,
            sample_query: eff_query,
            raw_body: String::new(),
            distilled: None,
            antibot_marker: Some(marker.clone()),
            error: Some(format!(
                "Площадка защищена антибот-шлюзом ({marker}). Автоматический обход отключён. Вы можете открыть поиск площадки в обычном браузере и вставить HTML/JSON в поле ручного анализа ниже."
            )),
            notes,
            latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
        };
    }

    let mut distilled_opt = None;
    if code == 200 && !body.trim().is_empty() {
        let stripped = body.trim_start();
        if ctype.to_ascii_lowercase().contains("json")
            || stripped.starts_with('{')
            || stripped.starts_with('[')
        {
            if let Ok(v) = serde_json::from_str::<Value>(&body) {
                notes.push("Обнаружен JSON-ответ напрямую.".into());
                return PageReadResult {
                    ok: true,
                    layer_used: "direct_httpx".into(),
                    status_code: Some(code),
                    final_url: final_url.clone(),
                    url_template,
                    sample_query: eff_query,
                    raw_body: body,
                    distilled: Some(distill_json_for_llm(&v, &final_url)),
                    antibot_marker: None,
                    error: None,
                    notes,
                    latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                };
            }
        }
        let d = distill_html_for_llm(&body, &final_url);
        let needs_js = d.is_empty_spa_shell || d.candidate_groups.is_empty();
        if !needs_js {
            notes.push("Страница успешно прочитана прямым HTTP-запросом.".into());
            return PageReadResult {
                ok: true,
                layer_used: "direct_httpx".into(),
                status_code: Some(code),
                final_url,
                url_template,
                sample_query: eff_query,
                raw_body: body,
                distilled: Some(d),
                antibot_marker: None,
                error: None,
                notes,
                latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
            };
        }
        if d.is_empty_spa_shell {
            notes.push(
                "Прямой HTML содержит пустую оболочку SPA или скелетоны загрузки (клиентский JS-рендер)."
                    .into(),
            );
        } else {
            notes.push(
                "В исходном HTML не найдены карточки товаров с ценами (возможно, каталог подгружается через JS/AJAX). Попробуйте Reader-прослойку, URL JSON API из Network (DevTools) или ручную вставку HTML/JSON."
                    .into(),
            );
        }
        distilled_opt = Some(d);
    }

    if use_reader_fallback
        && distilled_opt
            .as_ref()
            .is_some_and(|d| d.is_empty_spa_shell || d.candidate_groups.is_empty())
    {
        let reader_url = format!("https://r.jina.ai/{fetch_url}");
        if let Ok((rc, _, _, rb)) = safe_fetch_url(
            &reader_url,
            &[("X-Return-Format", "html"), ("Accept", "text/html")],
            Duration::from_secs(16),
            MAX_FETCH_BYTES,
        )
        .await
        {
            if rc == 200
                && !rb.trim().is_empty()
                && detect_antibot_challenge(Some(rc), &rb).is_none()
            {
                let rd = distill_html_for_llm(&rb, &final_url);
                notes.push(
                    "Использована Reader-прослойка (JS-рендер HTML) для анализа структуры.".into(),
                );
                return PageReadResult {
                    ok: true,
                    layer_used: "jina_reader".into(),
                    status_code: Some(rc),
                    final_url,
                    url_template,
                    sample_query: eff_query,
                    raw_body: rb,
                    distilled: Some(rd),
                    antibot_marker: None,
                    error: None,
                    notes,
                    latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                };
            }
        }
        notes.push("Reader-прослойка недоступна.".into());
    }

    if distilled_opt.is_some() {
        return PageReadResult {
            ok: true,
            layer_used: "direct_httpx".into(),
            status_code: Some(code),
            final_url,
            url_template,
            sample_query: eff_query,
            raw_body: body,
            distilled: distilled_opt,
            antibot_marker: None,
            error: None,
            notes,
            latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
        };
    }

    PageReadResult {
        ok: false,
        layer_used: "direct_httpx".into(),
        status_code: Some(code),
        final_url,
        url_template,
        sample_query: eff_query,
        raw_body: String::new(),
        distilled: None,
        antibot_marker: None,
        error: Some(format!("HTTP {code}: не удалось прочитать страницу.")),
        notes,
        latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
    }
}
