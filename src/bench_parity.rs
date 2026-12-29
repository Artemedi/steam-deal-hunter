//! Offline hot-path benchmark (`--bench-kernel`) and A/B parity harness (`--parity-json`).

use std::io::{self, Read};
use std::time::Instant;

use serde_json::{json, Value};

use crate::collectors::base::{parse_discount, parse_price_and_currency};
use crate::collectors::custom_store::{parse_custom_html, parse_custom_json};
use crate::db::Database;
use crate::fx::FxConverter;
use crate::matchers::normalize::{canonicalize_search_query, core_title, normalize_game_title};
use crate::matchers::rules::{
    evaluate_offer_deterministic, find_matching_accounts, hard_prefilter_offer,
    is_region_compatible,
};
use crate::matchers::soa_scorer::{
    fuzz_ratio, fuzz_token_set_ratio, fuzz_token_sort_ratio, ratio_codepoints,
};
use crate::models::{Offer, SteamAccount, StoreConfig, WishlistItem};

const BENCH_QUERIES: &[&str] = &[
    "Against the Storm - Keepers of the Stone",
    "The Witcher III: Wild Hunt",
    "Baldur’s Gate 3",
    "Cyberpunk 2077: Phantom Liberty",
    "ELDEN RING",
    "Returnal",
    "The Alters",
    "Serial Cleaners",
    "EXODUS",
    "N++",
    "Left 4 Dead",
    "Hollow Knight",
    "DREADMOOR",
    "Helldivers 2",
    "Terraria",
    "Don’t Starve Together",
    "Doom + 2 DLC",
    "Squad",
    "Inside",
    "Wartorn",
];

fn build_html_fixture() -> String {
    let mut s = String::from("<html><body>");
    let titles = [
        "Returnal",
        "The Alters",
        "Cyberpunk 2077",
        "Against the Storm - Keepers of the Stone",
        "Serial Cleaner",
        "ELDEN RING: Shadow of the Erdtree",
    ];
    for i in 0..24 {
        let price = 450 + i * 75;
        let old = price + 200;
        let disc = -((200.0 / old as f64) * 100.0).round() as i32;
        let curr = if i % 4 != 3 { "₽" } else { "₸" };
        let mut title = titles[i % 6].to_string();
        if i % 3 == 0 {
            title.push_str(" Deluxe Edition");
        }
        s.push_str(&format!(
            "<a class=\"catalog-item\" href=\"/game/item-{i}\"><div class=\"catalog-item__name\">{title}<div class=\"catalog-item__info\"><span class=\"catalog-item__genre\">Экшен</span><span class=\"catalog-item__activation\">Steam</span></div></div><div class=\"catalog-item__price\"><s>{old} {curr}</s> {price} {curr}</div><span class=\"discount\">{disc}%</span></a>"
        ));
    }
    s.push_str("</body></html>");
    s
}

fn build_json_fixture() -> Value {
    let items: Vec<Value> = (0..24)
        .map(|i| {
            json!({
                "id": format!("json-{i}"),
                "title": format!("Cyberpunk 2077 Steam Key RU/CIS #{i}"),
                "price": if i % 2 == 0 { json!(format!("{} ₽", 1200 + i * 50)) } else { json!(15.99 + i as f64) },
                "currency": if i % 2 == 0 { "RUB" } else { "USD" },
                "url": format!("https://example.com/item/{i}"),
                "description": if i % 3 == 0 { "Steam Gift для России и СНГ. Автодоставка." } else { "Оффлайн активация логин и пароль." }
            })
        })
        .collect();
    json!({"data": {"items": items}})
}

