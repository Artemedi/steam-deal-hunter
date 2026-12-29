//! Steam account CRUD and owned-games library cache.

use std::collections::HashMap;

use chrono::Utc;
use rusqlite::{params, OptionalExtension, Row};

use crate::db::Database;
use crate::matchers::normalize::normalize_game_title;
use crate::models::{OwnedOnAccount, SteamAccount};

/// Simple owned-game tuple for batch replacement.
#[derive(Debug, Clone)]
pub struct OwnedGameEntry {
    pub app_id: i64,
    pub name: String,
    pub name_norm: String,
}

fn row_to_account(row: &Row<'_>) -> rusqlite::Result<SteamAccount> {
    Ok(SteamAccount {
        id: Some(row.get("id")?),
        name: row.get("name")?,
        region: row.get("region")?,
        currency: row.get("currency")?,
        allow_gifts: row.get::<_, i64>("allow_gifts")? != 0,
        allow_keys: row.get::<_, i64>("allow_keys")? != 0,
        steam_profile_url: row.get("steam_profile_url")?,
        steam_id64: row.get("steam_id64")?,
        owned_games_count: row.get("owned_games_count")?,
        library_synced_at: row.get("library_synced_at")?,
        notes: row.get("notes")?,
        is_default: row.get::<_, i64>("is_default")? != 0,
        is_friend: row.get::<_, i64>("is_friend").unwrap_or(0) != 0,
        profile_country: row.get::<_, String>("profile_country").unwrap_or_default(),
    })
}

const SELECT_ACCOUNT_SQL: &str =
    "SELECT a.*, (SELECT COUNT(*) FROM account_owned_games g WHERE g.account_id = a.id) AS owned_games_count FROM steam_accounts a";

impl Database {
    /// List all Steam accounts with own accounts first (default on top), then friends.
    pub fn list_accounts(&self) -> Vec<SteamAccount> {
        let Ok(conn) = self.lock_conn() else {
            return Vec::new();
        };
        let sql =
            format!("{SELECT_ACCOUNT_SQL} ORDER BY a.is_friend ASC, a.is_default DESC, a.id ASC");
        let Ok(mut stmt) = conn.prepare(&sql) else {
            return Vec::new();
        };
        stmt.query_map([], row_to_account)
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    /// Look up a single account by exact ID.
    pub fn get_account_by_id(&self, account_id: i64) -> Option<SteamAccount> {
        let conn = self.lock_conn().ok()?;
        let sql = format!("{SELECT_ACCOUNT_SQL} WHERE a.id = ?1");
        conn.query_row(&sql, params![account_id], row_to_account)
            .optional()
            .ok()?
    }

    /// Resolve an account by ID, falling back to the default personal account.
    pub fn get_account(&self, account_id: Option<i64>) -> SteamAccount {
        let accounts = self.list_accounts();
        if let Some(aid) = account_id {
            if let Some(a) = accounts.iter().find(|a| a.id == Some(aid)) {
                return a.clone();
            }
        }
        if let Some(a) = accounts.iter().find(|a| !a.is_friend && a.is_default) {
            return a.clone();
        }
        if let Some(a) = accounts.iter().find(|a| !a.is_friend) {
            return a.clone();
        }
        if let Some(a) = accounts.iter().find(|a| a.is_default) {
            return a.clone();
        }
        accounts.into_iter().next().unwrap_or(SteamAccount {
            id: None,
            name: "Основной (РФ)".to_string(),
            region: "RU".to_string(),
            currency: "RUB".to_string(),
            allow_gifts: true,
            allow_keys: true,
            steam_profile_url: String::new(),
            steam_id64: String::new(),
            owned_games_count: 0,
            library_synced_at: None,
            notes: String::new(),
            is_default: true,
            is_friend: false,
            profile_country: String::new(),
        })
    }

    /// Insert a new Steam account.
    pub fn create_account(&self, acc: &SteamAccount) -> Result<SteamAccount, String> {
        let conn = self.lock_conn()?;
        let is_default = acc.is_default && !acc.is_friend;
        if is_default {
            let _ = conn.execute("UPDATE steam_accounts SET is_default = 0", []);
        }
        conn.execute(
            "INSERT INTO steam_accounts (name, region, currency, allow_gifts, allow_keys, steam_profile_url, notes, is_default, is_friend, profile_country)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                acc.name.trim(),
                &acc.region,
                &acc.currency,
                i64::from(acc.allow_gifts),
                i64::from(acc.allow_keys),
                acc.steam_profile_url.trim(),
                acc.notes.trim(),
                i64::from(is_default),
                i64::from(acc.is_friend),
                acc.profile_country.trim().to_ascii_uppercase(),
            ],
        )
        .map_err(|e| e.to_string())?;
        let new_id = conn.last_insert_rowid();
        let sql = format!("{SELECT_ACCOUNT_SQL} WHERE a.id = ?1");
        conn.query_row(&sql, params![new_id], row_to_account)
            .map_err(|e| e.to_string())
    }

