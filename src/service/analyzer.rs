//! AI-assisted storefront structure analyzer with deterministic DOM self-healing fallback.

use std::collections::HashSet;
use std::time::Instant;

use serde_json::{json, Value};

use crate::collectors::custom_store::{parse_custom_html, parse_custom_json};
use crate::collectors::page_reader::read_store_page;
use crate::matchers::llm::{is_local_url, sanitize_prompt_text};
use crate::models::{Offer, StoreConfig};
use crate::service::DealHunterService;

impl DealHunterService {
    /// Fetch (or accept pasted) storefront markup, suggest CSS/JSON extraction fields,
    /// dry-run against the live DOM, and self-heal back to heuristics if LLM extracts 0 prices.
    pub async fn analyze_store_page(
        &self,
        url: &str,
        query: &str,
        raw_content: Option<&str>,
        use_reader_fallback: bool,
    ) -> Value {
        let t0 = Instant::now();
        let page = read_store_page(url, query, raw_content, use_reader_fallback).await;
        let Some(distilled) = page.distilled.clone() else {
            return json!({
                "ok": false,
                "layer_used": page.layer_used,
                "status_code": page.status_code,
                "antibot_marker": page.antibot_marker,
                "error": page.error.unwrap_or_else(|| "Не удалось прочитать страницу площадки.".into()),
                "notes": page.notes,
                "latency_ms": (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
            });
        };

        let raw_settings = self.db.get_raw_settings();
        let has_llm = !raw_settings.api_key.is_empty() || is_local_url(&raw_settings.api_base_url);
        let digest = json!({
            "url_template": page.url_template,
            "sample_query": page.sample_query,
            "detected_kind": distilled.detected_kind,
            "site_title": distilled.site_title,
            "detected_currency": distilled.detected_currency,
            "candidate_groups": distilled.candidate_groups,
            "json_sample": distilled.json_sample,
            "dom_excerpt": if distilled.candidate_groups.is_empty() { distilled.dom_excerpt.clone() } else { String::new() },
        });

        let mut notes = page.notes;
        let mut source_engine = "heuristic".to_string();
        let mut model_used = String::new();
        let mut explanation =
            "Конфигурация подобрана структурным анализатором DOM/JSON.".to_string();
        let mut confidence = "medium".to_string();
        let mut chosen = distilled.heuristic_config.clone();

        if has_llm {
            let (cfg_opt, used, err_opt) = self
                .openrouter
                .suggest_store_config(
                    &digest,
                    &raw_settings.api_key,
                    &raw_settings.model,
                    raw_settings.free_only,
                    &raw_settings.api_base_url,
                )
                .await;
            if let Some(llm_cfg) = cfg_opt {
                source_engine = "llm".into();
                model_used = used;
                confidence = llm_cfg
                    .get("confidence")
                    .and_then(Value::as_str)
                    .unwrap_or("high")
                    .into();
                explanation = sanitize_prompt_text(
                    llm_cfg
                        .get("explanation")
                        .and_then(Value::as_str)
                        .unwrap_or("Селекторы определены ИИ-моделью."),
                    240,
                );
                chosen = llm_cfg;
            } else {
                notes.push(format!(
                    "LLM не ответила ({}) — применён локальный DOM-анализатор.",
                    err_opt.unwrap_or_else(|| "ошибка".into())
                ));
            }
        } else {
            notes.push("API-ключ ИИ не задан — селекторы подобраны встроенным структурным анализатором DOM/JSON.".into());
        }

        let builtin_ids: HashSet<String> = self
            .db
            .list_stores()
            .into_iter()
            .filter(|s| s.is_builtin)
            .map(|s| s.id)
            .collect();

        let build_store = |cfg: &Value, eng: &str| {
            let raw_name = cfg
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Custom Store")
                .trim()
                .chars()
                .take(40)
                .collect::<String>();
            let mut slug: String = raw_name
                .to_lowercase()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            slug = slug.trim_matches('_').to_string();
            if slug.is_empty() {
                slug = "custom_store".into();
            }
            if builtin_ids.contains(&slug) {
                slug = format!("custom_{slug}");
            }
            let curr = cfg
                .get("default_currency")
                .and_then(Value::as_str)
                .unwrap_or(&distilled.detected_currency)
                .to_ascii_uppercase();
            let valid_curr =
                if matches!(curr.as_str(), "RUB" | "KZT" | "UAH" | "TRY" | "USD" | "EUR") {
                    curr
                } else {
                    "RUB".into()
                };
            let get_s = |k: &str| {
                cfg.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            StoreConfig {
                id: slug,
                name: raw_name,
                kind: if cfg.get("kind").and_then(Value::as_str) == Some("custom_json") {
                    "custom_json".into()
                } else {
                    "custom_html".into()
                },
                enabled: true,
                is_builtin: false,
                url_template: if page.url_template.is_empty() {
                    "https://example.com/search?q={query}".into()
                } else {
                    page.url_template.clone()
                },
                default_currency: valid_curr,
                limit: 12,
                card_selector: get_s("card_selector"),
                title_selector: get_s("title_selector"),
                price_selector: get_s("price_selector"),
                link_selector: get_s("link_selector"),
                desc_selector: get_s("desc_selector"),
                items_path: get_s("items_path"),
                title_field: get_s("title_field"),
                price_field: get_s("price_field"),
                url_field: get_s("url_field"),
                desc_field: get_s("desc_field"),
                notes: format!("Автонастройка ({eng})"),
            }
        };

        let (rates, _) = self.fx.get_rates().await;
        let dry_run = |st: &StoreConfig| -> Vec<Offer> {
            if st.kind == "custom_json" {
                serde_json::from_str::<Value>(&page.raw_body)
                    .map(|v| {
                        parse_custom_json(
                            &v,
                            &page.final_url,
                            &page.sample_query,
                            st,
                            &self.fx,
                            &rates,
                        )
                    })
                    .unwrap_or_default()
            } else {
                parse_custom_html(
                    &page.raw_body,
                    &page.final_url,
                    &page.sample_query,
                    st,
                    &self.fx,
                    &rates,
                )
            }
        };

        let mut candidate = build_store(&chosen, &source_engine);
        let mut preview = dry_run(&candidate);
        let priced = preview
            .iter()
            .filter(|o| o.price_rub.is_some_and(|p| p > 0.0))
            .count();
        if priced == 0 && source_engine == "llm" {
            let heur_st = build_store(&distilled.heuristic_config, "llm+heuristic_fallback");
            let heur_prev = dry_run(&heur_st);
            let heur_priced = heur_prev
                .iter()
                .filter(|o| o.price_rub.is_some_and(|p| p > 0.0))
                .count();
            if heur_priced > 0 {
                candidate = heur_st;
                preview = heur_prev;
                source_engine = "llm+heuristic_fallback".into();
                notes.push("Селекторы ИИ не извлекли цены на живом DOM — автоматически применены проверенные селекторы карточки.".into());
            }
        }

        let total_ext = preview.len();
        json!({
            "ok": true,
            "source_engine": source_engine,
            "model_used": model_used,
            "confidence": confidence,
            "explanation": explanation,
            "layer_used": page.layer_used,
            "url_template": candidate.url_template,
            "final_url": page.final_url,
            "sample_query": page.sample_query,
            "suggested_store": candidate,
            "offers_extracted": total_ext,
            "sample_offers": preview.into_iter().take(8).collect::<Vec<_>>(),
            "notes": notes,
            "latency_ms": (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
        })
    }
}
