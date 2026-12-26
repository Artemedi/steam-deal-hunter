//! Search orchestration, prompt-injection post-guards, anomaly guard, and store analyzer.

pub mod analyzer;
pub mod baseline;

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use chrono::Utc;
use regex::Regex;
use serde_json::{json, Value};

use crate::collectors::builtins::{collect_antibot_probe, collect_igrovoy_rt, collect_iwillplay};
use crate::collectors::custom_store::collect_custom_store;
use crate::collectors::plati::collect_plati;
use crate::collectors::steam_history::SteamHistoryClient;
use crate::collectors::steam_store::{fetch_steam_regional_prices, DEFAULT_REGIONS};
use crate::db::Database;
use crate::fx::FxConverter;
use crate::logging::{log_msg, LogLevel};
use crate::matchers::llm::{is_local_url, sanitize_log, OpenRouterClient};
use crate::matchers::normalize::canonicalize_search_query;
use crate::matchers::rules::{
    account_body_re, account_region_to_cc, bonus_footer_re, evaluate_offer_deterministic,
    expand_custom_regions, find_matching_accounts, hard_prefilter_offer,
    is_offer_compatible_with_account, non_steam_body_line_re, query_targets_dlc, steam_positive_re,
    strict_non_game_addon_re,
};
use crate::models::{
    round1, EvaluatedOffer, Offer, OfferVerdict, SearchRequest, SearchResponse, SteamRegionalPrice,
    StoreConfig, StoreRunMeta,
};
use crate::service::baseline::compute_steam_baseline;

/// Main application service owning database, LLM client, FX converter, and Steam history cache.
#[derive(Clone)]
pub struct DealHunterService {
    pub db: Database,
    pub openrouter: OpenRouterClient,
    pub fx: FxConverter,
    pub history: SteamHistoryClient,
}

impl DealHunterService {
    /// Create a new service instance with isolated cooldown/semaphore state.
    pub fn new(db: Database, openrouter: OpenRouterClient, fx: FxConverter) -> Self {
        Self {
            db,
            openrouter,
            fx,
            history: SteamHistoryClient::new(),
        }
    }

    /// Execute one store collector bounded by a 20-second timeout.
    pub async fn run_store(
        &self,
        query: &str,
        store: &StoreConfig,
        rates: &HashMap<String, f64>,
    ) -> (Vec<Offer>, StoreRunMeta, Vec<SteamRegionalPrice>) {
        let t0 = Instant::now();
        let fut = async {
            match store.kind.as_str() {
                "builtin_steam" => {
                    let mut regions: Vec<String> =
                        DEFAULT_REGIONS.iter().map(|s| s.to_string()).collect();
                    for acc in self.db.list_accounts() {
                        let cc = account_region_to_cc(&acc.region).to_string();
                        if !regions.contains(&cc) {
                            regions.push(cc);
                        }
                    }
                    let (rows, offers, meta) =
                        fetch_steam_regional_prices(query, &self.fx, rates, &regions).await;
                    (offers, meta, rows)
                }
                "builtin_plati" => {
                    let (o, m) = collect_plati(query, store).await;
                    (o, m, Vec::new())
                }
                "builtin_igrovoy_rt" => {
                    let (o, m) = collect_igrovoy_rt(query, store).await;
                    (o, m, Vec::new())
                }
                "builtin_iwillplay" => {
                    let (o, m) = collect_iwillplay(query, store).await;
                    (o, m, Vec::new())
                }
                "builtin_ggsel" | "builtin_keysforgamers" => {
                    let (o, m) = collect_antibot_probe(query, store).await;
                    (o, m, Vec::new())
                }
                _ => {
                    let (o, m) = collect_custom_store(query, store, &self.fx, rates).await;
                    (o, m, Vec::new())
                }
            }
        };

        match tokio::time::timeout(Duration::from_secs(20), fut).await {
            Ok(res) => res,
            Err(_) => {
                log_msg(
                    LogLevel::Warning,
                    "deal_hunter.service",
                    &format!("Store {} timed out (>20s) for query='{query}'", store.id),
                );
                (
                    Vec::new(),
                    StoreRunMeta {
                        store_id: store.id.clone(),
                        store_name: store.name.clone(),
                        kind: store.kind.clone(),
                        status: "error".into(),
                        http_status: None,
                        latency_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
                        offers_count: 0,
                        error_detail: Some("Таймаут запроса площадки (>20с)".into()),
                    },
                    Vec::new(),
                )
            }
        }
    }