    /// Update an account atomically, clearing synced owned games if `steam_profile_url` changed.
    pub fn update_account(&self, account_id: i64, acc: &SteamAccount) -> Option<SteamAccount> {
        let mut conn = self.lock_conn().ok()?;
        let tx = conn.transaction().ok()?;
        let prev_url: String = tx
            .query_row(
                "SELECT steam_profile_url FROM steam_accounts WHERE id = ?1",
                params![account_id],
                |r| r.get(0),
            )
            .optional()
            .ok()??;
        let is_default = acc.is_default && !acc.is_friend;
        if is_default {
            tx.execute("UPDATE steam_accounts SET is_default = 0", [])
                .ok()?;
        }
        let new_url = acc.steam_profile_url.trim();
        if new_url != prev_url.trim() {
            tx.execute(
                "UPDATE steam_accounts SET name=?1, region=?2, currency=?3, allow_gifts=?4, allow_keys=?5,
                 steam_profile_url=?6, steam_id64='', profile_country='', library_synced_at=NULL, notes=?7, is_default=?8, is_friend=?9 WHERE id=?10",
                params![
                    acc.name.trim(),
                    &acc.region,
                    &acc.currency,
                    i64::from(acc.allow_gifts),
                    i64::from(acc.allow_keys),
                    new_url,
                    acc.notes.trim(),
                    i64::from(is_default),
                    i64::from(acc.is_friend),
                    account_id,
                ],
            )
            .ok()?;
            tx.execute(
                "DELETE FROM account_owned_games WHERE account_id = ?1",
                params![account_id],
            )
            .ok()?;
        } else {
            tx.execute(
                "UPDATE steam_accounts SET name=?1, region=?2, currency=?3, allow_gifts=?4, allow_keys=?5,
                 steam_profile_url=?6, notes=?7, is_default=?8, is_friend=?9 WHERE id=?10",
                params![
                    acc.name.trim(),
                    &acc.region,
                    &acc.currency,
                    i64::from(acc.allow_gifts),
                    i64::from(acc.allow_keys),
                    new_url,
                    acc.notes.trim(),
                    i64::from(is_default),
                    i64::from(acc.is_friend),
                    account_id,
                ],
            )
            .ok()?;
        }
        // Guarantee at least one default account remains (preferring a non-friend account).
        let def_cnt: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM steam_accounts WHERE is_default = 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if def_cnt == 0 {
            let fallback_id: i64 = tx
                .query_row(
                    "SELECT id FROM steam_accounts ORDER BY is_friend ASC, id ASC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(account_id);
            tx.execute(
                "UPDATE steam_accounts SET is_default = 1 WHERE id = ?1",
                params![fallback_id],
            )
            .ok()?;
        }
        let sql = format!("{SELECT_ACCOUNT_SQL} WHERE a.id = ?1");
        let updated = tx
            .query_row(&sql, params![account_id], row_to_account)
            .optional()
            .ok()?;
        tx.commit().ok()?;
        updated
    }

    /// Delete an account atomically (refuses deleting the last remaining personal account).
    pub fn delete_account(&self, account_id: i64) -> Result<bool, String> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let target_is_friend: Option<i64> = tx
            .query_row(
                "SELECT is_friend FROM steam_accounts WHERE id = ?1",
                params![account_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(is_friend_flag) = target_is_friend else {
            return Ok(false);
        };
        if is_friend_flag == 0 {
            let own_total: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM steam_accounts WHERE is_friend = 0",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if own_total <= 1 {
                return Err("Нельзя удалить единственный оставшийся личный аккаунт.".to_string());
            }
        }
        tx.execute(
            "DELETE FROM account_owned_games WHERE account_id = ?1",
            params![account_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM wishlist WHERE account_id = ?1 AND source = 'steam_wishlist'",
            params![account_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE wishlist SET account_id = NULL WHERE account_id = ?1",
            params![account_id],
        )
        .map_err(|e| e.to_string())?;
        let deleted = tx
            .execute(
                "DELETE FROM steam_accounts WHERE id = ?1",
                params![account_id],
            )
            .map_err(|e| e.to_string())?;
        if deleted > 0 {
            let def_cnt: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM steam_accounts WHERE is_default = 1 AND is_friend = 0",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if def_cnt == 0 {
                if let Ok(first_id) = tx.query_row(
                    "SELECT id FROM steam_accounts WHERE is_friend = 0 ORDER BY id ASC LIMIT 1",
                    [],
                    |r| r.get::<_, i64>(0),
                ) {
                    tx.execute("UPDATE steam_accounts SET is_default = 0", [])
                        .map_err(|e| e.to_string())?;
                    tx.execute(
                        "UPDATE steam_accounts SET is_default = 1 WHERE id = ?1",
                        params![first_id],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(deleted > 0)
    }

    /// Replace all cached owned games for an account atomically.
    pub fn replace_owned_games(
        &self,
        account_id: i64,
        steam_id64: &str,
        games: &[OwnedGameEntry],
    ) -> Result<Option<SteamAccount>, String> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock_conn()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT id FROM steam_accounts WHERE id = ?1",
                params![account_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_none() {
            return Ok(None);
        }
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM account_owned_games WHERE account_id = ?1",
            params![account_id],
        )
        .map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR REPLACE INTO account_owned_games (account_id, app_id, name, name_norm, synced_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(|e| e.to_string())?;
            for g in games {
                if g.app_id <= 0 {
                    continue;
                }
                let norm = if g.name_norm.is_empty() {
                    normalize_game_title(&g.name)
                } else {
                    g.name_norm.clone()
                };
                stmt.execute(params![account_id, g.app_id, g.name.trim(), norm, &now])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.execute(
            "UPDATE steam_accounts SET steam_id64 = ?1, library_synced_at = ?2 WHERE id = ?3",
            params![steam_id64, &now, account_id],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        let sql = format!("{SELECT_ACCOUNT_SQL} WHERE a.id = ?1");
        conn.query_row(&sql, params![account_id], row_to_account)
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Persist a resolved `steam_id64` on an account.
    pub fn save_account_steam_id64(&self, account_id: i64, steam_id64: &str) {
        if let Ok(conn) = self.lock_conn() {
            let _ = conn.execute(
                "UPDATE steam_accounts SET steam_id64 = ?1 WHERE id = ?2",
                params![steam_id64, account_id],
            );
        }
    }

    /// Persist a resolved `steam_id64` (if non-empty) and public Steam profile country hint.
    pub fn save_account_profile_meta(
        &self,
        account_id: i64,
        steam_id64: Option<&str>,
        profile_country: Option<&str>,
    ) {
        let Ok(conn) = self.lock_conn() else {
            return;
        };
        if let Some(sid) = steam_id64.filter(|s| !s.trim().is_empty()) {
            let _ = conn.execute(
                "UPDATE steam_accounts SET steam_id64 = ?1 WHERE id = ?2",
                params![sid.trim(), account_id],
            );
        }
        if let Some(cc) = profile_country {
            let norm = cc.trim().to_ascii_uppercase();
            let _ = conn.execute(
                "UPDATE steam_accounts SET profile_country = ?1 WHERE id = ?2",
                params![norm, account_id],
            );
        }
    }

    /// Find all accounts that already own `app_id` or normalized `query`.
    pub fn find_owned_accounts(&self, app_id: Option<i64>, query: &str) -> Vec<OwnedOnAccount> {
        let Ok(conn) = self.lock_conn() else {
            return Vec::new();
        };
        let mut found: HashMap<i64, OwnedOnAccount> = HashMap::new();
        let mut order: Vec<i64> = Vec::new();

        if let Some(aid) = app_id {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT a.id, a.name, a.region, a.is_friend
                 FROM account_owned_games g
                 JOIN steam_accounts a ON a.id = g.account_id
                 WHERE g.app_id = ?1
                 ORDER BY a.is_friend ASC, a.is_default DESC, a.id ASC",
            ) {
                if let Ok(rows) = stmt.query_map(params![aid], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3).unwrap_or(0) != 0,
                    ))
                }) {
                    for (id, name, region, is_friend) in rows.flatten() {
                        order.push(id);
                        found.insert(
                            id,
                            OwnedOnAccount {
                                account_id: id,
                                account_name: name,
                                account_region: region,
                                matched_by: "app_id".to_string(),
                                is_friend,
                            },
                        );
                    }
                }
            }
        }

        let qnorm = normalize_game_title(query);
        if !qnorm.is_empty() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT a.id, a.name, a.region, a.is_friend
                 FROM account_owned_games g
                 JOIN steam_accounts a ON a.id = g.account_id
                 WHERE g.name_norm = ?1
                 ORDER BY a.is_friend ASC, a.is_default DESC, a.id ASC",
            ) {
                if let Ok(rows) = stmt.query_map(params![qnorm], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3).unwrap_or(0) != 0,
                    ))
                }) {
                    for (id, name, region, is_friend) in rows.flatten() {
                        if let std::collections::hash_map::Entry::Vacant(e) = found.entry(id) {
                            order.push(id);
                            e.insert(OwnedOnAccount {
                                account_id: id,
                                account_name: name,
                                account_region: region,
                                matched_by: "title".to_string(),
                                is_friend,
                            });
                        }
                    }
                }
            }
        }

        order
            .into_iter()
            .filter_map(|id| found.remove(&id))
            .collect()
    }
}
