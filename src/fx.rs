//! Daily CBR currency converter with 6-hour caching and offline fallback rates.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::Mutex;

use crate::models::round1;

/// Daily Central Bank of Russia JSON endpoint.
pub const CBR_URL: &str = "https://www.cbr-xml-daily.ru/daily_json.js";

const CACHE_TTL: Duration = Duration::from_secs(6 * 3600);
const FAIL_BACKOFF: Duration = Duration::from_secs(120);

/// Built-in fallback conversion rates (RUB per 1 unit of foreign currency).
pub fn fallback_rates() -> HashMap<String, f64> {
    [
        ("RUB", 1.0),
        ("RUR", 1.0),
        ("USD", 83.2),
        ("EUR", 89.1),
        ("GBP", 105.4),
        ("KZT", 0.1797),
        ("UAH", 1.84),
        ("TRY", 1.62),
        ("PLN", 20.8),
        ("BYN", 25.4),
        ("CNY", 11.5),
        ("JPY", 0.55),
        ("BRL", 14.3),
        ("CAD", 58.2),
        ("AUD", 52.6),
        ("HKD", 10.7),
        ("TWD", 2.55),
        ("MXN", 4.15),
        ("ARS", 0.078),
        ("CHF", 94.0),
        ("INR", 0.96),
        ("KRW", 0.058),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

struct FxState {
    rates: HashMap<String, f64>,
    source: String,
    updated_at: Option<Instant>,
    failed_at: Option<Instant>,
}

/// Thread-safe FX rate cache and RUB converter.
#[derive(Clone)]
pub struct FxConverter {
    state: Arc<Mutex<FxState>>,
    fallbacks: Arc<HashMap<String, f64>>,
    client: reqwest::Client,
}

impl Default for FxConverter {
    fn default() -> Self {
        Self::new()
    }
}

impl FxConverter {
    /// Construct a new FX converter initialized with built-in fallback rates.
    pub fn new() -> Self {
        let fb = fallback_rates();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            .build()
            .unwrap_or_default();
        Self {
            state: Arc::new(Mutex::new(FxState {
                rates: fb.clone(),
                source: "fallback".to_string(),
                updated_at: None,
                failed_at: None,
            })),
            fallbacks: Arc::new(fb),
            client,
        }
    }

    /// Return current rates map and its source (`"cbr"` or `"fallback"`).
    pub async fn get_rates(&self) -> (HashMap<String, f64>, String) {
        let now = Instant::now();
        let mut guard = self.state.lock().await;
        if guard.source == "cbr"
            && guard
                .updated_at
                .is_some_and(|t| now.duration_since(t) < CACHE_TTL)
        {
            return (guard.rates.clone(), guard.source.clone());
        }
        if guard
            .failed_at
            .is_some_and(|t| now.duration_since(t) < FAIL_BACKOFF)
        {
            return (guard.rates.clone(), guard.source.clone());
        }

        if let Ok(resp) = self.client.get(CBR_URL).send().await {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<Value>().await {
                    if let Some(valute) = json.get("Valute").and_then(Value::as_object) {
                        let mut fresh = self.fallbacks.as_ref().clone();
                        let mut cbr_count = 0usize;
                        for (code, entry) in valute {
                            let val = entry.get("Value").and_then(Value::as_f64);
                            let nom = entry.get("Nominal").and_then(Value::as_f64);
                            if let (Some(v), Some(n)) = (val, nom) {
                                if n > 0.0 && v > 0.0 {
                                    let rate = ((v / n) * 1_000_000.0).round() / 1_000_000.0;
                                    fresh.insert(code.to_ascii_uppercase(), rate);
                                    cbr_count += 1;
                                }
                            }
                        }
                        if cbr_count >= 2 {
                            guard.rates = fresh;
                            guard.source = "cbr".to_string();
                            guard.updated_at = Some(now);
                            guard.failed_at = None;
                            return (guard.rates.clone(), guard.source.clone());
                        }
                    }
                }
            }
        }
        guard.failed_at = Some(now);
        (guard.rates.clone(), guard.source.clone())
    }

    /// Convert an amount in `currency` into RUB rounded to 1 decimal place.
    ///
    /// ```
    /// let fx = steam_deal_hunter::fx::FxConverter::new();
    /// assert_eq!(fx.to_rub(Some(10.0), Some("USD"), None), Some(832.0));
    /// assert_eq!(fx.to_rub(Some(500.0), Some("RUR"), None), Some(500.0));
    /// assert_eq!(fx.to_rub(Some(10.0), Some("ZZZ"), None), None);
    /// ```
    pub fn to_rub(
        &self,
        amount: Option<f64>,
        currency: Option<&str>,
        rates: Option<&HashMap<String, f64>>,
    ) -> Option<f64> {
        let amt = amount?;
        let mut code = currency.unwrap_or("RUB").trim().to_ascii_uppercase();
        if code == "RUR" {
            code = "RUB".to_string();
        }
        let rate = rates
            .and_then(|m| m.get(&code).copied())
            .or_else(|| self.fallbacks.get(&code).copied())?;
        Some(round1(amt * rate))
    }
}

/// Return display symbol for a currency code.
///
/// ```
/// assert_eq!(steam_deal_hunter::fx::format_native_symbol("KZT"), "₸");
/// assert_eq!(steam_deal_hunter::fx::format_native_symbol("RUB"), "₽");
/// ```
pub fn format_native_symbol(currency: &str) -> &'static str {
    match currency.to_ascii_uppercase().as_str() {
        "RUB" | "RUR" => "₽",
        "KZT" => "₸",
        "UAH" => "₴",
        "TRY" => "₺",
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "PLN" => "zł",
        _ => "",
    }
}
