from __future__ import annotations

from typing import Any, Literal, get_args
from urllib.parse import urlparse

from pydantic import BaseModel, Field, field_validator

AccountRegion = Literal["RU", "KZ", "UA", "CIS", "TR", "AR", "US", "EU", "CH", "GLOBAL"]
RegionTag = Literal["GLOBAL", "RU_CIS", "RU_ONLY", "CIS_NO_RU", "KZ_ONLY", "UA_ONLY", "TR_ONLY", "OTHER"]
CurrencyCode = Literal["RUB", "KZT", "UAH", "TRY", "USD", "EUR", "GBP", "PLN", "CHF"]
SUPPORTED_CURRENCIES = frozenset(get_args(CurrencyCode))
DeliveryType = Literal["key", "gift", "account_offline", "service", "other"]
EditionTier = Literal["standard", "expanded", "dlc", "other"]
CollectorStatus = Literal["ok", "empty", "blocked_antibot", "error", "skipped"]
StoreKind = Literal[
    "builtin_steam",
    "builtin_plati",
    "builtin_igrovoy_rt",
    "builtin_iwillplay",
    "builtin_ggsel",
    "builtin_keysforgamers",
    "custom_html",
    "custom_json",
]
SearchMode = Literal["compare_all", "account_only", "custom_regions"]
MatcherMode = Literal["hybrid_all", "openrouter_full", "deterministic"]


def _clean_external_url(v: Any) -> str:
    s = str(v or "").strip()
    if not s:
        return ""
    parsed = urlparse(s)
    if parsed.scheme.lower() not in ("http", "https") or not parsed.netloc:
        return ""
    return s


class Offer(BaseModel):
    offer_id: str
    query: str
    source: str
    source_name: str = ""
    title: str
    description: str = ""
    price_rub: float | None = None
    native_price: float | None = None
    native_currency: str = "RUB"
    original_price_rub: float | None = None
    discount_percent: int | None = None
    url: str
    seller: str | None = None
    seller_rating: float | None = None
    num_sold: int | None = None
    raw_meta: dict[str, Any] = Field(default_factory=dict)

    @field_validator("url", mode="before")
    @classmethod
    def _validate_offer_url(cls, v: Any) -> str:
        return _clean_external_url(v)


class StoreRunMeta(BaseModel):
    store_id: str
    store_name: str
    kind: StoreKind
    status: CollectorStatus
    http_status: int | None = None
    latency_ms: float = 0.0
    offers_count: int = 0
    error_detail: str | None = None


class OfferVerdict(BaseModel):
    offer_id: str
    is_valid_steam_game: bool = False
    is_compatible_with_account: bool = False
    edition_tier: EditionTier = "other"
    delivery_type: DeliveryType = "other"
    region_tag: RegionTag = "OTHER"
    filter_stage: Literal["prefilter", "llm", "deterministic", "steam_official"] = "deterministic"
    reason: str = ""
    matched_accounts: list[str] = Field(default_factory=list)


class EvaluatedOffer(BaseModel):
    offer: Offer
    verdict: OfferVerdict
    vs_steam_rub: float | None = None
    vs_steam_pct: float | None = None
    price_anomaly: bool = False


class OwnedOnAccount(BaseModel):
    account_id: int
    account_name: str
    account_region: str
    matched_by: Literal["app_id", "title"] = "app_id"


class SteamAccount(BaseModel):
    id: int | None = None
    name: str
    region: AccountRegion = "RU"
    currency: CurrencyCode = "RUB"
    allow_gifts: bool = True
    allow_keys: bool = True
    steam_profile_url: str = ""
    steam_id64: str = ""
    owned_games_count: int = 0
    library_synced_at: str | None = None
    notes: str = ""
    is_default: bool = False


