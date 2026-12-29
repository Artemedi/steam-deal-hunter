//! Steam public profile resolver, owned-games XML/API sync, and wishlist importer.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};
use url::Url;

use crate::db::accounts::OwnedGameEntry;
use crate::db::wishlist::SteamWishlistEntry;
use crate::fx::FxConverter;
use crate::matchers::normalize::normalize_game_title;
use crate::matchers::rules::account_region_to_cc;
use crate::security::DEFAULT_USER_AGENT;

const STEAM_API_BASE: &str = "https://api.steampowered.com";
const STEAM_STORE_APPDETAILS: &str = "https://store.steampowered.com/api/appdetails";

fn cc_default_currency(cc: &str) -> &'static str {
    match cc.to_ascii_uppercase().as_str() {
        "RU" => "RUB",
        "KZ" => "KZT",
        "UA" => "UAH",
        "DE" => "EUR",
        "CH" => "CHF",
        _ => "USD",
    }
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Extract inner text of the first `<tag>...</tag>` (handles `<![CDATA[...]]>`).
pub fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let raw = xml[start..end].trim();
    if let Some(inner) = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        return Some(inner.trim().to_string());
    }
    Some(unescape_xml(raw))
}

/// Parse owned games from Steam's public `games/?tab=all&xml=1` feed.
pub fn parse_owned_games_xml(xml: &str) -> Result<Vec<OwnedGameEntry>, String> {
    if xml.contains("\"route\":\"/login\"")
        || xml
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("<!doctype html")
    {
        return Err("Steam закрыл анонимный доступ к списку игр. Укажите Steam Web API Key во вкладке «5. Настройки».".into());
    }
    if let Some(err) = extract_xml_tag(xml, "error").filter(|s| !s.is_empty()) {
        return Err(format!("Steam не отдал библиотеку: {err}."));
    }
    if !xml.contains("<games>") {
        return Err("Библиотека игр скрыта настройками приватности Steam.".into());
    }
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("<game>") {
        let after = &rest[pos + 6..];
        let Some(end) = after.find("</game>") else {
            break;
        };
        let block = &after[..end];
        if let Some(aid) = extract_xml_tag(block, "appID").and_then(|s| s.parse::<i64>().ok()) {
            let name = extract_xml_tag(block, "name")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("App {aid}"));
            out.push(OwnedGameEntry {
                app_id: aid,
                name_norm: normalize_game_title(&name),
                name,
            });
        }
        rest = &after[end + 7..];
    }
    Ok(out)
}

/// Parse a Steam profile URL, vanity slug, or 17-digit SteamID64.
///
/// ```
/// use steam_deal_hunter::collectors::steam_profile::parse_profile_input;
/// assert_eq!(parse_profile_input("76561198000000001").unwrap(), (Some("76561198000000001".into()), None));
/// assert_eq!(parse_profile_input("https://steamcommunity.com/id/gaben/").unwrap(), (None, Some("gaben".into())));
/// ```
pub fn parse_profile_input(profile_url: &str) -> Result<(Option<String>, Option<String>), String> {
    static SID_RE: OnceLock<Regex> = OnceLock::new();
    let sid_re = SID_RE.get_or_init(|| Regex::new(r"^\d{17}$").unwrap());

    let raw = profile_url.trim();
    if raw.is_empty() {
        return Err("Укажите ссылку на профиль Steam в настройках аккаунта.".into());
    }
    if sid_re.is_match(raw) {
        return Ok((Some(raw.to_string()), None));
    }
    let normalized = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else if !raw.contains('/') {
        return Ok((None, Some(raw.to_string())));
    } else {
        format!("https://{raw}")
    };
    let parsed = Url::parse(&normalized)
        .map_err(|_| "Не удалось распознать ссылку профиля Steam.".to_string())?;
    let parts: Vec<&str> = parsed
        .path_segments()
        .map(|it| it.filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    if parts.len() >= 2 && parts[0].eq_ignore_ascii_case("profiles") && sid_re.is_match(parts[1]) {
        return Ok((Some(parts[1].to_string()), None));
    }
    if parts.len() >= 2 && parts[0].eq_ignore_ascii_case("id") && !parts[1].is_empty() {
        return Ok((None, Some(parts[1].to_string())));
    }
    Err("Не удалось распознать ссылку профиля Steam. Используйте формат https://steamcommunity.com/id/<ник>/ или https://steamcommunity.com/profiles/<steamid64>/".into())
}

/// Resolve a Steam profile link/vanity name to its 17-digit `steamID64`.
pub async fn resolve_steam_id64(profile_url: &str, steam_api_key: &str) -> Result<String, String> {
    let (sid_opt, vanity_opt) = parse_profile_input(profile_url)?;
    if let Some(sid) = sid_opt {
        return Ok(sid);
    }
    let vanity = vanity_opt.unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;
    let key = steam_api_key.trim();
    if !key.is_empty() {
        if let Ok(resp) = client
            .get(format!("{STEAM_API_BASE}/ISteamUser/ResolveVanityURL/v1/"))
            .query(&[("key", key), ("vanityurl", vanity.as_str())])
            .send()
            .await
        {
            if let Ok(v) = resp.json::<Value>().await {
                if v["response"]["success"].as_i64() == Some(1) {
                    if let Some(id) = v["response"]["steamid"].as_str() {
                        return Ok(id.to_string());
                    }
                }
            }
        }
    }
    let enc: String = url::form_urlencoded::byte_serialize(vanity.as_bytes()).collect();
    let resp = client
        .get(format!("https://steamcommunity.com/id/{enc}/?xml=1"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!(
            "Steam вернул HTTP {} при поиске профиля '{vanity}'.",
            resp.status().as_u16()
        ));
    }
    let xml = resp.text().await.unwrap_or_default();
    if let Some(err) = extract_xml_tag(&xml, "error").filter(|s| !s.is_empty()) {
        return Err(format!("Профиль Steam не найден: {err}"));
    }
    extract_xml_tag(&xml, "steamID64")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Не удалось определить SteamID64 для '{vanity}'."))
}

/// Fetch public Steam profile country hints (`loccountrycode`) in batches of 100 via Steam Web API.
/// Returns `steam_id64 -> Option<ISO-2>` ONLY for profiles returned in a 200 OK response
/// (`Some(cc)` when Location is set, `None` when omitted), so callers can distinguish API errors
/// (key absent from map) from an empty profile country.
pub async fn fetch_profile_countries(
    steam_ids: &[String],
    steam_api_key: &str,
) -> HashMap<String, Option<String>> {
    let mut out = HashMap::new();
    let key = steam_api_key.trim();
    if key.is_empty() || steam_ids.is_empty() {
        return out;
    }
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
    else {
        return out;
    };
    for chunk in steam_ids.chunks(100) {
        let joined = chunk.join(",");
        let Ok(resp) = client
            .get(format!(
                "{STEAM_API_BASE}/ISteamUser/GetPlayerSummaries/v2/"
            ))
            .query(&[("key", key), ("steamids", joined.as_str())])
            .send()
            .await
        else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(body) = resp.json::<Value>().await else {
            continue;
        };
        if let Some(players) = body["response"]["players"].as_array() {
            for p in players {
                let Some(sid) = p.get("steamid").and_then(Value::as_str) else {
                    continue;
                };
                let cc = p
                    .get("loccountrycode")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_uppercase);
                out.insert(sid.to_string(), cc);
            }
        }
    }
    out
}

