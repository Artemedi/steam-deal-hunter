//! Shared domain types matching Python Pydantic JSON contracts 1:1.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

/// Currency codes accepted by account/store forms and store analysis.
pub const SUPPORTED_CURRENCIES: &[&str] = &[
    "RUB", "KZT", "UAH", "TRY", "USD", "EUR", "GBP", "PLN", "CHF", "BYN",
];

/// Round a floating-point value to 1 decimal place (avoids IEEE-754 display tails).
///
/// ```
/// assert_eq!(steam_deal_hunter::models::round1(12.349), 12.3);
/// ```
pub fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Round a floating-point value to 2 decimal places.
///
/// ```
/// assert_eq!(steam_deal_hunter::models::round2(12.345), 12.35);
/// ```
pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Allow only well-formed `http://` or `https://` URLs with a non-empty host.
///
/// ```
/// use steam_deal_hunter::models::clean_external_url;
/// assert_eq!(clean_external_url("javascript:alert(1)"), "");
/// assert_eq!(clean_external_url("https://store.steampowered.com/app/105600/"), "https://store.steampowered.com/app/105600/");
/// ```
pub fn clean_external_url(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    let Ok(parsed) = Url::parse(s) else {
        return String::new();
    };
    match parsed.scheme() {
        "http" | "https" if parsed.host_str().is_some_and(|h| !h.is_empty()) => s.to_string(),
        _ => String::new(),
    }
}

fn default_rub() -> String {
    "RUB".to_string()
}

fn default_true() -> bool {
    true
}

fn default_openrouter() -> String {
    "openrouter".to_string()
}

fn default_openrouter_base() -> String {
    "https://openrouter.ai/api/v1".to_string()
}

/// Default OpenRouter model identifier.
pub const DEFAULT_MODEL: &str = "nvidia/nemotron-3.5-super-vl:free";

fn default_model() -> String {
    DEFAULT_MODEL.to_string()
}

fn default_edition_delta() -> i32 {
    15
}

fn default_history_limit() -> i32 {
    50
}

fn default_wishlist_concurrency() -> i32 {
    3
}

fn default_store_limit() -> i32 {
    12
}

fn default_manual_source() -> String {
    "manual".to_string()
}

fn default_matcher_mode() -> String {
    "hybrid_all".to_string()
}

fn default_search_mode() -> String {
    "account_only".to_string()
}

fn default_ru() -> String {
    "RU".to_string()
}

fn default_other_upper() -> String {
    "OTHER".to_string()
}

fn default_other_lower() -> String {
    "other".to_string()
}

fn default_det() -> String {
    "deterministic".to_string()
}

fn default_fallback_str() -> String {
    "fallback".to_string()
}

fn default_no_store_offers() -> String {
    "no_store_offers".to_string()
}

fn default_near_low() -> String {
    "near_low".to_string()
}

fn default_aug_steam() -> String {
    "augmented_steam".to_string()
}

fn default_app_id_match() -> String {
    "app_id".to_string()
}

/// Marketplace or official Steam listing.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Offer {
    pub offer_id: String,
    pub query: String,
    pub source: String,
    #[serde(default)]
    pub source_name: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub price_rub: Option<f64>,
    #[serde(default)]
    pub native_price: Option<f64>,
    #[serde(default = "default_rub")]
    pub native_currency: String,
    #[serde(default)]
    pub original_price_rub: Option<f64>,
    #[serde(default)]
    pub discount_percent: Option<i32>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub seller: Option<String>,
    #[serde(default)]
    pub seller_rating: Option<f64>,
    #[serde(default)]
    pub num_sold: Option<i64>,
    #[serde(default)]
    pub raw_meta: HashMap<String, Value>,
}

impl Offer {
    /// Sanitize `url` in-place so unsafe schemes never leak into JSON output.
    pub fn sanitize_url(mut self) -> Self {
        self.url = clean_external_url(&self.url);
        self
    }
}

/// Execution telemetry for one store collector during a search.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreRunMeta {
    pub store_id: String,
    pub store_name: String,
    pub kind: String,
    pub status: String,
    #[serde(default)]
    pub http_status: Option<u16>,
    #[serde(default)]
    pub latency_ms: f64,
    #[serde(default)]
    pub offers_count: usize,
    #[serde(default)]
    pub error_detail: Option<String>,
}

