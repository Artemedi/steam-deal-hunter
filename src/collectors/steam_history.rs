//! Augmented Steam API v2 historical low collector with per-instance 429 cooldown
//! (fixes the legacy Python global semaphore leak and unsynchronized cooldown flag).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tokio::sync::{Mutex, Semaphore};

use crate::db::Database;
use crate::fx::FxConverter;
use crate::logging::{log_msg, LogLevel};
use crate::matchers::rules::account_region_to_cc;
use crate::models::{round1, SteamHistoricalLow, SteamRegionalPrice};
use crate::security::DEFAULT_USER_AGENT;

pub const AUGMENTED_STEAM_URL: &str = "https://api.augmentedsteam.com/prices/v2";
const CACHE_TTL_SEC: f64 = 43_200.0;
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(60);
const RECENT_SALE_DAYS: i64 = 180;

/// Per-service client holding isolated semaphore and HTTP 429 cooldown state.
#[derive(Clone)]
pub struct SteamHistoryClient {
    sem: Arc<Semaphore>,
    rate_limited_until: Arc<Mutex<Option<Instant>>>,
    client: reqwest::Client,
}

impl Default for SteamHistoryClient {
    fn default() -> Self {
        Self::new()
    }
}

impl SteamHistoryClient {
    /// Construct a new isolated Augmented Steam client.
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .user_agent(DEFAULT_USER_AGENT)
            .build()
            .unwrap_or_default();
        Self {
            sem: Arc::new(Semaphore::new(2)),
            rate_limited_until: Arc::new(Mutex::new(None)),
            client,
        }
    }

    /// Fetch the historical low for `app_id` using 12h SQLite cache and 429 cooldown fallback.
    pub async fn fetch_historical_low(
        &self,
        app_id: i64,
        account_region: &str,
        acc_steam_row: Option<&SteamRegionalPrice>,
        fx: &FxConverter,
        rates: &HashMap<String, f64>,
        db: Option<&Database>,
    ) -> Option<SteamHistoricalLow> {
        if app_id <= 0 {
            return None;
        }
        let cc = account_region_to_cc(account_region);
        let mut stale_entry = None;
        let mut entry = None;

        if let Some(d) = db {
            entry = d.get_steam_history_cache(app_id, cc, CACHE_TTL_SEC);
            if entry.is_none() {
                stale_entry = d.get_steam_history_cache(app_id, cc, 86_400.0 * 14.0);
            }
        }

        if entry.is_none() {
            let cooling = self
                .rate_limited_until
                .lock()
                .await
                .is_some_and(|until| Instant::now() < until);
            if cooling {
                log_msg(
                    LogLevel::Debug,
                    "deal_hunter.steam_history",
                    &format!("Augmented Steam skipped (429 cooldown) app_id={app_id} cc={cc}"),
                );
                entry = stale_entry;
            } else {
                let _p = self.sem.acquire().await.ok();
                let cooling_after = self
                    .rate_limited_until
                    .lock()
                    .await
                    .is_some_and(|until| Instant::now() < until);
                if cooling_after {
                    log_msg(
                        LogLevel::Debug,
                        "deal_hunter.steam_history",
                        &format!(
                            "Augmented Steam skipped after queue (429 cooldown) app_id={app_id} cc={cc}"
                        ),
                    );
                    entry = stale_entry;
                } else {
                    let resp = self
                        .client
                        .post(AUGMENTED_STEAM_URL)
                        .json(&json!({"country": cc, "apps": [app_id], "shops": [61], "voucher": false}))
                        .send()
                        .await;
                    match resp {
                        Ok(r) if r.status().as_u16() == 429 => {
                            *self.rate_limited_until.lock().await =
                                Some(Instant::now() + RATE_LIMIT_COOLDOWN);
                            log_msg(
                                LogLevel::Warning,
                                "deal_hunter.steam_history",
                                &format!(
                                    "Augmented Steam API HTTP 429 for app_id={app_id} cc={cc}"
                                ),
                            );
                            entry = stale_entry;
                        }
                        Ok(r) if r.status().is_success() => {
                            let key = format!("app/{app_id}");
                            let raw = r
                                .json::<Value>()
                                .await
                                .ok()
                                .and_then(|v| v["prices"].get(&key).cloned())
                                .filter(Value::is_object);
                            if let Some(e) = raw {
                                if let Some(d) = db {
                                    d.set_steam_history_cache(app_id, cc, &e);
                                }
                                entry = Some(e);
                            } else {
                                entry = stale_entry;
                            }
                        }
                        _ => entry = stale_entry,
                    }
                }
            }
        }

        build_historical_low(app_id, &entry?, acc_steam_row, fx, rates)
    }
}