class StoreConfig(BaseModel):
    id: str
    name: str
    kind: StoreKind
    enabled: bool = True
    is_builtin: bool = False
    url_template: str = ""
    default_currency: CurrencyCode = "RUB"
    limit: int = Field(default=12, ge=1, le=30)
    # Optional custom_html CSS selectors
    card_selector: str = ""
    title_selector: str = ""
    price_selector: str = ""
    link_selector: str = ""
    desc_selector: str = ""
    # Optional custom_json paths
    items_path: str = ""
    title_field: str = ""
    price_field: str = ""
    url_field: str = ""
    desc_field: str = ""
    notes: str = ""


class LlmProfilePublic(BaseModel):
    id: int
    name: str
    api_provider: str = "openrouter"
    api_base_url: str = "https://openrouter.ai/api/v1"
    has_api_key: bool = False
    api_key_masked: str = ""
    model: str = "nvidia/nemotron-3.5-super-vl:free"
    fallback_models: list[str] = Field(default_factory=list)
    free_only: bool = True
    created_at: str = ""


class LlmProfileCreate(BaseModel):
    name: str
    api_provider: str = "openrouter"
    api_base_url: str = "https://openrouter.ai/api/v1"
    api_key: str | None = None
    use_current_key: bool = True
    model: str = "nvidia/nemotron-3.5-super-vl:free"
    fallback_models: list[str] = Field(default_factory=list)
    free_only: bool = True


class AppSettingsPublic(BaseModel):
    has_api_key: bool
    api_key_masked: str = ""
    api_provider: str = "openrouter"
    api_base_url: str = "https://openrouter.ai/api/v1"
    has_steam_api_key: bool = False
    steam_api_key_masked: str = ""
    model: str = "nvidia/nemotron-3.5-super-vl:free"
    fallback_models: list[str] = Field(default_factory=list)
    free_only: bool = True
    edition_delta_pct: int = 15
    default_matcher_mode: MatcherMode = "hybrid_all"
    default_search_mode: SearchMode = "account_only"
    show_debug_info: bool = False
    show_price_scale: bool = True
    history_limit: int = Field(default=50, ge=10, le=500)
    wishlist_concurrency: int = Field(default=3, ge=1, le=8)


class AppSettingsUpdate(BaseModel):
    api_key: str | None = None
    clear_api_key: bool = False
    api_provider: str | None = None
    api_base_url: str | None = None
    steam_api_key: str | None = None
    clear_steam_api_key: bool = False
    model: str | None = None
    fallback_models: list[str] | None = None
    free_only: bool | None = None
    edition_delta_pct: int | None = None
    default_matcher_mode: MatcherMode | None = None
    default_search_mode: SearchMode | None = None
    show_debug_info: bool | None = None
    show_price_scale: bool | None = None
    history_limit: int | None = Field(default=None, ge=10, le=500)
    wishlist_concurrency: int | None = Field(default=None, ge=1, le=8)


class WishlistItem(BaseModel):
    id: int | None = None
    query: str
    account_id: int | None = None
    steam_app_id: int | None = None
    source: Literal["manual", "steam_wishlist"] = "manual"
    target_price_rub: float | None = None
    last_best_price_rub: float | None = None
    prev_best_price_rub: float | None = None
    last_best_store: str = ""
    last_best_seller: str = ""
    last_best_delivery: str = ""
    last_best_url: str = ""
    last_best_region: str = ""
    last_steam_price_rub: float | None = None
    last_steam_discount_pct: int | None = None
    last_checked_at: str | None = None
    last_check_fallback: bool = False
    owned_on_accounts: list[OwnedOnAccount] = Field(default_factory=list)

    @field_validator("last_best_url", mode="before")
    @classmethod
    def _validate_wl_url(cls, v: Any) -> str:
        return _clean_external_url(v)


class SearchHistoryItem(BaseModel):
    id: int
    query: str
    account_name: str
    account_region: str
    search_mode: str
    matcher_mode: str
    best_account_price_rub: float | None = None
    best_account_store: str = ""
    best_other_price_rub: float | None = None
    best_other_region: str = ""
    total_offers: int = 0
    created_at: str