/// Classification verdict produced by prefilter, deterministic rules, LLM, or Steam official.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferVerdict {
    pub offer_id: String,
    #[serde(default)]
    pub is_valid_steam_game: bool,
    #[serde(default)]
    pub is_compatible_with_account: bool,
    #[serde(default = "default_other_lower")]
    pub edition_tier: String,
    #[serde(default = "default_other_lower")]
    pub delivery_type: String,
    #[serde(default = "default_other_upper")]
    pub region_tag: String,
    #[serde(default = "default_det")]
    pub filter_stage: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub matched_accounts: Vec<String>,
}

/// Offer paired with its verdict and Steam price delta.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluatedOffer {
    pub offer: Offer,
    pub verdict: OfferVerdict,
    #[serde(default)]
    pub vs_steam_rub: Option<f64>,
    #[serde(default)]
    pub vs_steam_pct: Option<f64>,
    #[serde(default)]
    pub price_anomaly: bool,
}

/// Indicates that a game is already owned on one of the user's synced Steam accounts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OwnedOnAccount {
    pub account_id: i64,
    pub account_name: String,
    pub account_region: String,
    #[serde(default = "default_app_id_match")]
    pub matched_by: String,
    #[serde(default)]
    pub is_friend: bool,
}

/// Friend profile that has the searched game in its imported wishlist.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FriendWishlistHit {
    pub account_id: i64,
    pub account_name: String,
    pub account_region: String,
    #[serde(default)]
    pub profile_country: String,
    #[serde(default)]
    pub already_owned: bool,
}

/// User Steam account profile.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteamAccount {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    #[serde(default = "default_ru")]
    pub region: String,
    #[serde(default = "default_rub")]
    pub currency: String,
    #[serde(default = "default_true")]
    pub allow_gifts: bool,
    #[serde(default = "default_true")]
    pub allow_keys: bool,
    #[serde(default)]
    pub steam_profile_url: String,
    #[serde(default)]
    pub steam_id64: String,
    #[serde(default)]
    pub owned_games_count: i64,
    #[serde(default)]
    pub library_synced_at: Option<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_friend: bool,
    #[serde(default)]
    pub profile_country: String,
}

/// Storefront connector configuration (built-in or custom HTML/JSON).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub is_builtin: bool,
    #[serde(default)]
    pub url_template: String,
    #[serde(default = "default_rub")]
    pub default_currency: String,
    #[serde(default = "default_store_limit")]
    pub limit: i32,
    #[serde(default)]
    pub card_selector: String,
    #[serde(default)]
    pub title_selector: String,
    #[serde(default)]
    pub price_selector: String,
    #[serde(default)]
    pub link_selector: String,
    #[serde(default)]
    pub desc_selector: String,
    #[serde(default)]
    pub items_path: String,
    #[serde(default)]
    pub title_field: String,
    #[serde(default)]
    pub price_field: String,
    #[serde(default)]
    pub url_field: String,
    #[serde(default)]
    pub desc_field: String,
    #[serde(default)]
    pub notes: String,
}

/// Public representation of a saved LLM profile (API key masked).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmProfilePublic {
    pub id: i64,
    pub name: String,
    #[serde(default = "default_openrouter")]
    pub api_provider: String,
    #[serde(default = "default_openrouter_base")]
    pub api_base_url: String,
    #[serde(default)]
    pub has_api_key: bool,
    #[serde(default)]
    pub api_key_masked: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub fallback_models: Vec<String>,
    #[serde(default = "default_true")]
    pub free_only: bool,
    #[serde(default)]
    pub created_at: String,
}

/// Payload for creating or updating a saved LLM profile.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmProfileCreate {
    pub name: String,
    #[serde(default = "default_openrouter")]
    pub api_provider: String,
    #[serde(default = "default_openrouter_base")]
    pub api_base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default = "default_true")]
    pub use_current_key: bool,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub fallback_models: Vec<String>,
    #[serde(default = "default_true")]
    pub free_only: bool,
}

