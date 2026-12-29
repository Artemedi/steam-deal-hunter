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
use crate::collectors::plati::collect_plati_for_region;
use crate::collectors::steam_history::SteamHistoryClient;
use crate::collectors::steam_store::{fetch_steam_regional_prices, DEFAULT_REGIONS};
use crate::db::settings::RawSettings;
use crate::db::Database;
use crate::fx::FxConverter;
use crate::logging::{log_msg, LogLevel};
use crate::matchers::llm::{is_local_url, sanitize_log, LlmMeta, OpenRouterClient};
use crate::matchers::normalize::canonicalize_search_query;
use crate::matchers::rules::{
    account_body_re, account_region_to_cc, bonus_footer_re, dlc_only_re,
    evaluate_offer_deterministic, expand_custom_regions, expanded_edition_re,
    find_matching_accounts, hard_prefilter_offer, is_cross_script_1word_subtitle_mismatch,
    is_offer_compatible_with_account, is_unrequested_dlc_pack_or_subtitle, needs_llm_review,
    non_full_game_title_re, non_steam_body_line_re, other_locked_region_re, query_targets_dlc,
    steam_positive_re, strict_non_game_addon_re,
};
use crate::models::{
    round1, EvaluatedOffer, Offer, OfferVerdict, SearchRequest, SearchResponse, SteamAccount,
    SteamHistoricalLow, SteamRegionalPrice, StoreConfig, StoreRunMeta,
};
use crate::service::baseline::compute_steam_baseline;

struct PreparedSearch {
    t0: Instant,
    display_query: String,
    query: String,
    req: SearchRequest,
    raw_settings: RawSettings,
    accounts: Vec<SteamAccount>,
    active_account: SteamAccount,
    acc_cc: &'static str,
    fx_source: String,
    rates: HashMap<String, f64>,
    store_runs: Vec<StoreRunMeta>,
    steam_regional: Vec<SteamRegionalPrice>,
    steam_official_offers: Vec<Offer>,
    dedup_offers: Vec<Offer>,
    is_dlc_query: bool,
    effective_matcher: String,
    notice: Option<String>,
    verdict_map: HashMap<String, OfferVerdict>,
    prefiltered_count: usize,
    llm_candidates: Vec<Offer>,
    steam_unavailable_for_account: bool,
    steam_app_id: Option<i64>,
    steam_ref: Option<Value>,
    english_title: Option<String>,
    russian_title: Option<String>,
    steam_has_no_cyrillic_title: bool,
}

fn is_pure_cyrillic(s: &str) -> bool {
    s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
        && !s.chars().any(|c| c.is_ascii_alphabetic())
}

fn is_pure_latin(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_alphabetic())
        && !s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