/// Fetch owned games via Steam Web API or public XML feed fallback.
pub async fn fetch_owned_games(
    steam_id64: &str,
    steam_api_key: &str,
) -> Result<Vec<OwnedGameEntry>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;
    let key = steam_api_key.trim();
    if !key.is_empty() {
        let resp = client
            .get(format!("{STEAM_API_BASE}/IPlayerService/GetOwnedGames/v1/"))
            .query(&[
                ("key", key),
                ("steamid", steam_id64),
                ("include_appinfo", "1"),
                ("include_played_free_games", "1"),
                ("format", "json"),
            ])
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status().is_success() {
            let body: Value = resp.json().await.map_err(|e| e.to_string())?;
            if let Some(games) = body["response"]["games"].as_array() {
                return Ok(games
                    .iter()
                    .filter_map(|g| {
                        let aid = g.get("appid")?.as_i64()?;
                        let name = g
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("App {aid}"));
                        Some(OwnedGameEntry {
                            app_id: aid,
                            name_norm: normalize_game_title(&name),
                            name,
                        })
                    })
                    .collect());
            }
            return Err("Список игр пуст или скрыт настройками приватности Steam.".into());
        }
    }
    let resp = client
        .get(format!(
            "https://steamcommunity.com/profiles/{steam_id64}/games/?tab=all&xml=1"
        ))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!(
            "Steam вернул HTTP {} при загрузке библиотеки.",
            resp.status().as_u16()
        ));
    }
    parse_owned_games_xml(&resp.text().await.unwrap_or_default())
}

fn detect_currency_from_formatted(formatted: &str, cc: &str) -> &'static str {
    let low = formatted.to_lowercase();
    if formatted.contains('₽') || low.contains("руб") {
        return "RUB";
    }
    if formatted.contains('₸') || low.contains("kzt") {
        return "KZT";
    }
    if formatted.contains('₴') || low.contains("uah") {
        return "UAH";
    }
    if formatted.contains('€') {
        return "EUR";
    }
    if formatted.contains('£') {
        return "GBP";
    }
    if low.contains("zł") || low.contains("pln") {
        return "PLN";
    }
    if formatted.contains('₺') || low.contains("tl") {
        return "TRY";
    }
    if low.contains("ars$") || low.contains("ars $") {
        return "ARS";
    }
    if low.contains("r$") {
        return "BRL";
    }
    if low.contains("hk$") {
        return "HKD";
    }
    if low.contains("nt$") {
        return "TWD";
    }
    if low.contains("cdn$") || low.contains("ca$") {
        return "CAD";
    }
    if low.contains("a$") || low.contains("au$") {
        return "AUD";
    }
    if low.contains("mex$") || low.contains("mx$") {
        return "MXN";
    }
    if formatted.contains('$') {
        return "USD";
    }
    cc_default_currency(cc)
}

