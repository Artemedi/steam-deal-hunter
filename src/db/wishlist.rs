//! Wishlist persistence, batch owned-account resolution, and Steam history cache.

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::Value;

use crate::db::Database;
use crate::matchers::normalize::normalize_game_title;
use crate::models::{clean_external_url, FriendWishlistHit, OwnedOnAccount, WishlistItem};

/// Imported wishlist row from Steam `IWishlistService`.
#[derive(Debug, Clone)]
pub struct SteamWishlistEntry {
    pub app_id: i64,
    pub name: String,
    pub steam_price_rub: Option<f64>,
    pub steam_discount_pct: Option<i32>,
}

/// Counts returned by [`Database::upsert_wishlist_from_steam`].
#[derive(Debug, Clone, Default)]
pub struct WishlistImportStats {
    pub added: usize,
    pub updated: usize,
    pub duplicates_skipped: usize,
    pub total: usize,
}

/// Parameters passed to [`Database::update_wishlist_price`].
#[derive(Debug, Clone, Default)]
pub struct WishlistPriceUpdate<'a> {
    pub item_id: i64,
    pub best_price: Option<f64>,
    pub store: &'a str,
    pub url: &'a str,
    pub region: &'a str,
    pub steam_price_rub: Option<f64>,
    pub steam_discount_pct: Option<i32>,
    pub steam_app_id: Option<i64>,
    pub seller: &'a str,
    pub delivery: &'a str,
    pub check_fallback: bool,
}

fn row_to_wishlist(row: &Row<'_>) -> rusqlite::Result<WishlistItem> {
    let source: Option<String> = row.get("source")?;
    Ok(WishlistItem {
        id: Some(row.get("id")?),
        query: row.get("query")?,
        account_id: row.get("account_id")?,
        steam_app_id: row.get("steam_app_id")?,
        source: source
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "manual".to_string()),
        target_price_rub: row.get("target_price_rub")?,
        last_best_price_rub: row.get("last_best_price_rub")?,
        prev_best_price_rub: row.get("prev_best_price_rub")?,
        last_best_store: row.get("last_best_store")?,
        last_best_seller: row.get("last_best_seller")?,
        last_best_delivery: row.get("last_best_delivery")?,
        last_best_url: row.get("last_best_url")?,
        last_best_region: row.get("last_best_region")?,
        last_steam_price_rub: row.get("last_steam_price_rub")?,
        last_steam_discount_pct: row.get("last_steam_discount_pct")?,
        last_checked_at: row.get("last_checked_at")?,
        last_check_fallback: row.get::<_, i64>("last_check_fallback")? != 0,
        owned_on_accounts: Vec::new(),
    })
}

fn attach_owned_batch(conn: &Connection, items: &mut [WishlistItem]) {
    if items.is_empty() {
        return;
    }
    let mut friend_ids: HashSet<i64> = HashSet::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id FROM steam_accounts WHERE is_friend = 1") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
            for id in rows.flatten() {
                friend_ids.insert(id);
            }
        }
    }

    let mut app_ids: Vec<i64> = items.iter().filter_map(|it| it.steam_app_id).collect();
    app_ids.sort_unstable();
    app_ids.dedup();
    let mut norms: Vec<String> = items
        .iter()
        .map(|it| normalize_game_title(&it.query))
        .filter(|s| !s.is_empty())
        .collect();
    norms.sort();
    norms.dedup();

    let mut by_app: HashMap<i64, Vec<OwnedOnAccount>> = HashMap::new();
    let mut by_name: HashMap<String, Vec<OwnedOnAccount>> = HashMap::new();

    for chunk in app_ids.chunks(400) {
        let ph = (1..=chunk.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT g.app_id, a.id, a.name, a.region, a.is_friend
             FROM account_owned_games g
             JOIN steam_accounts a ON a.id = g.account_id
             WHERE g.app_id IN ({ph})
             ORDER BY a.is_friend ASC, a.is_default DESC, a.id ASC"
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            let refs: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            if let Ok(rows) = stmt.query_map(refs.as_slice(), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4).unwrap_or(0) != 0,
                ))
            }) {
                for (aid, acc_id, name, region, is_friend) in rows.flatten() {
                    by_app.entry(aid).or_default().push(OwnedOnAccount {
                        account_id: acc_id,
                        account_name: name,
                        account_region: region,
                        matched_by: "app_id".to_string(),
                        is_friend,
                    });
                }
            }
        }
    }

    for chunk in norms.chunks(400) {
        let ph = (1..=chunk.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT g.name_norm, a.id, a.name, a.region, a.is_friend
             FROM account_owned_games g
             JOIN steam_accounts a ON a.id = g.account_id
             WHERE g.name_norm IN ({ph})
             ORDER BY a.is_friend ASC, a.is_default DESC, a.id ASC"
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            let refs: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            if let Ok(rows) = stmt.query_map(refs.as_slice(), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4).unwrap_or(0) != 0,
                ))
            }) {
                for (nn, acc_id, name, region, is_friend) in rows.flatten() {
                    by_name.entry(nn).or_default().push(OwnedOnAccount {
                        account_id: acc_id,
                        account_name: name,
                        account_region: region,
                        matched_by: "title".to_string(),
                        is_friend,
                    });
                }
            }
        }
    }

    for it in items.iter_mut() {
        let item_friend_id = it.account_id.filter(|id| friend_ids.contains(id));
        let keep_owner = |oa: &OwnedOnAccount| -> bool {
            match item_friend_id {
                Some(fid) => oa.account_id == fid,
                None => !oa.is_friend,
            }
        };
        let mut seen = HashSet::new();
        let mut merged = Vec::new();
        if let Some(aid) = it.steam_app_id {
            if let Some(list) = by_app.get(&aid) {
                for oa in list {
                    if keep_owner(oa) && seen.insert(oa.account_id) {
                        merged.push(oa.clone());
                    }
                }
            }
        }
        let qn = normalize_game_title(&it.query);
        if let Some(list) = by_name.get(&qn) {
            for oa in list {
                if keep_owner(oa) && seen.insert(oa.account_id) {
                    merged.push(oa.clone());
                }
            }
        }
        it.owned_on_accounts = merged;
    }
}