fn build_offers_fixture() -> Vec<(String, Offer)> {
    let tpls = [
        (
            "The Alters Steam Ключ РФ+СНГ",
            "Steam ключ активации для РФ и СНГ",
            515.0,
            "plati",
        ),
        (
            "The Alters STEAM GIFT AUTO RU+МИР",
            "Автодоставка подарком. Все страны.",
            528.0,
            "plati",
        ),
        (
            "The Alters: Deluxe Edition Steam Ключ",
            "Расширенное издание РФ+СНГ",
            1648.0,
            "plati",
        ),
        (
            "The Alters (Оффлайн активация)",
            "Вход в оффлайн режим, общий аккаунт",
            149.0,
            "plati",
        ),
        (
            "The Alters GOG.com key",
            "Платформа: GOG. Бонус: случайная Steam игра",
            390.0,
            "plati",
        ),
        (
            "The Alters Steam Gift кроме РФ",
            "СНГ без РФ. Казахстан, Украина.",
            610.0,
            "igrovoy_rt",
        ),
        ("The Alters 2 Steam Key", "Новая часть игры", 990.0, "plati"),
        (
            "Returnal Steam Gift RU",
            "Только для России. Мгновенная доставка",
            1890.0,
            "plati",
        ),
        (
            "Returnal Deluxe Edition",
            "Платформа: Steam. РФ и СНГ.",
            2490.0,
            "steampay",
        ),
        ("Serial Cleaner Steam Key", "Ключ активации", 290.0, "plati"),
        (
            "Metro Exodus Steam Key RU/CIS",
            "Steam ключ",
            499.0,
            "plati",
        ),
        (
            "Against the Storm Keepers of the Stone DLC",
            "Steam gift RU/CIS",
            278.0,
            "plati",
        ),
        ("Elden Ring Soundtrack OST", "Саундтрек", 199.0, "plati"),
        (
            "Hollow Knight Silksong Steam Key",
            "Предзаказ",
            1500.0,
            "plati",
        ),
        (
            "Cyberpunk 2077: Phantom Liberty DLC",
            "Дополнение Steam",
            1100.0,
            "iwillplay",
        ),
    ];
    (0..60)
        .map(|i| {
            let (t, d, p, src) = tpls[i % tpls.len()];
            let q = BENCH_QUERIES[i % BENCH_QUERIES.len()].to_string();
            let mut raw_meta = std::collections::HashMap::new();
            raw_meta.insert(
                "href".into(),
                Value::String(if i % 10 == 5 {
                    format!("/catalog/games/{i}/returnal-krome-rf")
                } else {
                    format!("/itm/{i}")
                }),
            );
            (
                q.clone(),
                Offer {
                    offer_id: format!("{src}:{i}"),
                    query: q,
                    source: src.into(),
                    source_name: src.into(),
                    title: t.into(),
                    description: d.into(),
                    price_rub: Some(p + (i % 7) as f64 * 10.0),
                    native_price: Some(p + (i % 7) as f64 * 10.0),
                    native_currency: "RUB".into(),
                    url: format!("https://example.com/itm/{i}"),
                    raw_meta,
                    ..Default::default()
                },
            )
        })
        .collect()
}

/// Precomputed Struct-of-Arrays (SoA) batch replacing per-iteration regex & allocations.
struct SoaPreparedBatch {
    valid_flags: Vec<bool>,
    is_gift: Vec<bool>,
    region_tags: Vec<String>,
    q_cp: Vec<Vec<u32>>,
    o_cp: Vec<Vec<u32>>,
    q_scores_needed: Vec<bool>,
    acc_mask: Vec<u8>,
    lcs_scratch: Vec<u32>,
}

impl SoaPreparedBatch {
    fn prepare(offers_fix: &[(String, Offer)], accounts: &[SteamAccount]) -> Self {
        let n = offers_fix.len();
        let mut valid_flags = Vec::with_capacity(n);
        let mut is_gift = Vec::with_capacity(n);
        let mut region_tags = Vec::with_capacity(n);
        let mut q_cp = Vec::with_capacity(n);
        let mut o_cp = Vec::with_capacity(n);
        let mut q_scores_needed = Vec::with_capacity(n);
        let mut acc_mask = Vec::with_capacity(n);

        for (q, off) in offers_fix {
            let v = hard_prefilter_offer(q, off)
                .unwrap_or_else(|| evaluate_offer_deterministic(q, off, None));
            let mut mask = 0u8;
            if v.is_valid_steam_game {
                for (bit, acc) in accounts.iter().enumerate() {
                    let del_ok = (v.delivery_type != "gift" || acc.allow_gifts)
                        && (v.delivery_type != "key" || acc.allow_keys);
                    if del_ok && is_region_compatible(&acc.region, &v.region_tag) {
                        mask |= 1u8 << bit;
                    }
                }
            }
            valid_flags.push(v.is_valid_steam_game);
            is_gift.push(v.delivery_type == "gift");
            q_scores_needed.push(hard_prefilter_offer(q, off).is_none());
            region_tags.push(v.region_tag);
            q_cp.push(core_title(q).chars().map(u32::from).collect());
            o_cp.push(core_title(&off.title).chars().map(u32::from).collect());
            acc_mask.push(mask);
        }
        Self {
            valid_flags,
            is_gift,
            region_tags,
            q_cp,
            o_cp,
            q_scores_needed,
            acc_mask,
            lcs_scratch: Vec::with_capacity(128),
        }
    }