async fn fetch_steam_localized_title(app_id: i64, lang: &'static str) -> Option<String> {
    type LocalizedTitleCache = std::sync::Mutex<HashMap<(i64, &'static str), Option<String>>>;
    static CACHE: OnceLock<LocalizedTitleCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(cached) = guard.get(&(app_id, lang)) {
            return cached.clone();
        }
    }
    let url = format!(
        "https://store.steampowered.com/api/appdetails?appids={app_id}&l={lang}&filters=basic"
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent(crate::security::DEFAULT_USER_AGENT)
        .build()
        .ok()?;
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.json::<Value>().await.ok()?;
    let key = app_id.to_string();
    let name = body
        .get(&key)
        .and_then(|v| {
            if v.get("success").and_then(Value::as_bool) == Some(true) {
                v.get("data")
                    .and_then(|d| d.get("name"))
                    .and_then(Value::as_str)
            } else {
                None
            }
        })
        .map(|s| canonicalize_search_query(s.trim()))
        .filter(|s| !s.is_empty());
    if let Ok(mut guard) = cache.lock() {
        if guard.len() > 4000 {
            guard.clear();
        }
        guard.insert((app_id, lang), name.clone());
    }
    name
}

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
        self.run_store_for_region(query, store, rates, "RU").await
    }

    async fn run_store_for_region(
        &self,
        query: &str,
        store: &StoreConfig,
        rates: &HashMap<String, f64>,
        account_region: &str,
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
                    let (o, m) = collect_plati_for_region(query, store, account_region).await;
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
        self.search_with_llm_budget(req, None).await
    }

    /// Full multi-store search with an optional hard LLM time budget (seconds) before deterministic fallback.
    pub async fn search_with_llm_budget(
        &self,
        req: &SearchRequest,
        llm_budget_secs: Option<f64>,
    ) -> SearchResponse {
        let prep = self.prepare_search(req).await;
        let acc_steam_row = prep.steam_regional.iter().find(|r| {
            r.available && r.price_rub.is_some() && r.region.eq_ignore_ascii_case(prep.acc_cc)
        });
        let hist_fut = async {
            if let Some(aid) = prep.steam_app_id {
                self.history
                    .fetch_historical_low(
                        aid,
                        prep.acc_cc,
                        acc_steam_row,
                        &self.fx,
                        &prep.rates,
                        Some(&self.db),
                    )
                    .await
            } else {
                None
            }
        };
        let llm_fut = async {
            if !prep.llm_candidates.is_empty()
                && matches!(
                    prep.effective_matcher.as_str(),
                    "hybrid_all" | "openrouter_full"
                )
            {
                Some(
                    self.openrouter
                        .evaluate_offers_with_budget(
                            &prep.query,
                            &prep.llm_candidates,
                            &prep.raw_settings.api_key,
                            &prep.raw_settings.model,
                            &prep.raw_settings.fallback_models,
                            prep.raw_settings.free_only,
                            &prep.raw_settings.api_base_url,
                            prep.steam_ref.clone(),
                            llm_budget_secs,
                        )
                        .await,
                )
            } else {
                None
            }
        };
        let (steam_historical_low, llm_res) = tokio::join!(hist_fut, llm_fut);
        self.finalize_search(prep, steam_historical_low, llm_res)
    }

    /// Run a batch of searches sharing multi-game LLM calls (<= 15 offers, <= 5 games per call).
    pub async fn search_batch(&self, reqs: &[SearchRequest]) -> Vec<SearchResponse> {
        if reqs.is_empty() {
            return Vec::new();
        }
        if reqs.len() == 1 {
            return vec![self.search(&reqs[0]).await];
        }
        let mut prep_handles = Vec::with_capacity(reqs.len());
        for r in reqs {
            let svc = self.clone();
            let req_c = r.clone();
            prep_handles.push(tokio::spawn(
                async move { svc.prepare_search(&req_c).await },
            ));
        }
        let mut preps: Vec<PreparedSearch> = Vec::with_capacity(reqs.len());
        for h in prep_handles {
            if let Ok(p) = h.await {
                preps.push(p);
            }
        }
        if preps.is_empty() {
            return Vec::new();
        }

        let raw_settings = preps[0].raw_settings.clone();
        let mut llm_indices = Vec::new();
        let mut llm_games: Vec<(String, Vec<Offer>, Option<Value>)> = Vec::new();
        for (i, p) in preps.iter().enumerate() {
            if !p.llm_candidates.is_empty()
                && matches!(
                    p.effective_matcher.as_str(),
                    "hybrid_all" | "openrouter_full"
                )
            {
                llm_indices.push(i);
                llm_games.push((
                    p.query.clone(),
                    p.llm_candidates.clone(),
                    p.steam_ref.clone(),
                ));
            }
        }

        let mut hist_handles = Vec::with_capacity(preps.len());
        for p in &preps {
            let svc = self.clone();
            let aid = p.steam_app_id;
            let region = p.acc_cc.to_string();
            let acc_row = p
                .steam_regional
                .iter()
                .find(|r| {
                    r.available && r.price_rub.is_some() && r.region.eq_ignore_ascii_case(p.acc_cc)
                })
                .cloned();
            let rates = p.rates.clone();
            hist_handles.push(tokio::spawn(async move {
                if let Some(id) = aid {
                    svc.history
                        .fetch_historical_low(
                            id,
                            &region,
                            acc_row.as_ref(),
                            &svc.fx,
                            &rates,
                            Some(&svc.db),
                        )
                        .await
                } else {
                    None
                }
            }));
        }

        let llm_fut = async {
            if !llm_games.is_empty() {
                Some(
                    self.openrouter
                        .evaluate_offers_multi_game(
                            &llm_games,
                            &raw_settings.api_key,
                            &raw_settings.model,
                            &raw_settings.fallback_models,
                            raw_settings.free_only,
                            &raw_settings.api_base_url,
                        )
                        .await,
                )
            } else {
                None
            }
        };

        let (hist_results, batch_llm) = tokio::join!(
            async {
                let mut res = Vec::with_capacity(hist_handles.len());
                for h in hist_handles {
                    res.push(h.await.ok().flatten());
                }
                res
            },
            llm_fut
        );

        let mut llm_per_idx: Vec<Option<(HashMap<String, OfferVerdict>, LlmMeta)>> =
            (0..preps.len()).map(|_| None).collect();
        if let Some((verdicts_vec, meta)) = batch_llm {
            for (pos, vmap) in verdicts_vec.into_iter().enumerate() {
                let target_i = llm_indices[pos];
                llm_per_idx[target_i] = Some((vmap, meta.clone()));
            }
        }

        let mut out = Vec::with_capacity(preps.len());
        for ((prep, hist), llm_opt) in preps.into_iter().zip(hist_results).zip(llm_per_idx) {
            out.push(self.finalize_search(prep, hist, llm_opt));
        }
        out
    }

    async fn prepare_search(&self, req: &SearchRequest) -> PreparedSearch {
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
        let baseline_region = self.effective_baseline_region(&active_account);
        let mut handles = Vec::new();
        for st in selected_stores {
            let svc = self.clone();
            let q = query.clone();
            let r = rates.clone();
            let reg = baseline_region.clone();
            handles.push(tokio::spawn(async move {
                svc.run_store_for_region(&q, &st, &r, &reg).await
            }));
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

        let acc_cc = account_region_to_cc(&baseline_region);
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
        let q_has_cyr = query
            .chars()
            .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
        let english_title = match (q_has_cyr, steam_app_id) {
            (true, Some(aid)) => fetch_steam_localized_title(aid, "english")
                .await
                .filter(|en| {
                    !en.eq_ignore_ascii_case(&query) && en.chars().any(|c| c.is_ascii_alphabetic())
                }),
            _ => None,
        };
        let (russian_title, steam_has_no_cyrillic_title) = match (
            is_pure_latin(&query),
            steam_app_id,
            dedup_offers.iter().any(|o| is_pure_cyrillic(&o.title)),
        ) {
            (true, Some(aid), true) => match fetch_steam_localized_title(aid, "russian").await {
                Some(ru) if ru.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)) => {
                    (Some(ru), false)
                }
                Some(_) => (None, true),
                None => (None, false),
            },
            _ => (None, false),
        };
        let ref_row = acc_steam_row.or_else(|| available_steam.first().copied());
        let baseline_rub = ref_row.and_then(|r| r.price_rub).filter(|&p| p > 0.0);
        let steam_ref = match ref_row {
            Some(r) => {
                let mut obj = json!({
                    "title": r.title,
                    "app_id": r.app_id,
                    "region": r.region,
                    "price_rub": r.price_rub,
                    "target_type": if is_dlc_query { "dlc_or_expansion" } else { "base_game" },
                });
                if let Some(ref en) = english_title {
                    obj["english_title"] = Value::String(en.clone());
                }
                if let Some(ref ru) = russian_title {
                    obj["russian_title"] = Value::String(ru.clone());
                }
                Some(obj)
            }
            None if is_dlc_query || english_title.is_some() || russian_title.is_some() => {
                let mut obj = json!({
                    "target_type": if is_dlc_query { "dlc_or_expansion" } else { "base_game" },
                });
                if let Some(ref en) = english_title {
                    obj["english_title"] = Value::String(en.clone());
                }
                if let Some(ref ru) = russian_title {
                    obj["russian_title"] = Value::String(ru.clone());
                }
                Some(obj)
            }
            None => None,
        };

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
        let match_query_for = |title: &str| -> &str {
            let tc = crate::matchers::normalize::core_title(title);
            let script_src = if tc.is_empty() { title } else { tc.as_str() };
            if let Some(ref en) = english_title {
                if is_pure_latin(script_src) {
                    return en.as_str();
                }
            }
            if let Some(ref ru) = russian_title {
                if is_pure_cyrillic(script_src) {
                    return ru.as_str();
                }
            }
            query.as_str()
        };
        if matches!(effective_matcher.as_str(), "hybrid_all" | "openrouter_full") {
            for o in &dedup_offers {
                let mq = match_query_for(&o.title);
                if let Some(pre) = hard_prefilter_offer(mq, o) {
                    prefiltered_count += 1;
                    verdict_map.insert(o.offer_id.clone(), pre);
                } else if effective_matcher == "hybrid_all" {
                    let det = evaluate_offer_deterministic(mq, o, Some(is_dlc_query));
                    if steam_has_no_cyrillic_title && is_pure_cyrillic(&o.title) {
                        prefiltered_count += 1;
                        verdict_map.insert(o.offer_id.clone(), det);
                    } else if needs_llm_review(mq, o, &det, baseline_rub) {
                        llm_candidates.push(o.clone());
                    } else {
                        prefiltered_count += 1;
                        verdict_map.insert(o.offer_id.clone(), det);
                    }
                } else {
                    llm_candidates.push(o.clone());
                }
            }
        } else {
            for o in &dedup_offers {
                let mq = match_query_for(&o.title);
                verdict_map.insert(
                    o.offer_id.clone(),
                    evaluate_offer_deterministic(mq, o, Some(is_dlc_query)),
                );
            }
        }

        PreparedSearch {
            t0,
            display_query,
            query,
            req: req.clone(),
            raw_settings,
            accounts,
            active_account,
            acc_cc,
            fx_source,
            rates,
            store_runs,
            steam_regional,
            steam_official_offers,
            dedup_offers,
            is_dlc_query,
            effective_matcher,
            notice,
            verdict_map,
            prefiltered_count,
            llm_candidates,
            steam_unavailable_for_account,
            steam_app_id,
            steam_ref,
            english_title,
            russian_title,
            steam_has_no_cyrillic_title,
        }
    }

    fn finalize_search(
        &self,
        prep: PreparedSearch,
        steam_historical_low: Option<SteamHistoricalLow>,
        llm_res: Option<(HashMap<String, OfferVerdict>, LlmMeta)>,
    ) -> SearchResponse {
        static RU_EXCL_CHECK: OnceLock<Regex> = OnceLock::new();
        static RU_MENTION_RE: OnceLock<Regex> = OnceLock::new();

        let PreparedSearch {
            t0,
            display_query,
            query,
            req,
            raw_settings,
            accounts,
            active_account,
            acc_cc,
            fx_source,
            rates,
            store_runs,
            steam_regional,
            steam_official_offers,
            dedup_offers,
            is_dlc_query,
            mut effective_matcher,
            mut notice,
            mut verdict_map,
            prefiltered_count,
            llm_candidates,
            steam_unavailable_for_account,
            steam_app_id,
            english_title,
            russian_title,
            steam_has_no_cyrillic_title,
            ..
        } = prep;
        let available_steam: Vec<&SteamRegionalPrice> = steam_regional
            .iter()
            .filter(|r| r.available && r.price_rub.is_some())
            .collect();
        let acc_steam_row = available_steam
            .iter()
            .copied()
            .find(|r| r.region.eq_ignore_ascii_case(acc_cc));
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
                    Regex::new(r"(?i)кроме\s+(?:рф|россии|ру\b)|без\s+(?:рф|россии)|не\s+для\s+(?:рф|россии)|недоступн\w*\s+(?:в|для)\s+(?:рф|россии)|excl(?:uding|\.)?\s*(?:ru|russia|рф)|\b(?:krome|bez)[-_]rf\b").unwrap()
                });
                let ru_mention_re = RU_MENTION_RE.get_or_init(|| {
                    Regex::new(r"(?i)\b(?:рф|росси[яию]|ru\s*only|только\s*рф)\b").unwrap()
                });
                static GIFT_NORM_RE: OnceLock<Regex> = OnceLock::new();
                let gift_norm_re = GIFT_NORM_RE
                    .get_or_init(|| Regex::new(r"(?i)\b(?:gift|гифт|подарок|подарком)\b").unwrap());
                let q_has_cyr = query
                    .chars()
                    .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
                let q_has_lat = query.chars().any(|c| c.is_ascii_alphabetic());
                let mut partial_fallback_count = 0usize;
                for o in &llm_candidates {
                    let v = if let Some(mut vc) = llm_verdicts.get(&o.offer_id).cloned() {
                        let clean_desc = bonus_footer_re()
                            .replace(&o.description, "")
                            .trim()
                            .to_string();
                        if vc.is_valid_steam_game
                            && o.source == "gamesplanet_eu"
                            && q_has_cyr
                            && !q_has_lat
                        {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "other".into(),
                                delivery_type: "other".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:cyrillic_query_on_latin_only_store".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game
                            && english_title.as_deref().is_some_and(|en| {
                                let tc = crate::matchers::normalize::core_title(&o.title);
                                let s = if tc.is_empty() {
                                    o.title.as_str()
                                } else {
                                    tc.as_str()
                                };
                                is_pure_latin(s)
                                    && !evaluate_offer_deterministic(en, o, Some(is_dlc_query))
                                        .is_valid_steam_game
                            })
                        {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "other".into(),
                                delivery_type: "other".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:mismatch_english_steam_title".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game && steam_has_no_cyrillic_title && {
                            let tc = crate::matchers::normalize::core_title(&o.title);
                            let s = if tc.is_empty() {
                                o.title.as_str()
                            } else {
                                tc.as_str()
                            };
                            is_pure_cyrillic(s)
                        } {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "other".into(),
                                delivery_type: "other".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:unlocalized_cyrillic_on_latin_query".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game
                            && russian_title.as_deref().is_some_and(|ru| {
                                let tc = crate::matchers::normalize::core_title(&o.title);
                                let s = if tc.is_empty() {
                                    o.title.as_str()
                                } else {
                                    tc.as_str()
                                };
                                is_pure_cyrillic(s)
                                    && !evaluate_offer_deterministic(ru, o, Some(is_dlc_query))
                                        .is_valid_steam_game
                            })
                        {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "other".into(),
                                delivery_type: "other".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:mismatch_russian_steam_title".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game
                            && is_cross_script_1word_subtitle_mismatch(&query, &o.title)
                        {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "other".into(),
                                delivery_type: "other".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:cross_script_unrequested_subtitle".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game
                            && !non_full_game_title_re().is_match(&query)
                            && non_full_game_title_re().is_match(&o.title)
                        {
                            vc = OfferVerdict {
                                offer_id: o.offer_id.clone(),
                                is_valid_steam_game: false,
                                is_compatible_with_account: false,
                                edition_tier: "other".into(),
                                delivery_type: "other".into(),
                                region_tag: "OTHER".into(),
                                filter_stage: "prefilter".into(),
                                reason: "guard:beta_or_twitch_drop".into(),
                                matched_accounts: Vec::new(),
                            };
                        } else if vc.is_valid_steam_game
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
                        }
                        if !is_dlc_query && vc.is_valid_steam_game {
                            if dlc_only_re().is_match(&o.title)
                                && !expanded_edition_re().is_match(&o.title)
                            {
                                vc = OfferVerdict {
                                    offer_id: o.offer_id.clone(),
                                    is_valid_steam_game: false,
                                    is_compatible_with_account: false,
                                    edition_tier: "dlc".into(),
                                    delivery_type: "other".into(),
                                    region_tag: "OTHER".into(),
                                    filter_stage: "prefilter".into(),
                                    reason: "guard:standalone_dlc_title".into(),
                                    matched_accounts: Vec::new(),
                                };
                            } else if let Some(dlc_reason) =
                                is_unrequested_dlc_pack_or_subtitle(&query, &o.title)
                            {
                                vc = OfferVerdict {
                                    offer_id: o.offer_id.clone(),
                                    is_valid_steam_game: false,
                                    is_compatible_with_account: false,
                                    edition_tier: "dlc".into(),
                                    delivery_type: "other".into(),
                                    region_tag: "OTHER".into(),
                                    filter_stage: "prefilter".into(),
                                    reason: format!("guard:{dlc_reason}"),
                                    matched_accounts: Vec::new(),
                                };
                            }
                        }
                        if vc.is_valid_steam_game
                            && matches!(vc.region_tag.as_str(), "RU_CIS" | "RU_ONLY" | "GLOBAL")
                        {
                            let digi_has_ru = o
                                .raw_meta
                                .get("digiseller_has_ru_option")
                                .and_then(Value::as_bool);
                            let slug = o.url.split('?').next().unwrap_or(&o.url);
                            let blob_l =
                                format!("{} {} {}", o.title, o.description, slug).to_lowercase();
                            if digi_has_ru == Some(false)
                                || (ru_excl_re.is_match(&blob_l) && digi_has_ru != Some(true))
                            {
                                vc.region_tag = "CIS_NO_RU".into();
                            } else if vc.region_tag == "GLOBAL"
                                && other_locked_region_re().is_match(&blob_l)
                                && digi_has_ru != Some(true)
                                && !ru_mention_re.is_match(&blob_l)
                            {
                                vc.region_tag = "OTHER".into();
                            }
                        }
                        if vc.is_valid_steam_game && vc.delivery_type == "other" {
                            vc.delivery_type =
                                if gift_norm_re.is_match(&format!("{} {}", o.title, clean_desc)) {
                                    "gift".into()
                                } else {
                                    "key".into()
                                };
                        }
                        if vc.is_valid_steam_game
                            && vc.edition_tier == "expanded"
                            && !expanded_edition_re().is_match(&o.title)
                            && !expanded_edition_re().is_match(&clean_desc)
                        {
                            vc.edition_tier = "standard".into();
                        }
                        vc
                    } else {
                        partial_fallback_count += 1;
                        let tc = crate::matchers::normalize::core_title(&o.title);
                        let script_src = if tc.is_empty() {
                            o.title.as_str()
                        } else {
                            tc.as_str()
                        };
                        let mq = if let Some(ref en) = english_title {
                            if is_pure_latin(script_src) {
                                en.as_str()
                            } else {
                                query.as_str()
                            }
                        } else if let Some(ref ru) = russian_title {
                            if is_pure_cyrillic(script_src) {
                                ru.as_str()
                            } else {
                                query.as_str()
                            }
                        } else {
                            query.as_str()
                        };
                        evaluate_offer_deterministic(mq, o, Some(is_dlc_query))
                    };
                    verdict_map.insert(o.offer_id.clone(), v);
                }
                if partial_fallback_count > 0 && llm_errors > 0 {
                    let err_txt = sanitize_log(llm_meta.error.as_deref().unwrap_or("ошибка"), 200);
                    notice = Some(format!(
                        "LLM ответила не на все батчи ({err_txt}). Для {partial_fallback_count} предложений применён локальный детерминированный фильтр."
                    ));
                    log_msg(
                        LogLevel::Warning,
                        "deal_hunter.service",
                        &format!(
                            "Search partial LLM fallback ({partial_fallback_count} offers): {err_txt}"
                        ),
                    );
                    effective_matcher = format!("{effective_matcher}+partial_fallback");
                }
            } else {
                let provider_label =
                    if crate::matchers::llm::is_openrouter_url(&raw_settings.api_base_url) {
                        "OpenRouter"
                    } else {
                        "LLM-провайдер"
                    };
                let err_txt = sanitize_log(
                    llm_meta
                        .error
                        .as_deref()
                        .unwrap_or("модель пропустила offer_id в батче"),
                    240,
                );
                notice = Some(format!(
                    "{provider_label} не вернул ответ ({err_txt}). Выполнен автоматический fallback на локальный детерминированный фильтр."
                ));
                log_msg(
                    LogLevel::Warning,
                    "deal_hunter.service",
                    &format!("Search LLM fallback: {err_txt}"),
                );
                effective_matcher = format!("{effective_matcher}->deterministic_fallback");
                for o in &llm_candidates {
                    let tc = crate::matchers::normalize::core_title(&o.title);
                    let script_src = if tc.is_empty() {
                        o.title.as_str()
                    } else {
                        tc.as_str()
                    };
                    let mq = if let Some(ref en) = english_title {
                        if is_pure_latin(script_src) {
                            en.as_str()
                        } else {
                            query.as_str()
                        }
                    } else if let Some(ref ru) = russian_title {
                        if is_pure_cyrillic(script_src) {
                            ru.as_str()
                        } else {
                            query.as_str()
                        }
                    } else {
                        query.as_str()
                    };
                    verdict_map.insert(
                        o.offer_id.clone(),
                        evaluate_offer_deterministic(mq, o, Some(is_dlc_query)),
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

        let q_core_exact = crate::matchers::normalize::core_title(&query);
        let match_pool: Vec<SteamAccount> = accounts
            .iter()
            .filter(|a| !a.is_friend || a.id == active_account.id)
            .cloned()
            .collect();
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
            // When Steam storesearch labels a DLC as "app" (e.g. "Subverse - Celestina Unbound")
            // and the LLM classifies an exact-title match without extra DLC marker words as "dlc",
            // allow it as a valid target match.
            let exact_dlc_match = !is_dlc_query
                && o.source != "steam_official"
                && v.is_valid_steam_game
                && v.edition_tier == "dlc"
                && !q_core_exact.is_empty()
                && crate::matchers::normalize::core_title(&o.title) == q_core_exact
                && !dlc_only_re().is_match(&o.title);
            let effective_allow_dlc = is_dlc_query || exact_dlc_match;
            v.matched_accounts =
                find_matching_accounts(&match_pool, &v, effective_allow_dlc, Some(&o));
            let compat = is_offer_compatible_with_account(
                &active_account,
                &v,
                effective_allow_dlc,
                Some(&o),
            );
            v.is_compatible_with_account = compat;
            let tier_ok = if effective_allow_dlc {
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
        let cheapest_steam_rub = available_steam
            .iter()
            .filter_map(|r| r.price_rub)
            .filter(|&p| p > 0.0)
            .reduce(f64::min);
        let anomaly_base_rub = baseline_rub.or(cheapest_steam_rub);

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
        }
        // Lone price anomaly guard (uses account Steam baseline for account offers, and cheapest
        // official Steam region for other-region offers so cheaper regions are not falsely flagged).
        let mark_anomalies = |list: &mut [EvaluatedOffer], abase: f64, is_exact_base: bool| {
            if abase < 200.0 {
                return;
            }
            let (drop_thr, confirm_pct, confirm_mult) = if is_exact_base {
                (-80.0, -75.0, 2.5)
            } else {
                (-65.0, -60.0, 2.2)
            };
            let snapshot: Vec<(String, f64, f64)> = list
                .iter()
                .filter_map(|e| {
                    if e.offer.source == "steam_official" {
                        return None;
                    }
                    let p = e.offer.price_rub?;
                    let pct = ((p - abase) / abase) * 100.0;
                    Some((e.offer.offer_id.clone(), p, pct))
                })
                .collect();
            for e in list.iter_mut() {
                if e.offer.source == "steam_official" {
                    continue;
                }
                if let Some(p) = e.offer.price_rub {
                    let pct = ((p - abase) / abase) * 100.0;
                    if pct <= drop_thr {
                        let confirmed = snapshot.iter().any(|(oid, op, opct)| {
                            oid != &e.offer.offer_id
                                && (*opct <= confirm_pct || (p > 0.0 && *op <= p * confirm_mult))
                        });
                        if !confirmed {
                            e.price_anomaly = true;
                        }
                    }
                }
            }
        };
        if let Some(abase) = anomaly_base_rub {
            mark_anomalies(&mut account_offers, abase, baseline_rub.is_some());
        }
        if let Some(obase) = cheapest_steam_rub.or(anomaly_base_rub) {
            mark_anomalies(&mut other_region_offers, obase, false);
        }

        // Universal economic rule: an expanded edition (Deluxe / Supporter Edition) cannot cost
        // 30%+ less than the cheapest Standard base-game price — otherwise it is almost certainly
        // a DLC upgrade / Supporter pack without the base game.
        if !is_dlc_query {
            let demote_expanded =
                |list: &mut Vec<EvaluatedOffer>, rejected: &mut Vec<EvaluatedOffer>, floor: f64| {
                    let threshold = floor * 0.70;
                    let mut kept = Vec::with_capacity(list.len());
                    for mut eo in list.drain(..) {
                        let is_cheap_exp = eo.offer.source != "steam_official"
                            && eo.verdict.edition_tier == "expanded"
                            && eo
                                .offer
                                .price_rub
                                .is_some_and(|p| p > 0.0 && p <= threshold);
                        if is_cheap_exp {
                            eo.verdict.is_valid_steam_game = false;
                            eo.verdict.is_compatible_with_account = false;
                            eo.verdict.edition_tier = "dlc".into();
                            eo.verdict.reason = "expanded_cheaper_than_base_dlc".into();
                            rejected.push(eo);
                        } else {
                            kept.push(eo);
                        }
                    }
                    *list = kept;
                };
            let min_std_acc = account_offers
                .iter()
                .filter(|e| {
                    !e.price_anomaly
                        && e.verdict.edition_tier == "standard"
                        && e.offer.price_rub.is_some_and(|p| p > 0.0)
                })
                .filter_map(|e| e.offer.price_rub)
                .reduce(f64::min);
            let acc_floor = [min_std_acc, anomaly_base_rub]
                .into_iter()
                .flatten()
                .filter(|&p| p >= 200.0)
                .reduce(f64::min);
            if let Some(floor) = acc_floor {
                demote_expanded(&mut account_offers, &mut rejected_offers, floor);
            }

            let min_std_other = other_region_offers
                .iter()
                .filter(|e| {
                    !e.price_anomaly
                        && e.verdict.edition_tier == "standard"
                        && e.offer.price_rub.is_some_and(|p| p > 0.0)
                })
                .filter_map(|e| e.offer.price_rub)
                .reduce(f64::min);
            let other_floor = [min_std_other, cheapest_steam_rub]
                .into_iter()
                .flatten()
                .filter(|&p| p >= 200.0)
                .reduce(f64::min);
            if let Some(floor) = other_floor {
                demote_expanded(&mut other_region_offers, &mut rejected_offers, floor);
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
            if be.price_anomaly {
                return None;
            }
            let ep = be.offer.price_rub?;
            match best_std.as_ref().and_then(|bs| bs.offer.price_rub) {
                None => Some(be.clone()),
                Some(sp) if ep <= sp * (1.0 + delta_pct as f64 / 100.0) => Some(be.clone()),
                _ => None,
            }
        });

        let best_other = other_region_offers
            .iter()
            .find(|e| {
                !e.price_anomaly
                    && e.offer.price_rub.is_some()
                    && (is_dlc_query || e.verdict.edition_tier != "dlc")
            })
            .or_else(|| {
                other_region_offers
                    .iter()
                    .find(|e| !e.price_anomaly && e.offer.price_rub.is_some())
            })
            .or_else(|| {
                other_region_offers
                    .iter()
                    .find(|e| e.offer.price_rub.is_some())
            })
            .cloned();
        let best_acc_any = [best_std.as_ref(), best_exp.as_ref()]
            .into_iter()
            .flatten()
            .filter(|x| !x.price_anomaly)
            .filter_map(|x| x.offer.price_rub)
            .fold(None::<f64>, |acc, p| Some(acc.map_or(p, |c| c.min(p))));
        let (other_savings_rub, other_savings_pct) = match (
            best_acc_any,
            best_other
                .as_ref()
                .filter(|e| !e.price_anomaly && (is_dlc_query || e.verdict.edition_tier != "dlc"))
                .and_then(|e| e.offer.price_rub),
        ) {
            (Some(ap), Some(op)) if ap - op > 1.0 && ap > 0.0 => {
                (Some(round1(ap - op)), Some(round1((ap - op) / ap * 100.0)))
            }
            _ => (None, None),
        };

        let all_owned = self.db.find_owned_accounts(steam_app_id, &query);
        let (owned_on_friends, owned_on_accounts): (Vec<_>, Vec<_>) =
            all_owned.into_iter().partition(|o| o.is_friend);
        let wishlisted_by_friends = self.db.find_wishlisted_by_friends(steam_app_id, &query);
        let mut response = SearchResponse {
            search_id: None,
            query: display_query,
            steam_app_id,
            owned_on_accounts,
            owned_on_friends,
            wishlisted_by_friends,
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
