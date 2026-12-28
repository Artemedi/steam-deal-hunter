//! Steam baseline summary computation and profile/wishlist sync helpers.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::collectors::steam_profile::{
    fetch_owned_games, fetch_steam_wishlist, resolve_steam_id64,
};
use crate::fx::FxConverter;
use crate::models::{round1, EvaluatedOffer, SteamBaseline, SteamRegionalPrice};
use crate::service::DealHunterService;

/// Build the Steam storefront baseline comparison against the best third-party offer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_steam_baseline(
    fx: &FxConverter,
    rates: &HashMap<String, f64>,
    acc_cc: &str,
    steam_regional: &[SteamRegionalPrice],
    available_steam: &[&SteamRegionalPrice],
    acc_steam_row: Option<&SteamRegionalPrice>,
    account_offers: &[EvaluatedOffer],
    best_third_party: Option<&EvaluatedOffer>,
) -> Option<SteamBaseline> {
    if steam_regional.is_empty() && best_third_party.is_none() {
        return None;
    }
    let cheapest_steam = available_steam
        .iter()
        .copied()
        .min_by(|a, b| {
            a.price_rub
                .unwrap_or(1e12)
                .partial_cmp(&b.price_rub.unwrap_or(1e12))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .cloned();

    let mut reg_rub = None;
    let mut best_vs_reg_pct = None;
    if let Some(sr) = acc_steam_row {
        if let Some(sp) = sr.price_rub {
            reg_rub = if sr
                .original_native_price
                .is_some_and(|o| o > sr.native_price.unwrap_or(0.0))
            {
                fx.to_rub(sr.original_native_price, Some(&sr.currency), Some(rates))
            } else {
                Some(sp)
            };
            let best_tp_std = account_offers.iter().find(|e| {
                e.offer.source != "steam_official"
                    && !e.price_anomaly
                    && e.offer.price_rub.is_some()
                    && matches!(e.verdict.edition_tier.as_str(), "standard" | "dlc")
            });
            if let (Some(rr), Some(btp)) = (reg_rub, best_tp_std) {
                if rr > 0.0 {
                    best_vs_reg_pct =
                        Some(round1((1.0 - btp.offer.price_rub.unwrap() / rr) * 100.0));
                }
            }
        }
    }
    let (s_rub, s_pct, verdict) = match (
        acc_steam_row.and_then(|r| r.price_rub),
        best_third_party.and_then(|e| e.offer.price_rub),
    ) {
        (Some(st_p), Some(tp_p)) => {
            let diff = st_p - tp_p;
            let pct = if st_p > 0.0 {
                round1(diff / st_p * 100.0)
            } else {
                0.0
            };
            (
                Some(round1(diff)),
                Some(pct),
                if diff > 1.0 {
                    "cheaper_on_stores"
                } else if diff < -1.0 {
                    "cheaper_in_steam"
                } else {
                    "same_as_steam"
                },
            )
        }
        (Some(_), None) => (None, None, "no_store_offers"),
        _ => (None, None, "steam_unavailable"),
    };
    Some(SteamBaseline {
        region: acc_cc.to_string(),
        available_in_account_region: acc_steam_row.is_some(),
        account_region_price: acc_steam_row.cloned(),
        cheapest_steam_price: cheapest_steam,
        regular_price_rub: reg_rub.map(round1),
        best_discount_vs_steam_regular_pct: best_vs_reg_pct,
        best_third_party_price_rub: best_third_party.and_then(|e| e.offer.price_rub),
        best_third_party_store: best_third_party
            .map(|e| e.offer.source_name.clone())
            .unwrap_or_default(),
        best_third_party_url: best_third_party
            .map(|e| e.offer.url.clone())
            .unwrap_or_default(),
        savings_vs_steam_rub: s_rub,
        savings_vs_steam_pct: s_pct,
        verdict: verdict.into(),
    })
}

impl DealHunterService {
    /// Sync owned games for a Steam account.
    pub async fn sync_account_library(&self, account_id: i64) -> Result<Value, String> {
        let acc = self
            .db
            .get_account_by_id(account_id)
            .ok_or_else(|| "Аккаунт не найден.".to_string())?;
        let key = self.db.get_raw_settings().steam_api_key;
        let sid = if !acc.steam_id64.is_empty() {
            acc.steam_id64
        } else {
            resolve_steam_id64(&acc.steam_profile_url, &key).await?
        };
        let games = fetch_owned_games(&sid, &key).await?;
        let count = games.len();
        let updated = self.db.replace_owned_games(account_id, &sid, &games)?;
        Ok(json!({
            "account": updated,
            "steam_id64": sid,
            "owned_games_count": count,
        }))
    }

    /// Import public Steam wishlist items for an account.
    pub async fn import_steam_wishlist(&self, account_id: i64) -> Result<Value, String> {
        let acc = self
            .db
            .get_account_by_id(account_id)
            .ok_or_else(|| "Аккаунт не найден.".to_string())?;
        let key = self.db.get_raw_settings().steam_api_key;
        let sid = if !acc.steam_id64.is_empty() {
            acc.steam_id64
        } else {
            let resolved = resolve_steam_id64(&acc.steam_profile_url, &key).await?;
            self.db.save_account_steam_id64(account_id, &resolved);
            resolved
        };
        let (rates, _) = self.fx.get_rates().await;
        let entries = fetch_steam_wishlist(&sid, &acc.region, &self.fx, &rates, &key).await?;
        let stats = self.db.upsert_wishlist_from_steam(account_id, &entries)?;
        Ok(json!({
            "account_id": account_id,
            "account_name": acc.name,
            "steam_id64": sid,
            "added": stats.added,
            "updated": stats.updated,
            "duplicates_skipped": stats.duplicates_skipped,
            "total": stats.total,
        }))
    }
}