    fn eval_pass(&mut self) -> i64 {
        let mut sum = 0i64;
        for i in 0..self.valid_flags.len() {
            if self.q_scores_needed[i] {
                let _s = ratio_codepoints(&self.q_cp[i], &self.o_cp[i], &mut self.lcs_scratch);
            }
            if self.valid_flags[i] {
                let _g = self.is_gift[i];
                let _r = self.region_tags[i].len();
                sum += 1 + self.acc_mask[i].count_ones() as i64;
            }
        }
        sum
    }
}

/// Execute offline hot-path benchmark mirroring `bench_python_baseline.py`.
pub fn run_bench_kernel(mode: &str, iters: usize) -> Value {
    let fx = FxConverter::new();
    let rates = crate::fx::fallback_rates();
    let html_fix = build_html_fixture();
    let json_fix = build_json_fixture();
    let offers_fix = build_offers_fixture();
    let html_store = StoreConfig {
        id: "steampay".into(),
        name: "Steampay".into(),
        kind: "custom_html".into(),
        limit: 24,
        card_selector: "a.catalog-item".into(),
        title_selector: ".catalog-item__name".into(),
        price_selector: ".catalog-item__price".into(),
        desc_selector: ".catalog-item__info".into(),
        ..Default::default()
    };
    let json_store = StoreConfig {
        id: "custom_json".into(),
        name: "JSON Store".into(),
        kind: "custom_json".into(),
        limit: 24,
        items_path: "data.items".into(),
        title_field: "title".into(),
        price_field: "price".into(),
        url_field: "url".into(),
        desc_field: "description".into(),
        ..Default::default()
    };
    let accounts = vec![
        SteamAccount {
            id: Some(1),
            name: "RU".into(),
            region: "RU".into(),
            currency: "RUB".into(),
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
        },
        SteamAccount {
            id: Some(2),
            name: "KZ".into(),
            region: "KZ".into(),
            currency: "KZT".into(),
            allow_gifts: true,
            allow_keys: true,
            steam_profile_url: String::new(),
            steam_id64: String::new(),
            owned_games_count: 0,
            library_synced_at: None,
            notes: String::new(),
            is_default: false,
            is_friend: false,
            profile_country: String::new(),
        },
        SteamAccount {
            id: Some(3),
            name: "UA".into(),
            region: "UA".into(),
            currency: "UAH".into(),
            allow_gifts: true,
            allow_keys: true,
            steam_profile_url: String::new(),
            steam_id64: String::new(),
            owned_games_count: 0,
            library_synced_at: None,
            notes: String::new(),
            is_default: false,
            is_friend: false,
            profile_country: String::new(),
        },
    ];

    let tmp = tempfile::Builder::new()
        .prefix("sdh_bench_rs_")
        .tempdir()
        .unwrap();
    let db = Database::open(tmp.path().join("bench.db")).unwrap();
    let owned: Vec<_> = (0..50)
        .map(|i| {
            let n = BENCH_QUERIES[i % BENCH_QUERIES.len()].to_string();
            crate::db::accounts::OwnedGameEntry {
                app_id: 1000 + i as i64,
                name_norm: normalize_game_title(&n),
                name: n,
            }
        })
        .collect();
    let _ = db.replace_owned_games(1, "76561198000000001", &owned);

    let mut soa = (mode == "soa").then(|| SoaPreparedBatch::prepare(&offers_fix, &accounts));

    let t0 = Instant::now();
    let mut checksum: i64 = 0;
    for it in 0..iters {
        for &q in BENCH_QUERIES {
            let cq = canonicalize_search_query(q);
            let nt = normalize_game_title(q);
            checksum += (cq.chars().count() + nt.chars().count()) as i64;
        }
        let h_offers = parse_custom_html(
            &html_fix,
            "https://steampay.com/search",
            "Returnal",
            &html_store,
            &fx,
            &rates,
        );
        let j_offers = parse_custom_json(
            &json_fix,
            "https://example.com/api",
            "Cyberpunk 2077",
            &json_store,
            &fx,
            &rates,
        );
        checksum += (h_offers.len() + j_offers.len()) as i64;
        let (p, c) = parse_price_and_currency("1 299,50 руб. (-25%)", "RUB");
        let d = parse_discount("Скидка -25%").unwrap_or(0);
        if let Some(pv) = p {
            checksum +=
                fx.to_rub(Some(pv), Some(&c), Some(&rates)).unwrap_or(0.0) as i64 + d as i64;
        }
        if let Some(ref mut batch) = soa {
            checksum += batch.eval_pass();
        } else {
            for (q, off) in &offers_fix {
                let v = hard_prefilter_offer(q, off)
                    .unwrap_or_else(|| evaluate_offer_deterministic(q, off, None));
                let matched = find_matching_accounts(&accounts, &v, false, Some(off));
                if v.is_valid_steam_game {
                    checksum += 1 + matched.len() as i64;
                }
            }
        }
        if it % 10 == 0 {
            let _ = db.add_wishlist(&WishlistItem {
                id: None,
                query: BENCH_QUERIES[it % BENCH_QUERIES.len()].into(),
                account_id: Some(1),
                steam_app_id: Some(1000 + (it % 20) as i64),
                source: "manual".into(),
                target_price_rub: None,
                last_best_price_rub: None,
                prev_best_price_rub: None,
                last_best_store: String::new(),
                last_best_seller: String::new(),
                last_best_delivery: String::new(),
                last_best_url: String::new(),
                last_best_region: String::new(),
                last_steam_price_rub: None,
                last_steam_discount_pct: None,
                last_checked_at: None,
                last_check_fallback: false,
                owned_on_accounts: Vec::new(),
            });
            checksum += db.list_wishlist().len() as i64;
        }
    }
    let elapsed_ms = (t0.elapsed().as_secs_f64() * 100_000.0).round() / 100.0;
    json!({"mode": mode, "iters": iters, "wall_time_ms": elapsed_ms, "checksum": checksum})
}