impl Database {
    /// Find friend profiles whose wishlist contains `app_id` or normalized `query`.
    pub fn find_wishlisted_by_friends(
        &self,
        app_id: Option<i64>,
        query: &str,
    ) -> Vec<FriendWishlistHit> {
        let qnorm = normalize_game_title(query);
        if app_id.is_none() && qnorm.is_empty() {
            return Vec::new();
        }
        let owned_ids: HashSet<i64> = self
            .find_owned_accounts(app_id, query)
            .into_iter()
            .filter(|o| o.is_friend)
            .map(|o| o.account_id)
            .collect();
        let Ok(conn) = self.lock_conn() else {
            return Vec::new();
        };

        let mut seen = HashSet::new();
        let mut out = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT a.id, a.name, a.region, a.profile_country, w.steam_app_id, w.query
             FROM wishlist w
             JOIN steam_accounts a ON a.id = w.account_id
             WHERE a.is_friend = 1
             ORDER BY a.id ASC",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3).unwrap_or_default(),
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, String>(5)?,
                ))
            }) {
                for (acc_id, name, region, profile_country, w_aid, w_q) in rows.flatten() {
                    let matched = (app_id.is_some() && w_aid == app_id)
                        || (!qnorm.is_empty() && normalize_game_title(&w_q) == qnorm);
                    if matched && seen.insert(acc_id) {
                        out.push(FriendWishlistHit {
                            account_id: acc_id,
                            account_name: name,
                            account_region: region,
                            profile_country,
                            already_owned: owned_ids.contains(&acc_id),
                        });
                    }
                }
            }
        }
        out
    }

    /// List wishlist items newest-first with owned-account badges attached in batch.
    pub fn list_wishlist(&self) -> Vec<WishlistItem> {
        let Ok(conn) = self.lock_conn() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare("SELECT * FROM wishlist ORDER BY id DESC") else {
            return Vec::new();
        };
        let mut items: Vec<WishlistItem> = stmt
            .query_map([], row_to_wishlist)
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default();
        attach_owned_batch(&conn, &mut items);
        items
    }

    /// Retrieve one wishlist item by ID.
    pub fn get_wishlist_item(&self, item_id: i64) -> Option<WishlistItem> {
        let conn = self.lock_conn().ok()?;
        let item = conn
            .query_row(
                "SELECT * FROM wishlist WHERE id = ?1",
                params![item_id],
                row_to_wishlist,
            )
            .optional()
            .ok()??;
        let mut vec = vec![item];
        attach_owned_batch(&conn, &mut vec);
        vec.into_iter().next()
    }

    /// Add or update a wishlist item (deduplicated by `steam_app_id` or normalized title).
    pub fn add_wishlist(&self, item: &WishlistItem) -> Result<WishlistItem, String> {
        let safe_best_url = clean_external_url(&item.last_best_url);
        let q_norm = normalize_game_title(&item.query);
        let q_lower = item.query.trim().to_lowercase();
        let conn = self.lock_conn()?;
        let mut existing_id: Option<i64> = None;
        if let Some(aid) = item.steam_app_id {
            existing_id = conn
                .query_row(
                    "SELECT id FROM wishlist WHERE COALESCE(account_id, -1) = COALESCE(?1, -1) AND steam_app_id = ?2",
                    params![item.account_id, aid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
        }
        if existing_id.is_none() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT id, query FROM wishlist WHERE COALESCE(account_id, -1) = COALESCE(?1, -1)",
            ) {
                if let Ok(rows) = stmt.query_map(params![item.account_id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                }) {
                    for (id, cq) in rows.flatten() {
                        if cq.trim().to_lowercase() == q_lower
                            || (!q_norm.is_empty() && normalize_game_title(&cq) == q_norm)
                        {
                            existing_id = Some(id);
                            break;
                        }
                    }
                }
            }
        }

        let target_id = if let Some(eid) = existing_id {
            conn.execute(
                "UPDATE wishlist SET account_id=?1, target_price_rub=COALESCE(?2, target_price_rub),
                 steam_app_id=COALESCE(?3, steam_app_id),
                 last_best_price_rub=COALESCE(?4, last_best_price_rub),
                 last_best_store=CASE WHEN ?5!='' THEN ?5 ELSE last_best_store END,
                 last_best_seller=CASE WHEN ?6!='' THEN ?6 ELSE last_best_seller END,
                 last_best_delivery=CASE WHEN ?7!='' THEN ?7 ELSE last_best_delivery END,
                 last_best_url=CASE WHEN ?8!='' THEN ?8 ELSE last_best_url END,
                 last_best_region=CASE WHEN ?9!='' THEN ?9 ELSE last_best_region END,
                 last_steam_price_rub=COALESCE(?10, last_steam_price_rub),
                 last_steam_discount_pct=COALESCE(?11, last_steam_discount_pct),
                 last_checked_at=COALESCE(?12, last_checked_at),
                 last_check_fallback=CASE WHEN ?12 IS NOT NULL THEN ?13 ELSE last_check_fallback END
                 WHERE id=?14",
                params![
                    item.account_id,
                    item.target_price_rub,
                    item.steam_app_id,
                    item.last_best_price_rub,
                    &item.last_best_store,
                    &item.last_best_seller,
                    &item.last_best_delivery,
                    &safe_best_url,
                    &item.last_best_region,
                    item.last_steam_price_rub,
                    item.last_steam_discount_pct,
                    &item.last_checked_at,
                    i64::from(item.last_check_fallback),
                    eid,
                ],
            )
            .map_err(|e| e.to_string())?;
            eid
        } else {
            conn.execute(
                "INSERT INTO wishlist
                 (query, account_id, steam_app_id, source, target_price_rub, last_best_price_rub, prev_best_price_rub,
                  last_best_store, last_best_seller, last_best_delivery, last_best_url, last_best_region,
                  last_steam_price_rub, last_steam_discount_pct, last_checked_at, last_check_fallback)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                params![
                    item.query.trim(),
                    item.account_id,
                    item.steam_app_id,
                    &item.source,
                    item.target_price_rub,
                    item.last_best_price_rub,
                    item.prev_best_price_rub,
                    &item.last_best_store,
                    &item.last_best_seller,
                    &item.last_best_delivery,
                    &safe_best_url,
                    &item.last_best_region,
                    item.last_steam_price_rub,
                    item.last_steam_discount_pct,
                    &item.last_checked_at,
                    i64::from(item.last_check_fallback),
                ],
            )
            .map_err(|e| e.to_string())?;
            conn.last_insert_rowid()
        };

        let mut out = conn
            .query_row(
                "SELECT * FROM wishlist WHERE id = ?1",
                params![target_id],
                row_to_wishlist,
            )
            .map_err(|e| e.to_string())?;
        let mut vec = vec![out];
        attach_owned_batch(&conn, &mut vec);
        out = vec.pop().unwrap();
        Ok(out)
    }

    /// Upsert Steam wishlist entries; resets `last_checked_at` ONLY for `source = 'steam_wishlist'`.
    pub fn upsert_wishlist_from_steam(
        &self,
        account_id: i64,
        entries: &[SteamWishlistEntry],
    ) -> Result<WishlistImportStats, String> {
        let mut stats = WishlistImportStats::default();
        let mut seen = HashSet::new();
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for e in entries {
            let name = e.name.trim();
            if name.is_empty() {
                continue;
            }
            if !seen.insert(e.app_id) {
                stats.duplicates_skipped += 1;
                continue;
            }
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT id FROM wishlist WHERE account_id = ?1 AND (steam_app_id = ?2 OR LOWER(query) = LOWER(?3))",
                    params![account_id, e.app_id, name],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|err| err.to_string())?;
            if let Some(eid) = existing {
                tx.execute(
                    "UPDATE wishlist
                     SET steam_app_id = COALESCE(steam_app_id, ?1),
                         last_steam_price_rub = COALESCE(?2, last_steam_price_rub),
                         last_steam_discount_pct = ?3,
                         last_checked_at = CASE WHEN source = 'steam_wishlist' THEN NULL ELSE last_checked_at END,
                         last_check_fallback = CASE WHEN source = 'steam_wishlist' THEN 0 ELSE last_check_fallback END
                     WHERE id = ?4",
                    params![e.app_id, e.steam_price_rub, e.steam_discount_pct, eid],
                )
                .map_err(|err| err.to_string())?;
                stats.updated += 1;
            } else {
                tx.execute(
                    "INSERT INTO wishlist (query, account_id, steam_app_id, source, last_steam_price_rub, last_steam_discount_pct)
                     VALUES (?1, ?2, ?3, 'steam_wishlist', ?4, ?5)",
                    params![name, account_id, e.app_id, e.steam_price_rub, e.steam_discount_pct],
                )
                .map_err(|err| err.to_string())?;
                stats.added += 1;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        stats.total = seen.len();
        Ok(stats)
    }

    /// Update a wishlist item's price snapshot and fallback flag.
    pub fn update_wishlist_price(&self, u: WishlistPriceUpdate<'_>) {
        let now = Utc::now().to_rfc3339();
        let Ok(conn) = self.lock_conn() else {
            return;
        };
        let prev: Option<Option<f64>> = conn
            .query_row(
                "SELECT last_best_price_rub FROM wishlist WHERE id = ?1",
                params![u.item_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let Some(prev_val) = prev else {
            return;
        };
        let safe_url = clean_external_url(u.url);
        let _ = conn.execute(
            "UPDATE wishlist
             SET prev_best_price_rub=?1, last_best_price_rub=?2, last_best_store=?3,
                 last_best_seller=?4, last_best_delivery=?5, last_best_url=?6, last_best_region=?7,
                 last_steam_price_rub=COALESCE(?8, last_steam_price_rub),
                 last_steam_discount_pct=CASE WHEN ?8 IS NOT NULL THEN ?9 ELSE last_steam_discount_pct END,
                 steam_app_id=COALESCE(?10, steam_app_id),
                 last_checked_at=?11,
                 last_check_fallback=?12
             WHERE id=?13",
            params![
                prev_val,
                u.best_price,
                u.store,
                u.seller,
                u.delivery,
                &safe_url,
                u.region,
                u.steam_price_rub,
                u.steam_discount_pct,
                u.steam_app_id,
                &now,
                i64::from(u.check_fallback),
                u.item_id,
            ],
        );
    }

    /// Clear wishlist entries (optionally filtered by `account_id`).
    pub fn clear_wishlist(&self, account_id: Option<i64>) -> usize {
        let Ok(conn) = self.lock_conn() else {
            return 0;
        };
        match account_id {
            Some(aid) => conn
                .execute("DELETE FROM wishlist WHERE account_id = ?1", params![aid])
                .unwrap_or(0),
            None => conn.execute("DELETE FROM wishlist", []).unwrap_or(0),
        }
    }

    /// Delete one wishlist entry by ID.
    pub fn delete_wishlist(&self, item_id: i64) -> bool {
        let Ok(conn) = self.lock_conn() else {
            return false;
        };
        conn.execute("DELETE FROM wishlist WHERE id = ?1", params![item_id])
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    /// Read cached Augmented Steam payload if newer than `max_age_sec`.
    pub fn get_steam_history_cache(
        &self,
        app_id: i64,
        country: &str,
        max_age_sec: f64,
    ) -> Option<Value> {
        let now_ts = Utc::now().timestamp() as f64;
        let conn = self.lock_conn().ok()?;
        let (payload, updated_at): (String, f64) = conn
            .query_row(
                "SELECT payload_json, updated_at FROM steam_price_history_cache WHERE app_id = ?1 AND country = ?2",
                params![app_id, country.to_ascii_uppercase()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()??;
        if (now_ts - updated_at) > max_age_sec {
            return None;
        }
        serde_json::from_str::<Value>(&payload)
            .ok()
            .filter(Value::is_object)
    }

    /// Store Augmented Steam payload and prune entries older than 24h.
    pub fn set_steam_history_cache(&self, app_id: i64, country: &str, payload: &Value) {
        let now_ts = Utc::now().timestamp() as f64;
        let Ok(conn) = self.lock_conn() else {
            return;
        };
        if let Ok(json_str) = serde_json::to_string(payload) {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO steam_price_history_cache (app_id, country, payload_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![app_id, country.to_ascii_uppercase(), json_str, now_ts],
            );
            let _ = conn.execute(
                "DELETE FROM steam_price_history_cache WHERE updated_at < ?1",
                params![now_ts - 86400.0],
            );
        }
    }
}