/// Convert an Augmented Steam price entry into a [`SteamHistoricalLow`] verdict.
pub fn build_historical_low(
    app_id: i64,
    entry: &Value,
    acc_steam_row: Option<&SteamRegionalPrice>,
    fx: &FxConverter,
    rates: &HashMap<String, f64>,
) -> Option<SteamHistoricalLow> {
    let lowest = entry.get("lowest")?.as_object()?;
    let low_price_obj = lowest.get("price").and_then(Value::as_object);
    let low_reg_obj = lowest.get("regular").and_then(Value::as_object);
    let cur_reg_obj = entry
        .get("current")
        .and_then(|c| c.get("regular"))
        .and_then(Value::as_object);

    let low_amount = low_price_obj
        .and_then(|o| o.get("amount"))
        .and_then(Value::as_f64)
        .filter(|&v| v >= 0.0)?;
    let low_curr = low_price_obj
        .and_then(|o| o.get("currency"))
        .and_then(Value::as_str)
        .unwrap_or("USD")
        .to_ascii_uppercase();
    let low_reg = low_reg_obj
        .and_then(|o| o.get("amount"))
        .and_then(Value::as_f64);
    let cur_reg = cur_reg_obj
        .and_then(|o| o.get("amount"))
        .and_then(Value::as_f64);
    let low_cut = lowest
        .get("cut")
        .and_then(Value::as_f64)
        .map(|v| v.round().abs() as i32);

    let recorded_dt = lowest
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let recorded_iso = recorded_dt.map(|d| d.to_rfc3339());
    let days_ago = recorded_dt.map(|d| (Utc::now() - d).num_days());

    let regular_price_increased =
        matches!((low_reg, cur_reg), (Some(lr), Some(cr)) if cr > 0.0 && lr < cr * 0.95);
    let acc_avail = acc_steam_row.is_some_and(|r| r.available && r.price_rub.is_some());
    let acc_reg_rub = acc_steam_row.and_then(|r| {
        if !acc_avail {
            return None;
        }
        let nat = r.original_native_price.or(r.native_price)?;
        fx.to_rub(Some(nat), Some(&r.currency), Some(rates))
    });

    let mut low_rub = None;
    if let Some(r) = acc_steam_row {
        if acc_avail && low_curr == r.currency.to_ascii_uppercase() && !regular_price_increased {
            low_rub = fx.to_rub(Some(low_amount), Some(&low_curr), Some(rates));
        }
    }
    if low_rub.is_none() {
        if let Some(ar) = acc_reg_rub.filter(|&v| v > 0.0) {
            if !regular_price_increased {
                if let Some(cut) = low_cut {
                    low_rub = Some(round1(ar * (1.0 - cut as f64 / 100.0)));
                }
            } else if let Some(cr) = cur_reg.filter(|&v| v > 0.0) {
                low_rub = Some(round1(ar * (low_amount / cr)));
            }
        }
    }
    let price_rub =
        round1(low_rub.or_else(|| fx.to_rub(Some(low_amount), Some(&low_curr), Some(rates)))?);
    let cur_rub = acc_steam_row
        .filter(|_| acc_avail)
        .and_then(|r| r.price_rub);
    let cur_cut = acc_steam_row
        .and_then(|r| r.discount_percent)
        .map(i32::abs)
        .unwrap_or(0);

    let (hint_code, hint_label) = if !acc_avail {
        (
            "old_record_check_steamdb",
            "Нет в Steam вашего региона — ориентир по другим регионам / SteamDB".to_string(),
        )
    } else if regular_price_increased && low_cut.is_some_and(|c| c <= cur_cut) {
        (
            "base_price_increased",
            "Базовая цена выросла — старой цены не ждать".to_string(),
        )
    } else if cur_rub.is_some_and(|cr| cr <= price_rub + 2.0) {
        ("at_low", "Сейчас минимальная цена в Steam".to_string())
    } else if let Some(cut) = low_cut.filter(|&c| c > cur_cut) {
        if days_ago.is_some_and(|d| d < RECENT_SALE_DAYS) {
            (
                "wait_recent_sale",
                format!("Скидка −{cut}% была недавно — стоит подождать"),
            )
        } else {
            (
                "old_record_check_steamdb",
                format!("Рекорд −{cut}% был давно — проверьте график SteamDB"),
            )
        }
    } else {
        (
            "near_low",
            "Ниже текущей цены Steam — сравните на SteamDB".to_string(),
        )
    };

    Some(SteamHistoricalLow {
        price_rub,
        native_price: Some(low_amount),
        native_currency: low_curr,
        discount_percent: low_cut.map(|c| -c),
        recorded_at: recorded_iso,
        regular_price_increased,
        hint_code: hint_code.into(),
        hint_label,
        steamdb_url: format!("https://steamdb.info/app/{app_id}/"),
        source: "augmented_steam".into(),
    })
}