    /// Run a single-store diagnostic probe for `/api/stores/test`.
    pub async fn test_store(&self, store: &StoreConfig, query: &str) -> Value {
        let (rates, fx_source) = self.fx.get_rates().await;
        let (offers, meta, steam_rows) = self.run_store(query, store, &rates).await;
        json!({
            "meta": meta,
            "fx_source": fx_source,
            "sample_offers": offers.into_iter().take(8).collect::<Vec<_>>(),
            "steam_regional": steam_rows,
        })
    }

    /// Full multi-store search, LLM/deterministic classification, Steam baseline & history low.
    pub async fn search(&self, req: &SearchRequest) -> SearchResponse {
        static RU_EXCL_CHECK: OnceLock<Regex> = OnceLock::new();
        static RU_MENTION_RE: OnceLock<Regex> = OnceLock::new();

        let t0 = Instant::now();
        let display_query = req.query.trim().to_string();
        let canon = canonicalize_search_query(&display_query);
        let query = if canon.is_empty() {
            display_query.clone()
        } else {
            canon
        };
        let raw_settings = self.db.get_raw_settings();
        let accounts = self.db.list_accounts();
        let active_account = self.db.get_account(req.account_id);
        let all_stores = self.db.list_stores();
        let selected_stores: Vec<StoreConfig> = match &req.store_ids {
            Some(ids) => {
                let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
                all_stores
                    .into_iter()
                    .filter(|s| wanted.contains(s.id.as_str()))
                    .collect()
            }
            None => all_stores.into_iter().filter(|s| s.enabled).collect(),
        };

        log_msg(
            LogLevel::Info,
            "deal_hunter.service",
            &format!(
                "Search start: query='{}' canonical='{}' account={}({}) mode={} matcher={} stores={}",
                display_query,
                query,
                active_account.name,
                active_account.region,
                req.search_mode,
                req.matcher_mode,
                selected_stores.len()
            ),
        );

        let (rates, fx_source) = self.fx.get_rates().await;
        let mut handles = Vec::new();
        for st in selected_stores {
            let svc = self.clone();
            let q = query.clone();
            let r = rates.clone();
            handles.push(tokio::spawn(
                async move { svc.run_store(&q, &st, &r).await },
            ));
        }

        let mut raw_offers = Vec::new();
        let mut steam_official_offers = Vec::new();
        let mut store_runs = Vec::new();
        let mut steam_regional = Vec::new();
        for h in handles {
            let Ok((offers, meta, srows)) = h.await else {
                continue;
            };
            let lvl = if matches!(meta.status.as_str(), "error" | "blocked_antibot") {
                LogLevel::Warning
            } else {
                LogLevel::Debug
            };
            log_msg(
                lvl,
                "deal_hunter.service",
                &format!(
                    "Store {} status={} offers={} latency={:.1}ms {}",
                    meta.store_id,
                    meta.status,
                    meta.offers_count,
                    meta.latency_ms,
                    meta.error_detail.as_deref().unwrap_or("")
                ),
            );
            steam_regional.extend(srows);
            if meta.kind == "builtin_steam" {
                steam_official_offers.extend(offers);
            } else {
                raw_offers.extend(offers);
            }
            store_runs.push(meta);
        }

        let mut seen_ids = HashSet::new();
        let mut dedup_offers = Vec::new();
        for o in raw_offers {
            if seen_ids.insert(o.offer_id.clone()) {
                dedup_offers.push(o);
            }
        }

        let is_dlc_query = query_targets_dlc(&query)
            || (!steam_official_offers.is_empty()
                && steam_official_offers.iter().all(|o| {
                    o.raw_meta.get("steam_item_type").and_then(Value::as_str) == Some("dlc")
                }));

        let has_llm = !raw_settings.api_key.is_empty() || is_local_url(&raw_settings.api_base_url);
        let mut effective_matcher = req.matcher_mode.clone();
        let mut notice = None;
        if matches!(req.matcher_mode.as_str(), "hybrid_all" | "openrouter_full") && !has_llm {
            effective_matcher = "deterministic".into();
            notice = Some(
                "API-ключ LLM ещё не указан — использован локальный детерминированный фильтр. Введите API-ключ (или выберите локальную Ollama/LM Studio) во вкладке «5. Настройки ИИ / API».".into(),
            );
        }

        let mut verdict_map: HashMap<String, OfferVerdict> = HashMap::new();
        let mut prefiltered_count = 0usize;
        let mut llm_candidates = Vec::new();
        if matches!(effective_matcher.as_str(), "hybrid_all" | "openrouter_full") {
            for o in &dedup_offers {
                if let Some(pre) = hard_prefilter_offer(&query, o) {
                    prefiltered_count += 1;
                    verdict_map.insert(o.offer_id.clone(), pre);
                } else {
                    llm_candidates.push(o.clone());
                }
            }
        } else {
            for o in &dedup_offers {
                verdict_map.insert(
                    o.offer_id.clone(),
                    evaluate_offer_deterministic(&query, o, Some(is_dlc_query)),
                );
            }
        }

        let acc_cc = account_region_to_cc(&active_account.region);
        let available_steam: Vec<&SteamRegionalPrice> = steam_regional
            .iter()
            .filter(|r| r.available && r.price_rub.is_some())
            .collect();
        let acc_steam_row = available_steam
            .iter()
            .copied()
            .find(|r| r.region.eq_ignore_ascii_case(acc_cc));
        let steam_unavailable_for_account = !steam_regional.is_empty() && acc_steam_row.is_none();
        let steam_app_id = acc_steam_row
            .and_then(|r| r.app_id)
            .or_else(|| steam_regional.iter().find_map(|r| r.app_id))
            .or_else(|| {
                steam_official_offers
                    .iter()
                    .find_map(|o| o.raw_meta.get("steam_app_id").and_then(Value::as_i64))
            });

        let hist_fut = async {
            if let Some(aid) = steam_app_id {
                self.history
                    .fetch_historical_low(
                        aid,
                        &active_account.region,
                        acc_steam_row,
                        &self.fx,
                        &rates,
                        Some(&self.db),
                    )
                    .await
            } else {
                None
            }
        };

        let llm_fut = async {
            if !llm_candidates.is_empty()
                && matches!(effective_matcher.as_str(), "hybrid_all" | "openrouter_full")
            {
                let ref_row = acc_steam_row.or_else(|| available_steam.first().copied());
                let steam_ref = ref_row.map(|r| {
                    json!({
                        "title": r.title,
                        "app_id": r.app_id,
                        "region": r.region,
                        "price_rub": r.price_rub,
                    })
                });
                Some(
                    self.openrouter
                        .evaluate_offers(
                            &query,
                            &llm_candidates,
                            &raw_settings.api_key,
                            &raw_settings.model,
                            &[],
                            raw_settings.free_only,
                            &raw_settings.api_base_url,
                            steam_ref,
                        )
                        .await,
                )
            } else {
                None
            }
        };

        let (steam_historical_low, llm_res) = tokio::join!(hist_fut, llm_fut);
        let mut llm_calls = 0;
        let mut llm_retries_429 = 0;
        let mut llm_errors = 0;
        let mut models_used = Vec::new();
        let mut latency_llm_ms = 0.0;

        if let Some((llm_verdicts, llm_meta)) = llm_res {
            llm_calls = llm_meta.calls;
            llm_retries_429 = llm_meta.retries_429;
            llm_errors = llm_meta.errors;
            models_used = llm_meta.models_used;
            latency_llm_ms = llm_meta.latency_ms;
            if !llm_verdicts.is_empty() {
                let ru_excl_re = RU_EXCL_CHECK.get_or_init(|| {
                    Regex::new(r"(?i)кроме\s+(?:рф|россии)|без\s+(?:рф|россии)|excl(?:uding|\.)?\s*(?:ru|russia|рф)").unwrap()
                });
                for o in &llm_candidates {
                    let v = if let Some(mut vc) = llm_verdicts.get(&o.offer_id).cloned() {
                        let clean_desc = bonus_footer_re()
                            .replace(&o.description, "")
                            .trim()
                            .to_string();
                        if vc.is_valid_steam_game
                            && (account_body_re().is_match(&o.description)
                                || account_body_re().is_match(&clean_desc))
                        {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "other".into(),
                                delivery_type: "account_offline".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:body_account_or_region_swap".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game
                            && non_steam_body_line_re().is_match(&clean_desc)
                            && !steam_positive_re().is_match(&o.title)
                        {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "other".into(),
                                delivery_type: "other".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:wrong_platform".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game
                            && strict_non_game_addon_re().is_match(&o.title)
                            && !strict_non_game_addon_re().is_match(&query)
                        {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "dlc".into(),
                                delivery_type: "other".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:standalone_ost_or_upgrade".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game
                            && matches!(vc.region_tag.as_str(), "RU_CIS" | "RU_ONLY" | "GLOBAL")
                        {
                            let blob_l = format!("{} {}", o.title, o.description).to_lowercase();
                            if blob_l.contains("варианты региона (без рф)")
                                || (ru_excl_re.is_match(&blob_l)
                                    && !blob_l.contains("варианты региона:"))
                            {
                                vc.region_tag = "CIS_NO_RU".into();
                            }
                        }
                        vc
                    } else {
                        evaluate_offer_deterministic(&query, o, Some(is_dlc_query))
                    };
                    verdict_map.insert(o.offer_id.clone(), v);
                }
            } else {
                let err_txt = sanitize_log(llm_meta.error.as_deref().unwrap_or("ошибка"), 240);
                notice = Some(format!(
                    "OpenRouter не вернул ответ ({err_txt}). Выполнен автоматический fallback на локальный детерминированный фильтр."
                ));
                log_msg(
                    LogLevel::Warning,
                    "deal_hunter.service",
                    &format!("Search LLM fallback: {err_txt}"),
                );
                effective_matcher = format!("{effective_matcher}->deterministic_fallback");
                for o in &llm_candidates {
                    verdict_map.insert(
                        o.offer_id.clone(),
                        evaluate_offer_deterministic(&query, o, Some(is_dlc_query)),
                    );
                }
            }
        }

        for so in &steam_official_offers {
            let rtag = so
                .raw_meta
                .get("region_tag")
                .and_then(Value::as_str)
                .unwrap_or("OTHER");
            let reg = so
                .raw_meta
                .get("steam_official_region")
                .and_then(Value::as_str)
                .unwrap_or("");
            verdict_map.insert(
                so.offer_id.clone(),
                OfferVerdict {
                    offer_id: so.offer_id.clone(),
                    is_valid_steam_game: true,
                    is_compatible_with_account: false,
                    edition_tier: "standard".into(),
                    delivery_type: "gift".into(),
                    region_tag: rtag.into(),
                    filter_stage: "steam_official".into(),
                    reason: format!("steam_official:{reg}"),
                    matched_accounts: Vec::new(),
                },
            );
        }

        let ru_mention = RU_MENTION_RE.get_or_init(|| {
            Regex::new(r"(?i)\b(?:рф|росси[яию]|ru\s*only|только\s*рф)\b").unwrap()
        });
        let custom_set = expand_custom_regions(&req.custom_regions);
        let mut account_offers = Vec::new();
        let mut other_region_offers = Vec::new();
        let mut rejected_offers = Vec::new();

        for o in dedup_offers.into_iter().chain(steam_official_offers) {
            let mut v = verdict_map.remove(&o.offer_id).unwrap_or(OfferVerdict {
                offer_id: o.offer_id.clone(),
                is_valid_steam_game: false,
                is_compatible_with_account: false,
                edition_tier: "other".into(),
                delivery_type: "other".into(),
                region_tag: "OTHER".into(),
                filter_stage: "deterministic".into(),
                reason: "unclassified".into(),
                matched_accounts: Vec::new(),
            });
            if steam_unavailable_for_account
                && o.source == "iwillplay"
                && v.is_valid_steam_game
                && matches!(v.region_tag.as_str(), "RU_CIS" | "GLOBAL")
                && !ru_mention.is_match(&format!("{} {}", o.title, o.description))
            {
                v.region_tag = if acc_cc == "RU" { "CIS_NO_RU" } else { "OTHER" }.into();
                v.reason = "aggregator_unconfirmed_region".into();
            }
            v.matched_accounts = find_matching_accounts(&accounts, &v, is_dlc_query, Some(&o));
            let compat =
                is_offer_compatible_with_account(&active_account, &v, is_dlc_query, Some(&o));
            v.is_compatible_with_account = compat;
            let tier_ok = if is_dlc_query {
                matches!(v.edition_tier.as_str(), "standard" | "expanded" | "dlc")
            } else {
                matches!(v.edition_tier.as_str(), "standard" | "expanded")
            };
            let delivery_disallowed = o.source != "steam_official"
                && (matches!(v.delivery_type.as_str(), "account_offline" | "service")
                    || (v.delivery_type == "gift" && !active_account.allow_gifts)
                    || (v.delivery_type == "key" && !active_account.allow_keys));
            let st_reg_u = o
                .raw_meta
                .get("steam_official_region")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_uppercase();
            let reg_tag = v.region_tag.clone();
            let eo = EvaluatedOffer {
                offer: o,
                verdict: v,
                vs_steam_rub: None,
                vs_steam_pct: None,
                price_anomaly: false,
            };
            if !eo.verdict.is_valid_steam_game || !tier_ok || delivery_disallowed {
                rejected_offers.push(eo);
            } else if compat {
                account_offers.push(eo);
            } else if req.search_mode == "custom_regions" {
                if custom_set.contains(&reg_tag) || custom_set.contains(&st_reg_u) {
                    other_region_offers.push(eo);
                } else {
                    rejected_offers.push(eo);
                }
            } else {
                other_region_offers.push(eo);
            }
        }

        let baseline_rub = acc_steam_row.and_then(|r| r.price_rub).filter(|&p| p > 0.0);
        if let Some(base) = baseline_rub {
            for eo in account_offers
                .iter_mut()
                .chain(other_region_offers.iter_mut())
            {
                if eo.offer.source != "steam_official" {
                    if let Some(p) = eo.offer.price_rub {
                        let diff = p - base;
                        eo.vs_steam_rub = Some(round1(diff));
                        eo.vs_steam_pct = Some(round1((diff / base) * 100.0));
                    }
                }
            }
            // Lone >80% price anomaly guard (checked for both account_offers and other_region_offers)
            if base >= 200.0 {
                let mark_anomalies = |list: &mut [EvaluatedOffer]| {
                    let snapshot: Vec<(String, f64, f64)> = list
                        .iter()
                        .filter_map(|e| {
                            if e.offer.source == "steam_official" {
                                return None;
                            }
                            Some((
                                e.offer.offer_id.clone(),
                                e.offer.price_rub?,
                                e.vs_steam_pct?,
                            ))
                        })
                        .collect();
                    for e in list.iter_mut() {
                        if e.offer.source == "steam_official" {
                            continue;
                        }
                        if let (Some(p), Some(pct)) = (e.offer.price_rub, e.vs_steam_pct) {
                            if pct <= -80.0 {
                                let confirmed = snapshot.iter().any(|(oid, op, opct)| {
                                    oid != &e.offer.offer_id
                                        && (*opct <= -75.0 || (p > 0.0 && *op <= p * 2.5))
                                });
                                if !confirmed {
                                    e.price_anomaly = true;
                                }
                            }
                        }
                    }
                };
                mark_anomalies(&mut account_offers);
                mark_anomalies(&mut other_region_offers);
            }
        }

        let sort_offers = |a: &EvaluatedOffer, b: &EvaluatedOffer| {
            let a_dlc_last = !is_dlc_query && a.verdict.edition_tier == "dlc";
            let b_dlc_last = !is_dlc_query && b.verdict.edition_tier == "dlc";
            let pa = a.offer.price_rub.unwrap_or(1e12);
            let pb = b.offer.price_rub.unwrap_or(1e12);
            (a.price_anomaly, a_dlc_last)
                .cmp(&(b.price_anomaly, b_dlc_last))
                .then_with(|| pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal))
        };
        account_offers.sort_by(sort_offers);
        other_region_offers.sort_by(sort_offers);
        rejected_offers.sort_by(|a, b| {
            let pa = a.offer.price_rub.unwrap_or(1e12);
            let pb = b.offer.price_rub.unwrap_or(1e12);
            pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
        });

        let tier_is_base = |tier: &str| {
            if is_dlc_query {
                matches!(tier, "standard" | "dlc")
            } else {
                tier == "standard"
            }
        };
        let best_third_party = account_offers
            .iter()
            .find(|e| {
                e.offer.source != "steam_official"
                    && !e.price_anomaly
                    && e.offer.price_rub.is_some()
                    && tier_is_base(e.verdict.edition_tier.as_str())
            })
            .or_else(|| {
                account_offers.iter().find(|e| {
                    e.offer.source != "steam_official"
                        && !e.price_anomaly
                        && e.offer.price_rub.is_some()
                        && (is_dlc_query || e.verdict.edition_tier != "dlc")
                })
            })
            .or_else(|| {
                account_offers.iter().find(|e| {
                    e.offer.source != "steam_official"
                        && !e.price_anomaly
                        && e.offer.price_rub.is_some()
                })
            })
            .or_else(|| {
                account_offers
                    .iter()
                    .find(|e| e.offer.source != "steam_official" && e.offer.price_rub.is_some())
            });

        let steam_baseline = compute_steam_baseline(
            &self.fx,
            &rates,
            acc_cc,
            &steam_regional,
            &available_steam,
            acc_steam_row,
            &account_offers,
            best_third_party,
        );

        let best_std = account_offers
            .iter()
            .find(|e| {
                !e.price_anomaly
                    && tier_is_base(e.verdict.edition_tier.as_str())
                    && e.offer.price_rub.is_some()
            })
            .or_else(|| {
                account_offers.iter().find(|e| {
                    tier_is_base(e.verdict.edition_tier.as_str()) && e.offer.price_rub.is_some()
                })
            })
            .or_else(|| {
                is_dlc_query.then_some(()).and_then(|_| {
                    account_offers.iter().find(|e| {
                        matches!(e.verdict.edition_tier.as_str(), "standard" | "dlc")
                            && e.offer.price_rub.is_some()
                    })
                })
            })
            .cloned();
        let best_exp = account_offers
            .iter()
            .find(|e| {
                !e.price_anomaly
                    && e.verdict.edition_tier == "expanded"
                    && e.offer.price_rub.is_some()
            })
            .or_else(|| {
                account_offers
                    .iter()
                    .find(|e| e.verdict.edition_tier == "expanded" && e.offer.price_rub.is_some())
            })
            .cloned();

        let delta_pct = raw_settings.edition_delta_pct;
        let recommended_edition = best_exp.as_ref().and_then(|be| {
            let ep = be.offer.price_rub?;
            match best_std.as_ref().and_then(|bs| bs.offer.price_rub) {
                None => Some(be.clone()),
                Some(sp) if ep <= sp * (1.0 + delta_pct as f64 / 100.0) => Some(be.clone()),
                _ => None,
            }
        });

        let best_other = other_region_offers
            .iter()
            .find(|e| e.offer.price_rub.is_some())
            .cloned();
        let best_acc_any = [best_std.as_ref(), best_exp.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|x| x.offer.price_rub)
            .fold(None::<f64>, |acc, p| Some(acc.map_or(p, |c| c.min(p))));
        let (other_savings_rub, other_savings_pct) = match (
            best_acc_any,
            best_other.as_ref().and_then(|e| e.offer.price_rub),
        ) {
            (Some(ap), Some(op)) if ap - op > 1.0 && ap > 0.0 => {
                (Some(round1(ap - op)), Some(round1((ap - op) / ap * 100.0)))
            }
            _ => (None, None),
        };

        let owned_on_accounts = self.db.find_owned_accounts(steam_app_id, &query);
        let mut response = SearchResponse {
            search_id: None,
            query: display_query,
            steam_app_id,
            owned_on_accounts,
            steam_baseline,
            steam_historical_low,
            account: active_account,
            search_mode: req.search_mode.clone(),
            matcher_mode: req.matcher_mode.clone(),
            effective_matcher,
            notice,
            models_used,
            llm_calls,
            llm_retries_429,
            llm_errors,
            latency_total_ms: round1(t0.elapsed().as_secs_f64() * 1000.0),
            latency_llm_ms,
            prefiltered_count,
            llm_candidates_count: llm_candidates.len(),
            fx_rates_source: fx_source,
            fx_rates: rates,
            store_runs,
            best_standard: best_std,
            best_expanded: best_exp,
            recommended_edition,
            edition_delta_pct: delta_pct,
            best_other_region: best_other,
            other_region_savings_rub: other_savings_rub,
            other_region_savings_pct: other_savings_pct,
            account_offers,
            other_region_offers,
            steam_regional,
            rejected_offers,
            created_at: Utc::now().to_rfc3339(),
        };

        if req.save_history {
            response.search_id = Some(self.db.save_search_history(&response));
        }
        log_msg(
            LogLevel::Info,
            "deal_hunter.service",
            &format!(
                "Search done: query='{}' matcher={} acc={} other={} rej={} total={:.1}ms",
                query,
                response.effective_matcher,
                response.account_offers.len(),
                response.other_region_offers.len(),
                response.rejected_offers.len(),
                response.latency_total_ms
            ),
        );
        response
    }
}