/// Public settings sent to the browser (secret keys masked).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettingsPublic {
    pub has_api_key: bool,
    #[serde(default)]
    pub api_key_masked: String,
    #[serde(default = "default_openrouter")]
    pub api_provider: String,
    #[serde(default = "default_openrouter_base")]
    pub api_base_url: String,
    #[serde(default)]
    pub has_steam_api_key: bool,
    #[serde(default)]
    pub steam_api_key_masked: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub fallback_models: Vec<String>,
    #[serde(default = "default_true")]
    pub free_only: bool,
    #[serde(default = "default_edition_delta")]
    pub edition_delta_pct: i32,
    #[serde(default = "default_matcher_mode")]
    pub default_matcher_mode: String,
    #[serde(default = "default_search_mode")]
    pub default_search_mode: String,
    #[serde(default)]
    pub show_debug_info: bool,
    #[serde(default = "default_true")]
    pub show_price_scale: bool,
    #[serde(default = "default_history_limit")]
    pub history_limit: i32,
    #[serde(default = "default_wishlist_concurrency")]
    pub wishlist_concurrency: i32,
}

/// Partial settings update payload.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppSettingsUpdate {
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    #[serde(default)]
    pub api_provider: Option<String>,
    #[serde(default)]
    pub api_base_url: Option<String>,
    #[serde(default)]
    pub steam_api_key: Option<String>,
    #[serde(default)]
    pub clear_steam_api_key: bool,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub fallback_models: Option<Vec<String>>,
    #[serde(default)]
    pub free_only: Option<bool>,
    #[serde(default)]
    pub edition_delta_pct: Option<i32>,
    #[serde(default)]
    pub default_matcher_mode: Option<String>,
    #[serde(default)]
    pub default_search_mode: Option<String>,
    #[serde(default)]
    pub show_debug_info: Option<bool>,
    #[serde(default)]
    pub show_price_scale: Option<bool>,
    #[serde(default)]
    pub history_limit: Option<i32>,
    #[serde(default)]
    pub wishlist_concurrency: Option<i32>,
}

/// Tracked wishlist entry.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WishlistItem {
    #[serde(default)]
    pub id: Option<i64>,
    pub query: String,
    #[serde(default)]
    pub account_id: Option<i64>,
    #[serde(default)]
    pub steam_app_id: Option<i64>,
    #[serde(default = "default_manual_source")]
    pub source: String,
    #[serde(default)]
    pub target_price_rub: Option<f64>,
    #[serde(default)]
    pub last_best_price_rub: Option<f64>,
    #[serde(default)]
    pub prev_best_price_rub: Option<f64>,
    #[serde(default)]
    pub last_best_store: String,
    #[serde(default)]
    pub last_best_seller: String,
    #[serde(default)]
    pub last_best_delivery: String,
    #[serde(default)]
    pub last_best_url: String,
    #[serde(default)]
    pub last_best_region: String,
    #[serde(default)]
    pub last_steam_price_rub: Option<f64>,
    #[serde(default)]
    pub last_steam_discount_pct: Option<i32>,
    #[serde(default)]
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub last_check_fallback: bool,
    #[serde(default)]
    pub owned_on_accounts: Vec<OwnedOnAccount>,
}

/// Compact search history row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHistoryItem {
    pub id: i64,
    pub query: String,
    pub account_name: String,
    pub account_region: String,
    pub search_mode: String,
    pub matcher_mode: String,
    #[serde(default)]
    pub best_account_price_rub: Option<f64>,
    #[serde(default)]
    pub best_account_store: String,
    #[serde(default)]
    pub best_other_price_rub: Option<f64>,
    #[serde(default)]
    pub best_other_region: String,
    #[serde(default)]
    pub total_offers: i64,
    pub created_at: String,
}

/// Official Steam regional price row.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SteamRegionalPrice {
    pub region: String,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub app_id: Option<i64>,
    #[serde(default)]
    pub native_price: Option<f64>,
    #[serde(default)]
    pub original_native_price: Option<f64>,
    #[serde(default)]
    pub price_rub: Option<f64>,
    #[serde(default)]
    pub discount_percent: Option<i32>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub note: String,
}

/// Historical low from Augmented Steam API v2.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteamHistoricalLow {
    pub price_rub: f64,
    #[serde(default)]
    pub native_price: Option<f64>,
    #[serde(default = "default_rub")]
    pub native_currency: String,
    #[serde(default)]
    pub discount_percent: Option<i32>,
    #[serde(default)]
    pub recorded_at: Option<String>,
    #[serde(default)]
    pub regular_price_increased: bool,
    #[serde(default = "default_near_low")]
    pub hint_code: String,
    #[serde(default)]
    pub hint_label: String,
    #[serde(default)]
    pub steamdb_url: String,
    #[serde(default = "default_aug_steam")]
    pub source: String,
}