class SteamRegionalPrice(BaseModel):
    region: str
    currency: str
    app_id: int | None = None
    native_price: float | None = None
    original_native_price: float | None = None
    price_rub: float | None = None
    discount_percent: int | None = None
    title: str = ""
    url: str = ""
    available: bool = False
    note: str = ""

    @field_validator("url", mode="before")
    @classmethod
    def _validate_sr_url(cls, v: Any) -> str:
        return _clean_external_url(v)


class SteamHistoricalLow(BaseModel):
    price_rub: float
    native_price: float | None = None
    native_currency: str = "RUB"
    discount_percent: int | None = None
    recorded_at: str | None = None
    regular_price_increased: bool = False
    hint_code: Literal[
        "at_low",
        "wait_recent_sale",
        "old_record_check_steamdb",
        "base_price_increased",
        "near_low",
    ] = "near_low"
    hint_label: str = ""
    steamdb_url: str = ""
    source: str = "augmented_steam"

    @field_validator("steamdb_url", mode="before")
    @classmethod
    def _validate_steamdb_url(cls, v: Any) -> str:
        return _clean_external_url(v)


class SteamBaseline(BaseModel):
    region: str
    available_in_account_region: bool = False
    account_region_price: SteamRegionalPrice | None = None
    cheapest_steam_price: SteamRegionalPrice | None = None
    regular_price_rub: float | None = None
    best_discount_vs_steam_regular_pct: float | None = None
    best_third_party_price_rub: float | None = None
    best_third_party_store: str = ""
    best_third_party_url: str = ""
    savings_vs_steam_rub: float | None = None
    savings_vs_steam_pct: float | None = None
    verdict: Literal["cheaper_on_stores", "cheaper_in_steam", "steam_unavailable", "no_store_offers"] = "no_store_offers"

    @field_validator("best_third_party_url", mode="before")
    @classmethod
    def _validate_best_tp_url(cls, v: Any) -> str:
        return _clean_external_url(v)


class SearchRequest(BaseModel):
    query: str
    account_id: int | None = None
    search_mode: SearchMode = "account_only"
    custom_regions: list[str] = Field(default_factory=list)
    matcher_mode: MatcherMode = "hybrid_all"
    store_ids: list[str] | None = None
    save_history: bool = True


class SearchResponse(BaseModel):
    search_id: int | None = None
    query: str
    steam_app_id: int | None = None
    owned_on_accounts: list[OwnedOnAccount] = Field(default_factory=list)
    steam_baseline: SteamBaseline | None = None
    steam_historical_low: SteamHistoricalLow | None = None
    account: SteamAccount
    search_mode: SearchMode
    matcher_mode: str
    effective_matcher: str
    notice: str | None = None
    models_used: list[str] = Field(default_factory=list)
    llm_calls: int = 0
    llm_retries_429: int = 0
    llm_errors: int = 0
    latency_total_ms: float = 0.0
    latency_llm_ms: float = 0.0
    prefiltered_count: int = 0
    llm_candidates_count: int = 0
    fx_rates_source: str = "fallback"
    fx_rates: dict[str, float] = Field(default_factory=dict)
    store_runs: list[StoreRunMeta] = Field(default_factory=list)
    best_standard: EvaluatedOffer | None = None
    best_expanded: EvaluatedOffer | None = None
    recommended_edition: EvaluatedOffer | None = None
    edition_delta_pct: int = 15
    best_other_region: EvaluatedOffer | None = None
    other_region_savings_rub: float | None = None
    other_region_savings_pct: float | None = None
    account_offers: list[EvaluatedOffer] = Field(default_factory=list)
    other_region_offers: list[EvaluatedOffer] = Field(default_factory=list)
    steam_regional: list[SteamRegionalPrice] = Field(default_factory=list)
    rejected_offers: list[EvaluatedOffer] = Field(default_factory=list)
    created_at: str