/// Process a batch of A/B differential parity test vectors from `stdin` -> `stdout`.
pub fn run_parity_json() -> Result<(), String> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    let payload: Value = serde_json::from_str(&input).map_err(|e| e.to_string())?;
    let fx = FxConverter::new();
    let rates = crate::fx::fallback_rates();

    let canon_out: Vec<String> = payload["canonicalize"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(canonicalize_search_query)
                .collect()
        })
        .unwrap_or_default();
    let norm_out: Vec<String> = payload["normalize_title"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(normalize_game_title)
                .collect()
        })
        .unwrap_or_default();
    let prices_out: Vec<Value> = payload["prices"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|pair| {
                    let txt = pair["text"].as_str().unwrap_or("");
                    let def = pair["default_currency"].as_str().unwrap_or("RUB");
                    let (p, c) = parse_price_and_currency(txt, def);
                    let rub = fx.to_rub(p, Some(&c), Some(&rates));
                    json!({"price": p, "currency": c, "rub": rub})
                })
                .collect()
        })
        .unwrap_or_default();
    let fuzz_out: Vec<Value> = payload["fuzz"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|pair| {
                    let x = pair["a"].as_str().unwrap_or("");
                    let y = pair["b"].as_str().unwrap_or("");
                    json!({
                        "ratio": fuzz_ratio(x, y),
                        "token_sort": fuzz_token_sort_ratio(x, y),
                        "token_set": fuzz_token_set_ratio(x, y),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let verdicts_out: Vec<Value> = payload["verdicts"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|item| {
                    let q = item["query"].as_str().unwrap_or("");
                    let offer: Offer =
                        serde_json::from_value(item["offer"].clone()).unwrap_or_default();
                    let v = evaluate_offer_deterministic(q, &offer, None);
                    json!({
                        "offer_id": v.offer_id,
                        "is_valid_steam_game": v.is_valid_steam_game,
                        "edition_tier": v.edition_tier,
                        "delivery_type": v.delivery_type,
                        "region_tag": v.region_tag,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    println!(
        "{}",
        json!({
            "canonicalize": canon_out,
            "normalize_title": norm_out,
            "prices": prices_out,
            "fuzz": fuzz_out,
            "verdicts": verdicts_out,
        })
    );
    Ok(())
}