/// Fetch a Steam user's public wishlist and enrich titles/prices via `IStoreBrowseService`.
pub async fn fetch_steam_wishlist(
    steam_id64: &str,
    region: &str,
    fx: &FxConverter,
    rates: &HashMap<String, f64>,
    steam_api_key: &str,
) -> Result<Vec<SteamWishlistEntry>, String> {
    let cc = account_region_to_cc(region);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;
    let mut qp = vec![("steamid", steam_id64)];
    let key = steam_api_key.trim();
    if !key.is_empty() {
        qp.push(("key", key));
    }
    let resp = client
        .get(format!("{STEAM_API_BASE}/IWishlistService/GetWishlist/v1/"))
        .query(&qp)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!(
            "Steam вернул HTTP {} при загрузке вишлиста.",
            resp.status().as_u16()
        ));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut raw_items = body["response"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if raw_items.is_empty() {
        return Ok(Vec::new());
    }
    raw_items.sort_by_key(|it| {
        let p = it.get("priority").and_then(Value::as_i64).unwrap_or(0);
        if p > 0 {
            (0, p)
        } else {
            (1, 999_999)
        }
    });
    let app_ids: Vec<i64> = raw_items
        .iter()
        .filter_map(|it| it.get("appid").and_then(Value::as_i64))
        .collect();

    let mut meta: HashMap<i64, (String, Option<f64>, Option<i32>)> = HashMap::new();
    for chunk in app_ids.chunks(50) {
        let ids_json: Vec<Value> = chunk.iter().map(|id| json!({"appid": id})).collect();
        let input_json = json!({
            "ids": ids_json,
            "context": {"language": "russian", "country_code": cc},
            "data_request": {"include_basic_info": true, "include_assets": false},
        })
        .to_string();
        if let Ok(r) = client
            .get(format!("{STEAM_API_BASE}/IStoreBrowseService/GetItems/v1/"))
            .query(&[("input_json", input_json.as_str())])
            .send()
            .await
        {
            if let Ok(v) = r.json::<Value>().await {
                if let Some(items) = v["response"]["store_items"].as_array() {
                    for it in items {
                        let Some(aid) = it.get("appid").and_then(Value::as_i64) else {
                            continue;
                        };
                        let name = it
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let bpo = &it["best_purchase_option"];
                        let price_rub = bpo
                            .get("final_price_in_cents")
                            .and_then(|v| {
                                v.as_f64()
                                    .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                            })
                            .and_then(|c| {
                                let curr = detect_currency_from_formatted(
                                    bpo.get("formatted_final_price")
                                        .and_then(Value::as_str)
                                        .unwrap_or(""),
                                    cc,
                                );
                                fx.to_rub(Some(c / 100.0), Some(curr), Some(rates))
                            });
                        let disc = bpo
                            .get("discount_pct")
                            .and_then(Value::as_i64)
                            .filter(|&d| d > 0)
                            .map(|d| -(d as i32));
                        meta.insert(aid, (name, price_rub, disc));
                    }
                }
            }
        }
    }

    let missing_ids: Vec<i64> = app_ids
        .iter()
        .copied()
        .filter(|id| meta.get(id).is_none_or(|m| m.0.is_empty()))
        .take(25)
        .collect();
    for aid in missing_ids {
        let aid_s = aid.to_string();
        if let Ok(r) = client
            .get(STEAM_STORE_APPDETAILS)
            .query(&[("appids", aid_s.as_str()), ("cc", cc), ("l", "russian")])
            .send()
            .await
        {
            if let Ok(v) = r.json::<Value>().await {
                let entry = &v[&aid_s];
                if entry["success"].as_bool() == Some(true) {
                    let data = &entry["data"];
                    let name = data
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let po = &data["price_overview"];
                    let price_rub = po.get("final").and_then(Value::as_f64).and_then(|f| {
                        let curr = po
                            .get("currency")
                            .and_then(Value::as_str)
                            .unwrap_or(cc_default_currency(cc));
                        fx.to_rub(Some(f / 100.0), Some(curr), Some(rates))
                    });
                    let disc = po
                        .get("discount_percent")
                        .and_then(Value::as_i64)
                        .filter(|&d| d > 0)
                        .map(|d| -(d as i32));
                    meta.insert(aid, (name, price_rub, disc));
                }
            }
        }
    }

    Ok(app_ids
        .into_iter()
        .filter_map(|aid| {
            let (name, price_rub, disc) = meta.remove(&aid)?;
            if name.is_empty() {
                return None;
            }
            Some(SteamWishlistEntry {
                app_id: aid,
                name,
                steam_price_rub: price_rub,
                steam_discount_pct: disc,
            })
        })
        .collect())
}