/// Comparison baseline against official Steam storefront price.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteamBaseline {
    pub region: String,
    #[serde(default)]
    pub available_in_account_region: bool,
    #[serde(default)]
    pub account_region_price: Option<SteamRegionalPrice>,
    #[serde(default)]
    pub cheapest_steam_price: Option<SteamRegionalPrice>,
    #[serde(default)]
    pub regular_price_rub: Option<f64>,
    #[serde(default)]
    pub best_discount_vs_steam_regular_pct: Option<f64>,
    #[serde(default)]
    pub best_third_party_price_rub: Option<f64>,
    #[serde(default)]
    pub best_third_party_store: String,
    #[serde(default)]
    pub best_third_party_url: String,
    #[serde(default)]
    pub savings_vs_steam_rub: Option<f64>,
    #[serde(default)]
    pub savings_vs_steam_pct: Option<f64>,
    #[serde(default = "default_no_store_offers")]
    pub verdict: String,
}

/// Incoming search request payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    #[serde(default)]
    pub account_id: Option<i64>,
    #[serde(default = "default_search_mode")]
    pub search_mode: String,
    #[serde(default)]
    pub custom_regions: Vec<String>,
    #[serde(default = "default_matcher_mode")]
    pub matcher_mode: String,
    #[serde(default)]
    pub store_ids: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub save_history: bool,
}

/// Complete search result returned by `/api/search` and stored in `search_history`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    #[serde(default)]
    pub search_id: Option<i64>,
    pub query: String,
    #[serde(default)]
    pub steam_app_id: Option<i64>,
    #[serde(default)]
    pub owned_on_accounts: Vec<OwnedOnAccount>,
    #[serde(default)]
    pub owned_on_friends: Vec<OwnedOnAccount>,
    #[serde(default)]
    pub wishlisted_by_friends: Vec<FriendWishlistHit>,
    #[serde(default)]
    pub steam_baseline: Option<SteamBaseline>,
    #[serde(default)]
    pub steam_historical_low: Option<SteamHistoricalLow>,
    pub account: SteamAccount,
    pub search_mode: String,
    pub matcher_mode: String,
    pub effective_matcher: String,
    #[serde(default)]
    pub notice: Option<String>,
    #[serde(default)]
    pub models_used: Vec<String>,
    #[serde(default)]
    pub llm_calls: i32,
    #[serde(default)]
    pub llm_retries_429: i32,
    #[serde(default)]
    pub llm_errors: i32,
    #[serde(default)]
    pub latency_total_ms: f64,
    #[serde(default)]
    pub latency_llm_ms: f64,
    #[serde(default)]
    pub prefiltered_count: usize,
    #[serde(default)]
    pub llm_candidates_count: usize,
    #[serde(default = "default_fallback_str")]
    pub fx_rates_source: String,
    #[serde(default)]
    pub fx_rates: HashMap<String, f64>,
    #[serde(default)]
    pub store_runs: Vec<StoreRunMeta>,
    #[serde(default)]
    pub best_standard: Option<EvaluatedOffer>,
    #[serde(default)]
    pub best_expanded: Option<EvaluatedOffer>,
    #[serde(default)]
    pub recommended_edition: Option<EvaluatedOffer>,
    #[serde(default = "default_edition_delta")]
    pub edition_delta_pct: i32,
    #[serde(default)]
    pub best_other_region: Option<EvaluatedOffer>,
    #[serde(default)]
    pub other_region_savings_rub: Option<f64>,
    #[serde(default)]
    pub other_region_savings_pct: Option<f64>,
    #[serde(default)]
    pub account_offers: Vec<EvaluatedOffer>,
    #[serde(default)]
    pub other_region_offers: Vec<EvaluatedOffer>,
    #[serde(default)]
    pub steam_regional: Vec<SteamRegionalPrice>,
    #[serde(default)]
    pub rejected_offers: Vec<EvaluatedOffer>,
    pub created_at: String,
}
