//! Core unit and property-based tests covering normalization, pricing, SSRF,
//! Digiseller options, Steampay DOM, Augmented Steam, LLM parsing, and logging.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use proptest::prelude::*;
use serde_json::json;

use steam_deal_hunter::api::slugify_store_id;
use steam_deal_hunter::collectors::base::{
    detect_antibot_challenge, parse_discount, parse_price_and_currency,
};
use steam_deal_hunter::collectors::builtins::parse_igrovoy_rt_rsc_products;
use steam_deal_hunter::collectors::custom_store::{parse_custom_html, parse_custom_json};
use steam_deal_hunter::collectors::page_reader::{
    distill_html_for_llm, infer_url_template_and_query,
};
use steam_deal_hunter::collectors::plati::{apply_digiseller_region_options, is_ru_variant_text};
use steam_deal_hunter::collectors::steam_history::build_historical_low;
use steam_deal_hunter::collectors::steam_profile::{parse_owned_games_xml, parse_profile_input};
use steam_deal_hunter::collectors::steam_store::is_exact_steam_game;
use steam_deal_hunter::fx::{fallback_rates, FxConverter};
use steam_deal_hunter::logging::{DailyDateLogger, LogLevel};
use steam_deal_hunter::matchers::llm::{extract_json_obj, parse_retry_after};
use steam_deal_hunter::matchers::normalize::{canonicalize_search_query, normalize_game_title};
use steam_deal_hunter::matchers::rules::{
    evaluate_offer_deterministic, hard_prefilter_offer, is_offer_compatible_with_account,
    is_region_compatible, needs_llm_review, non_steam_body_line_re,
};
use steam_deal_hunter::matchers::soa_scorer::{
    fuzz_ratio, fuzz_token_set_ratio, fuzz_token_sort_ratio, SoaOfferBatch,
};
use steam_deal_hunter::models::{Offer, SteamAccount, SteamRegionalPrice, StoreConfig};
use steam_deal_hunter::security::{check_ip_public, validate_public_http_url_syntax};

#[test]
fn test_canonicalize_hyphen_apostrophe_and_n_plus_plus() {
    assert_eq!(
        canonicalize_search_query("Against the Storm - Keepers of the Stone"),
        canonicalize_search_query("Against the Storm Keepers of the Stone")
    );
    assert_eq!(
        canonicalize_search_query("Baldur’s Gate 3"),
        "Baldur's Gate 3"
    );
    assert_eq!(canonicalize_search_query("N++"), "N++");
    assert_eq!(
        canonicalize_search_query("«The Witcher III: Wild Hunt»®"),
        "The Witcher III Wild Hunt"
    );
    assert_eq!(
        normalize_game_title("The Witcher III: Wild Hunt"),
        "witcher 3 wild hunt"
    );
}

#[test]
fn test_antibot_detector_and_discounts() {
    assert!(
        detect_antibot_challenge(Some(401), "<script src=\"/__qrator/qauth.js\"></script>")
            .is_some()
    );
    assert!(detect_antibot_challenge(Some(403), "cf-turnstile").is_some());
    assert!(
        detect_antibot_challenge(Some(200), "<html><title>Just a moment...</title></html>")
            .is_some()
    );
    assert!(
        detect_antibot_challenge(Some(200), &format!("<div>{}</div>", "x".repeat(30000))).is_none()
    );
    assert_eq!(parse_discount("-35%"), Some(-35));
    assert_eq!(parse_discount("−75 %"), Some(-75));
    assert_eq!(parse_discount("-150%"), None);
}

#[test]
fn test_price_and_currency_edge_cases() {
    assert_eq!(
        parse_price_and_currency("1 299,50 руб.", "RUB"),
        (Some(1299.5), "RUB".into())
    );
    assert_eq!(
        parse_price_and_currency("1 299р.", "RUB"),
        (Some(1299.0), "RUB".into())
    );
    assert_eq!(
        parse_price_and_currency("Скидка -25% 14 900 ₸", "RUB"),
        (Some(14900.0), "KZT".into())
    );
    assert_eq!(
        parse_price_and_currency("ARS$ 1,299.50", "RUB"),
        (Some(1299.5), "ARS".into())
    );
    assert_eq!(
        parse_price_and_currency("R$ 99,90", "RUB"),
        (Some(99.9), "BRL".into())
    );
    assert_eq!(
        parse_price_and_currency("€ 19.99", "RUB"),
        (Some(19.99), "EUR".into())
    );
}

#[test]
fn test_steampay_nested_info_does_not_pollute_title() {
    let html = r#"
    <html><body>
      <a class="catalog-item" href="/game/returnal">
        <div class="catalog-item__name">Returnal
          <div class="catalog-item__info">
            <span class="catalog-item__genre">Экшен</span>
            <span class="catalog-item__activation">Steam</span>
          </div>
        </div>
        <div class="catalog-item__price"><s>3999 ₽</s> 1899 ₽</div>
      </a>
    </body></html>"#;
    let store = StoreConfig {
        id: "steampay".into(),
        name: "Steampay".into(),
        kind: "custom_html".into(),
        limit: 8,
        card_selector: "a.catalog-item".into(),
        title_selector: ".catalog-item__name".into(),
        price_selector: ".catalog-item__price".into(),
        desc_selector: ".catalog-item__info".into(),
        ..Default::default()
    };
    let fx = FxConverter::new();
    let rates = fallback_rates();
    let offers = parse_custom_html(
        html,
        "https://steampay.com/search?q=Returnal",
        "Returnal",
        &store,
        &fx,
        &rates,
    );
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].title, "Returnal");
    assert_eq!(offers[0].price_rub, Some(1899.0));
}

#[test]
fn test_custom_json_currency_conversion_and_js_href_blocked() {
    let data = json!({
        "data": {
            "items": [
                {"id": "1", "title": "Terraria", "price": 10.0, "currency": "USD", "url": "/terraria"},
                {"id": "2", "title": "Evil", "price": 1.0, "currency": "RUB", "url": "javascript:alert(1)"}
            ]
        }
    });
    let store = StoreConfig {
        id: "js".into(),
        name: "JS".into(),
        kind: "custom_json".into(),
        limit: 5,
        items_path: "data.items".into(),
        title_field: "title".into(),
        price_field: "price".into(),
        url_field: "url".into(),
        ..Default::default()
    };
    let fx = FxConverter::new();
    let rates = fallback_rates();
    let offers = parse_custom_json(
        &data,
        "https://shop.example/api",
        "Terraria",
        &store,
        &fx,
        &rates,
    );
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].price_rub, Some(832.0));
    assert_eq!(offers[0].url, "https://shop.example/terraria");
}

#[test]
fn test_prefilter_plural_foreign_title_sequel_and_regions() {
    let mk = |title: &str, desc: &str, price: f64| Offer {
        offer_id: "plati:1".into(),
        query: "q".into(),
        source: "plati".into(),
        source_name: "Plati".into(),
        title: title.into(),
        description: desc.into(),
        price_rub: Some(price),
        url: "https://plati.market/itm/1".into(),
        ..Default::default()
    };
    // Plural mismatch
    let v_pl = hard_prefilter_offer(
        "Serial Cleaners",
        &mk("Serial Cleaner Steam Key", "", 200.0),
    )
    .unwrap();
    assert!(!v_pl.is_valid_steam_game);
    assert_eq!(v_pl.reason, "prefilter:plural_mismatch");

    // Foreign title wrapper
    let v_ex = hard_prefilter_offer("EXODUS", &mk("Metro Exodus Steam Key", "", 400.0)).unwrap();
    assert_eq!(v_ex.reason, "prefilter:different_game_title");

    // Doom + 2 DLC is NOT Doom 2
    assert!(hard_prefilter_offer("Doom", &mk("Doom + 2 DLC Steam Key", "", 500.0)).is_none());
    assert!(hard_prefilter_offer("Doom", &mk("Doom 2 Steam Key", "", 500.0)).is_some());

    // Offline account rejected
    assert!(
        hard_prefilter_offer("Elden Ring", &mk("Elden Ring оффлайн активация", "", 99.0)).is_some()
    );

    // Region compatibility
    assert!(is_region_compatible("RU", "RU_ONLY"));
    assert!(!is_region_compatible("RU", "CIS_NO_RU"));
    assert!(is_region_compatible("KZ", "CIS_NO_RU"));
    assert!(is_region_compatible("UA", "UA_ONLY"));

    let acc_ru = SteamAccount {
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
    };
    let ok_v = evaluate_offer_deterministic(
        "Returnal",
        &mk("Returnal Steam Gift RU", "Только для России", 1500.0),
        None,
    );
    assert!(ok_v.is_valid_steam_game);
    assert_eq!(ok_v.delivery_type, "gift");
    assert_eq!(ok_v.region_tag, "RU_ONLY");
    assert!(is_offer_compatible_with_account(
        &acc_ru, &ok_v, false, None
    ));
}

#[test]
fn test_digiseller_region_options_and_price_modifier() {
    assert!(!is_ru_variant_text("Казахстан (кроме РФ)"));
    assert!(is_ru_variant_text("Для России"));

    let mut offer = Offer {
        offer_id: "plati:42".into(),
        price_rub: Some(1000.0),
        native_price: Some(1000.0),
        url: "https://plati.market/itm/42".into(),
        ..Default::default()
    };
    let prod = json!({
        "is_available": 1,
        "info": "<p>Steam Gift автодоставка</p>",
        "options": [{
            "label": "Выберите регион",
            "variants": [
                {"text": "Казахстан (кроме РФ)", "default": 1, "modify_value": 0},
                {"text": "Россия", "default": 0, "modify": "+", "modify_value": 250, "modify_type": "RUB"}
            ]
        }]
    });
    assert!(apply_digiseller_region_options(&mut offer, &prod));
    assert_eq!(offer.price_rub, Some(1250.0));
    assert!(offer.description.contains("Варианты региона:"));
}

#[test]
fn test_ssrf_vpn_fake_ip_and_special_ipv6() {
    // Public IP allowed
    assert!(check_ip_public(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), false).is_ok());
    // RFC 2544 Fake-IP allowed ONLY for DNS resolution, NEVER literal
    assert!(check_ip_public(IpAddr::V4(Ipv4Addr::new(198, 19, 1, 67)), false).is_err());
    assert!(check_ip_public(IpAddr::V4(Ipv4Addr::new(198, 19, 1, 67)), true).is_ok());
    // CGNAT always blocked
    assert!(check_ip_public(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), true).is_err());
    // IPv4-mapped loopback blocked
    let mapped_lo: Ipv6Addr = "::ffff:127.0.0.1".parse().unwrap();
    assert!(check_ip_public(IpAddr::V6(mapped_lo), true).is_err());
    // 6to4 embedding 127.0.0.1 blocked
    let six_to_four: Ipv6Addr = "2002:7f00:0001::1".parse().unwrap();
    assert!(check_ip_public(IpAddr::V6(six_to_four), true).is_err());
    // Syntax checks
    assert!(validate_public_http_url_syntax("http://198.19.1.67/search").is_err());
    assert!(validate_public_http_url_syntax("http://127.0.0.1:8765/").is_err());
    assert!(validate_public_http_url_syntax("http://user:pass@example.com/").is_err());
    assert!(validate_public_http_url_syntax("file:///C:/Windows/win.ini").is_err());
    assert!(validate_public_http_url_syntax("https://steampay.com/search?q=Terraria").is_ok());
}

#[test]
fn test_infer_url_template_preserves_hostname() {
    let (t, _, q) =
        infer_url_template_and_query("https://terraria.store/search?q=Elden+Ring", "Terraria");
    assert_eq!(t, "https://terraria.store/search?q={query}");
    assert_eq!(q, "Elden Ring");
    let (t2, _, _) =
        infer_url_template_and_query("https://terraria.store/games/terraria", "Terraria");
    assert_eq!(t2, "https://terraria.store/games/{query}");
}

#[test]
fn test_distill_html_and_augmented_steam_hints() {
    let html = r#"<html><head><title>Demo</title></head><body>
      <a class="game-card" href="/g/1"><h3 class="title">Game 1</h3><span class="price">500 ₽</span></a>
      <a class="game-card" href="/g/2"><h3 class="title">Game 2</h3><span class="price">700 ₽</span></a>
    </body></html>"#;
    let d = distill_html_for_llm(html, "https://demo.shop/search");
    assert_eq!(d.detected_kind, "custom_html");
    assert_eq!(d.heuristic_config["card_selector"], "a.game-card");

    let fx = FxConverter::new();
    let rates = fallback_rates();
    let acc_row = SteamRegionalPrice {
        region: "RU".into(),
        currency: "RUB".into(),
        app_id: Some(105600),
        native_price: Some(385.0),
        original_native_price: Some(385.0),
        price_rub: Some(385.0),
        discount_percent: Some(0),
        title: "Terraria".into(),
        available: true,
        ..Default::default()
    };
    let entry = json!({
        "lowest": {"price": {"amount": 192.0, "currency": "RUB"}, "regular": {"amount": 385.0}, "cut": 50, "timestamp": "2020-06-25T10:00:00Z"},
        "current": {"regular": {"amount": 385.0}}
    });
    let low = build_historical_low(105600, &entry, Some(&acc_row), &fx, &rates).unwrap();
    assert_eq!(low.hint_code, "old_record_check_steamdb");
    assert_eq!(low.discount_percent, Some(-50));
}

#[test]
fn test_steam_xml_cdata_and_llm_think_strip() {
    assert_eq!(
        parse_profile_input("https://steamcommunity.com/profiles/76561198000000001/").unwrap(),
        (Some("76561198000000001".into()), None)
    );
    let xml = r#"<gamesList><games><game><appID>105600</appID><name><![CDATA[Terraria & Friends]]></name></game></games></gamesList>"#;
    let games = parse_owned_games_xml(xml).unwrap();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].name, "Terraria & Friends");

    let obj =
        extract_json_obj("<think>reasoning {\"bad\":1}</think>\n```json\n{\"verdicts\":[]}\n```")
            .unwrap();
    assert!(obj["verdicts"].is_array());
    assert_eq!(
        parse_retry_after(None, "Model busy. Retry in 4.5s please.", 1.0, 10.0),
        4.5
    );
    assert_eq!(slugify_store_id("Мой Супер-Магазин!"), "moy_super_magazin");
}

#[test]
fn test_daily_logger_rollover_and_14_day_pruning() {
    let tmp = tempfile::tempdir().unwrap();
    let old_log = tmp.path().join("2026-11-01.log");
    std::fs::write(&old_log, "stale\n").unwrap();
    let date = Arc::new(Mutex::new(NaiveDate::from_ymd_opt(2026, 12, 24).unwrap()));
    let date_clone = date.clone();
    let logger = DailyDateLogger::with_clock(
        tmp.path(),
        14,
        Arc::new(move || *date_clone.lock().unwrap()),
    );
    logger.log(LogLevel::Info, "test", "day1");
    assert!(!old_log.exists());
    assert!(tmp.path().join("2026-12-24.log").exists());

    *date.lock().unwrap() = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
    logger.log(LogLevel::Debug, "test", "day2");
    assert!(tmp.path().join("2026-12-25.log").exists());
    logger.close();
}

#[test]
fn test_soa_scorer_matches_scalar_ratio() {
    let items = vec![
        ("returnal".into(), 1500.0, true),
        ("alters".into(), 515.0, true),
        ("invalid".into(), 0.0, true),
    ];
    let mut batch = SoaOfferBatch::from_items(&items);
    let q: Vec<u32> = "alters".chars().map(u32::from).collect();
    let mut scores = Vec::new();
    batch.score_all(&q, &mut scores);
    assert_eq!(scores[1], 100.0);
    assert_eq!(scores[2], 0.0);
    assert!((scores[0] - fuzz_ratio("alters", "returnal")).abs() < 1e-9);
    assert_eq!(fuzz_token_sort_ratio("a b c", "c a b"), 100.0);
    assert_eq!(
        fuzz_token_set_ratio("elden ring", "elden ring deluxe"),
        100.0
    );
    let _ = HashMap::<String, f64>::new();
}

proptest! {
    #[test]
    fn prop_canonicalize_never_panics_and_is_idempotent(s in "\\PC{0,80}") {
        let c1 = canonicalize_search_query(&s);
        let c2 = canonicalize_search_query(&c1);
        prop_assert_eq!(c1, c2);
    }

    #[test]
    fn prop_fuzz_ratio_bounded_and_symmetric(a in "[a-zа-я0-9 ]{0,24}", b in "[a-zа-я0-9 ]{0,24}") {
        let r1 = fuzz_ratio(&a, &b);
        let r2 = fuzz_ratio(&b, &a);
        prop_assert!((0.0..=100.0).contains(&r1));
        prop_assert!((r1 - r2).abs() < 1e-9);
    }

    #[test]
    fn prop_price_parser_never_panics(s in "\\PC{0,60}") {
        let (p, c) = parse_price_and_currency(&s, "RUB");
        if let Some(v) = p {
            prop_assert!(v > 0.0 && v.is_finite());
        }
        prop_assert!(!c.is_empty());
    }
}

#[test]
fn test_compound_plural_accounts_and_utf8_apostrophe() {
    let mk = |title: &str, desc: &str, price: f64| Offer {
        offer_id: "plati:t".into(),
        source: "plati".into(),
        title: title.into(),
        description: desc.into(),
        price_rub: Some(price),
        url: "https://plati.market/itm/99".into(),
        ..Default::default()
    };

    // Compound-word plural mismatches: Star Field <-> Starfields, Starfield <-> Star Fields
    let v1 = hard_prefilter_offer("Star Field", &mk("Starfields Steam Key", "", 99.0)).unwrap();
    assert_eq!(v1.reason, "prefilter:plural_mismatch");
    let v2 = hard_prefilter_offer("Starfield", &mk("Star Fields Steam Key", "", 99.0)).unwrap();
    assert_eq!(v2.reason, "prefilter:plural_mismatch");
    let v3 = hard_prefilter_offer("Starfields", &mk("Star Field Steam Key", "", 99.0)).unwrap();
    assert_eq!(v3.reason, "prefilter:plural_mismatch");

    // Typographic apostrophe must never panic (UTF-8 slicing regression)
    assert!(hard_prefilter_offer(
        "Baldur’s Gate 3",
        &mk("Baldur's Gate 3 Steam Gift", "", 1999.0)
    )
    .is_none());

    // Account seller leaks rejected
    for acc_title in [
        "Outcast - A New Beginning | STEAM АККАУНТ",
        "Outcast - A New Beginning Личный аккаунт",
        "Outcast - A New Beginning Офлайн-активация",
        "Outcast - A New Beginning Семейный доступ",
    ] {
        let vr = hard_prefilter_offer("Outcast - A New Beginning", &mk(acc_title, "", 99.0));
        assert!(vr.is_some(), "expected rejection for: {acc_title}");
        assert_eq!(vr.unwrap().reason, "prefilter:account_rental_or_service");
    }

    // Valid gift "на ваш аккаунт" must NOT be rejected
    assert!(hard_prefilter_offer(
        "Outcast - A New Beginning",
        &mk(
            "Outcast - A New Beginning Гифт на ваш аккаунт РФ",
            "",
            1200.0
        )
    )
    .is_none());

    // Words ending in "rent" must NOT be rejected
    assert!(
        hard_prefilter_offer("Different", &mk("Different Steam Key Global", "", 400.0)).is_none()
    );
    assert!(hard_prefilter_offer("Torrent", &mk("Torrent Steam Key Global", "", 400.0)).is_none());

    // Bonus footer stripped so key is not misclassified as gift
    let kv = evaluate_offer_deterministic(
        "Returnal",
        &mk(
            "Returnal Steam Ключ РФ",
            "Официальный ключ активации. Подарок за отзыв!",
            1499.0,
        ),
        None,
    );
    assert_eq!(kv.delivery_type, "key");

    // Deluxe Edition - Season Pass must NOT bypass standalone DLC filter
    let sp = evaluate_offer_deterministic(
        "Outcast A New Beginning",
        &mk(
            "Outcast - A New Beginning Deluxe Edition - Season Pass Steam Key",
            "",
            300.0,
        ),
        Some(false),
    );
    assert!(!sp.is_valid_steam_game);
    assert_eq!(sp.edition_tier, "dlc");
    assert_eq!(sp.reason, "standalone_dlc");

    // Explicit DLC target keeps edition_tier == "dlc"
    let dlc_ok = evaluate_offer_deterministic(
        "Outcast Keepers DLC",
        &mk("Outcast Keepers DLC Steam Key RU", "", 350.0),
        Some(true),
    );
    assert!(dlc_ok.is_valid_steam_game);
    assert_eq!(dlc_ok.edition_tier, "dlc");

    // Official Steam store match must reject plural/compound mismatches like Star Fields
    assert!(!is_exact_steam_game("Starfield", "Star Fields", "game"));
    assert!(!is_exact_steam_game("Star Field", "Star Fields", "game"));
    assert!(is_exact_steam_game("Starfield", "Starfield", "game"));

    // Account bundle titles ("+ ИГРЫ Steam") and shared-account body instructions rejected
    let v_bundle_acc = hard_prefilter_offer(
        "Vampire Syndicate: Gangs of MoonFall",
        &mk(
            "💎Vampire Syndicate: Gangs of MoonFall + ИГРЫ Steam ✔️",
            "",
            166.16,
        ),
    )
    .unwrap();
    assert_eq!(v_bundle_acc.reason, "prefilter:account_rental_or_service");

    let v_body_acc = evaluate_offer_deterministic(
        "Vampire Syndicate: Gangs of MoonFall",
        &mk(
            "Vampire Syndicate: Gangs of MoonFall Steam",
            "Login:Password от общего аккаунта steam с игрой. Доступ к аккаунту остается навсегда.",
            166.16,
        ),
        Some(false),
    );
    assert!(!v_body_acc.is_valid_steam_game);
    assert_eq!(v_body_acc.reason, "body_account_or_region_swap");

    // Exact-name DLC match allowed in Steam Store lookup; partial base->DLC match rejected
    assert!(is_exact_steam_game(
        "Hotel Tales - Thunderbound Vixens",
        "Hotel Tales - Thunderbound Vixens",
        "dlc"
    ));
    assert!(!is_exact_steam_game(
        "Hotel Tales",
        "Hotel Tales - Thunderbound Vixens",
        "dlc"
    ));
}

#[test]
fn test_needs_llm_review_gray_zone() {
    let mk = |title: &str, desc: &str, price: f64| Offer {
        offer_id: "plati:gz".into(),
        source: "plati".into(),
        title: title.into(),
        description: desc.into(),
        price_rub: Some(price),
        url: "https://plati.market/itm/7".into(),
        ..Default::default()
    };

    // Clean green-zone accept -> skips LLM
    let green = mk("Returnal Steam Gift RU", "Автодоставка.", 1500.0);
    let vg = evaluate_offer_deterministic("Returnal", &green, Some(false));
    assert!(!needs_llm_review("Returnal", &green, &vg, Some(2000.0)));

    // Suspiciously cheap (<= -65%) -> goes to LLM
    let cheap = mk("Returnal Steam Gift RU", "Автодоставка.", 200.0);
    let vc = evaluate_offer_deterministic("Returnal", &cheap, Some(false));
    assert!(needs_llm_review("Returnal", &cheap, &vc, Some(2000.0)));

    // Silent default GLOBAL (no explicit region keyword) -> goes to LLM
    let silent = mk("Returnal Steam Key", "Быстрая доставка", 1500.0);
    let vs = evaluate_offer_deterministic("Returnal", &silent, Some(false));
    assert_eq!(vs.region_tag, "GLOBAL");
    assert!(needs_llm_review("Returnal", &silent, &vs, Some(2000.0)));

    // Long description -> goes to LLM
    let long_desc = mk("Returnal Steam Gift RU", &"a".repeat(250), 1500.0);
    let vl = evaluate_offer_deterministic("Returnal", &long_desc, Some(false));
    assert!(needs_llm_review("Returnal", &long_desc, &vl, Some(2000.0)));

    // Clear deterministic reject -> skips LLM
    let dlc = mk("Returnal - Soundtrack OST Steam Key", "", 200.0);
    let vd = evaluate_offer_deterministic("Returnal", &dlc, Some(false));
    assert!(!vd.is_valid_steam_game);
    assert!(!needs_llm_review("Returnal", &dlc, &vd, Some(2000.0)));
}

#[test]
fn test_universal_dlc_pack_and_unrequested_subtitle() {
    let mk = |title: &str, price: f64| Offer {
        offer_id: "plati:dlc".into(),
        source: "plati".into(),
        title: title.into(),
        price_rub: Some(price),
        url: "https://plati.market/itm/123".into(),
        ..Default::default()
    };

    // Universal "... Pack" rejected as DLC
    for pack_title in [
        "The Mound: Omen of Cthulhu- Lost Explorers'' Swords Pack",
        "The Mound: Omen of Cthulhu - Characters & Items Pack",
    ] {
        let v = evaluate_offer_deterministic(
            "The Mound: Omen of Cthulhu",
            &mk(pack_title, 144.0),
            Some(false),
        );
        assert!(!v.is_valid_steam_game, "expected reject for {pack_title}");
        assert_eq!(v.edition_tier, "dlc");
        assert_eq!(v.reason, "standalone_dlc_pack");
    }

    // Universal unrequested subtitle rejected for multi-word base game
    let gr = evaluate_offer_deterministic(
        "Gunfire Reborn",
        &mk("Gunfire Reborn - Visitors of Spirit Realm", 199.0),
        Some(false),
    );
    assert!(!gr.is_valid_steam_game);
    assert_eq!(gr.edition_tier, "dlc");
    assert_eq!(gr.reason, "unrequested_subtitle_or_dlc");

    // Emoji and variation-selector prefixes must not bypass unrequested subtitle detection
    let achilles = evaluate_offer_deterministic(
        "Achilles: Survivor",
        &mk(
            "🚀 Achilles: Survivor - The Cursed Necromancer 🤖 Steam Gift",
            92.0,
        ),
        Some(false),
    );
    assert!(!achilles.is_valid_steam_game);
    assert_eq!(achilles.edition_tier, "dlc");
    assert_eq!(achilles.reason, "unrequested_subtitle_or_dlc");

    let mafia = evaluate_offer_deterministic(
        "Mafia: The Old Country",
        &mk(
            "\u{fe0f}Mafia: The Old Country - Man of Honor STEAM GIFT",
            893.01,
        ),
        Some(false),
    );
    assert!(!mafia.is_valid_steam_game);
    assert_eq!(mafia.edition_tier, "dlc");
    assert_eq!(mafia.reason, "unrequested_subtitle_or_dlc");

    // Positive guards: base game, Deluxe Edition, 1 trailing word, and 4-Pack stay valid
    let deluxe = evaluate_offer_deterministic(
        "The Mound: Omen of Cthulhu",
        &mk("The Mound: Omen of Cthulhu - Deluxe Edition", 858.0),
        Some(false),
    );
    assert!(deluxe.is_valid_steam_game);
    assert_eq!(deluxe.edition_tier, "expanded");

    let base = evaluate_offer_deterministic(
        "The Mound: Omen of Cthulhu",
        &mk("The Mound: Omen of Cthulhu STEAM GIFT АВТОДОСТАВКА", 1081.0),
        Some(false),
    );
    assert!(base.is_valid_steam_game);
    assert_eq!(base.edition_tier, "standard");

    let outcast = evaluate_offer_deterministic(
        "outcast a new",
        &mk("Outcast - A New Beginning Steam Gift RU", 350.0),
        Some(false),
    );
    assert!(outcast.is_valid_steam_game);

    let four_pack = evaluate_offer_deterministic(
        "Terraria",
        &mk("Terraria 4-Pack Steam Gift", 999.0),
        Some(false),
    );
    assert!(four_pack.is_valid_steam_game);
    assert_eq!(four_pack.edition_tier, "expanded");
}

#[test]
fn test_plati_disguised_shared_account_rejected_after_digiseller_enrichment() {
    let mut offer = Offer {
        offer_id: "plati:4070767".into(),
        query: "Hellboy Web of Wyrd".into(),
        source: "plati".into(),
        title: "⭐️ Hellboy Web of Wyrd [Steam/Global][CashBack]".into(),
        price_rub: Some(112.02),
        url: "https://plati.market/itm/hellboy-web-of-wyrd-steam-global-cashback/4070767".into(),
        ..Default::default()
    };
    let product = json!({
        "is_available": 1,
        "info": "✅It is a SHARED STEAM account only used in offline mode!<br />✅Это ОБЩАЯ учетная запись STEAM, используемая только в автономном режиме!<br />✅Товар поставляется как аккаунт Steam.<br />✅Тип доставки (ID - Пароль)",
        "add_info": "- Поставляется как «Steam» аккаунт. Его информация не меняется."
    });
    assert!(apply_digiseller_region_options(&mut offer, &product));
    assert!(!offer.description.is_empty());

    let verdict = evaluate_offer_deterministic("Hellboy Web of Wyrd", &offer, Some(false));
    assert!(!verdict.is_valid_steam_game);
    assert_eq!(verdict.delivery_type, "account_offline");
    assert_eq!(verdict.reason, "body_account_or_region_swap");

    for desc in [
        "It is a SHARED STEAM account for PC.",
        "Это ОБЩАЯ учетная запись STEAM.",
        "Товар поставляется как аккаунт Steam.",
        "Поставляется как «Steam» аккаунт.",
        "Тип доставки (ID - Пароль)",
    ] {
        let mut o = offer.clone();
        o.description = desc.into();
        let v = evaluate_offer_deterministic("Hellboy Web of Wyrd", &o, Some(false));
        assert!(!v.is_valid_steam_game, "expected reject for desc: {desc}");
        assert_eq!(v.delivery_type, "account_offline");
    }
}

#[test]
fn test_ultrareview_v043_fixes() {
    use std::net::{IpAddr, Ipv6Addr};
    use steam_deal_hunter::collectors::plati::apply_digiseller_region_options_for_region;
    use steam_deal_hunter::matchers::llm::extract_json_obj;

    // 1. Base+DLC expanded bundles must be tagged "expanded", not "dlc"
    for (q, title) in [
        (
            "Elden Ring",
            "ELDEN RING Shadow of the Erdtree Edition Steam Key",
        ),
        ("RimWorld", "RimWorld + 6 DLC Steam Ключ РФ"),
    ] {
        let o = Offer {
            offer_id: "plati:123".into(),
            query: q.into(),
            source: "plati".into(),
            title: title.into(),
            price_rub: Some(2999.0),
            url: "https://plati.market/itm/123".into(),
            ..Default::default()
        };
        let v = evaluate_offer_deterministic(q, &o, Some(false));
        assert!(v.is_valid_steam_game, "expected valid bundle: {title}");
        assert_eq!(
            v.edition_tier, "expanded",
            "expected expanded tier: {title}"
        );
    }

    // 2. English word "Try" must not be misclassified as TRY currency
    let (price, curr) = parse_price_and_currency("Try now! $19.99", "USD");
    assert_eq!(price, Some(19.99));
    assert_eq!(curr, "USD");
    let (price_try, curr_try) = parse_price_and_currency("450 TRY", "USD");
    assert_eq!(price_try, Some(450.0));
    assert_eq!(curr_try, "TRY");

    // 3. IPv6 SSRF filter rejects NAT64, IPv4-compatible, and site-local
    for addr in [
        "64:ff9b::127.0.0.1".parse::<Ipv6Addr>().unwrap(),
        "::127.0.0.1".parse::<Ipv6Addr>().unwrap(),
        "fec0::1".parse::<Ipv6Addr>().unwrap(),
        "100::1".parse::<Ipv6Addr>().unwrap(),
    ] {
        assert!(
            check_ip_public(IpAddr::V6(addr), false).is_err(),
            "expected SSRF reject for {addr}"
        );
    }

    // 4. extract_json_obj recovers from orphan </think> and trailing prose with '}'
    let orphan = r#"considering {bad json} </think> {"verdicts":[{"offer_id":"a"}]} trailing }"#;
    let parsed = extract_json_obj(orphan).unwrap();
    assert!(parsed.get("verdicts").is_some());

    // 5. Digiseller RU variant adjustment only applies for RU account region & records raw_meta flag
    let prod = json!({
        "is_available": 1,
        "options": [{
            "label": "Регион активации",
            "variants": [
                {"text": "Казахстан", "default": true, "modify_value": 0},
                {"text": "Россия (РФ)", "default": false, "modify": "+", "modify_value": 500, "modify_type": "RUB"}
            ]
        }]
    });
    let mut o_kz = Offer {
        offer_id: "plati:kz".into(),
        title: "Cyberpunk 2077 Steam Gift".into(),
        price_rub: Some(1500.0),
        native_price: Some(1500.0),
        ..Default::default()
    };
    assert!(apply_digiseller_region_options_for_region(
        &mut o_kz, &prod, "KZ"
    ));
    assert_eq!(o_kz.price_rub, Some(1500.0));
    assert_eq!(o_kz.raw_meta["digiseller_has_ru_option"], json!(true));

    let mut o_ru = Offer {
        offer_id: "plati:ru".into(),
        title: "Cyberpunk 2077 Steam Gift".into(),
        price_rub: Some(1500.0),
        native_price: Some(1500.0),
        ..Default::default()
    };
    assert!(apply_digiseller_region_options_for_region(
        &mut o_ru, &prod, "RU"
    ));
    assert_eq!(o_ru.price_rub, Some(2000.0));
    assert_eq!(o_ru.raw_meta["digiseller_has_ru_option"], json!(true));
}

#[test]
fn test_swiss_storefront_country_and_currency() {
    use steam_deal_hunter::matchers::rules::{account_region_to_cc, expand_custom_regions};
    use steam_deal_hunter::models::{OfferVerdict, SUPPORTED_CURRENCIES};

    assert_eq!(account_region_to_cc("CH"), "CH");
    assert!(SUPPORTED_CURRENCIES.contains(&"CHF"));
    assert!(expand_custom_regions(&["CH".into()]).contains("GLOBAL"));
    assert_eq!(
        parse_price_and_currency("19.99 CHF", "RUB"),
        (Some(19.99), "CHF".into())
    );
    let swiss: SteamAccount = serde_json::from_value(json!({
        "name": "Swiss", "region": "CH", "currency": "CHF"
    }))
    .unwrap();
    let offer = Offer {
        source: "steam_official".into(),
        raw_meta: HashMap::from([("steam_official_region".into(), json!("CH"))]),
        ..Default::default()
    };
    let verdict: OfferVerdict = serde_json::from_value(json!({
        "offer_id": "steam_ch", "is_valid_steam_game": true,
        "edition_tier": "standard", "delivery_type": "gift", "region_tag": "OTHER"
    }))
    .unwrap();
    assert!(is_offer_compatible_with_account(
        &swiss,
        &verdict,
        false,
        Some(&offer)
    ));
    let euro = SteamAccount {
        region: "EU".into(),
        ..swiss
    };
    assert!(!is_offer_compatible_with_account(
        &euro,
        &verdict,
        false,
        Some(&offer)
    ));
}

#[test]
fn test_unknown_region_only_allows_global_keys_and_blocks_steam_official() {
    use steam_deal_hunter::models::OfferVerdict;

    assert!(is_region_compatible("UNKNOWN", "GLOBAL"));
    for tag in [
        "RU_ONLY",
        "RU_CIS",
        "CIS_NO_RU",
        "KZ_ONLY",
        "UA_ONLY",
        "TR_ONLY",
        "OTHER",
    ] {
        assert!(
            !is_region_compatible("UNKNOWN", tag),
            "UNKNOWN region must reject {tag}"
        );
    }

    let friend: SteamAccount = serde_json::from_value(json!({
        "name": "Friend",
        "region": "UNKNOWN",
        "currency": "USD",
        "allow_keys": true,
        "allow_gifts": false,
        "is_friend": true
    }))
    .unwrap();

    let v_global_key: OfferVerdict = serde_json::from_value(json!({
        "offer_id": "k1", "is_valid_steam_game": true,
        "edition_tier": "standard", "delivery_type": "key", "region_tag": "GLOBAL"
    }))
    .unwrap();
    let v_ru_key: OfferVerdict = serde_json::from_value(json!({
        "offer_id": "k2", "is_valid_steam_game": true,
        "edition_tier": "standard", "delivery_type": "key", "region_tag": "RU_CIS"
    }))
    .unwrap();
    let v_global_gift: OfferVerdict = serde_json::from_value(json!({
        "offer_id": "g1", "is_valid_steam_game": true,
        "edition_tier": "standard", "delivery_type": "gift", "region_tag": "GLOBAL"
    }))
    .unwrap();
    let steam_off = Offer {
        source: "steam_official".into(),
        raw_meta: HashMap::from([("steam_official_region".into(), json!("US"))]),
        ..Default::default()
    };

    assert!(is_offer_compatible_with_account(
        &friend,
        &v_global_key,
        false,
        None
    ));
    assert!(!is_offer_compatible_with_account(
        &friend, &v_ru_key, false, None
    ));
    assert!(!is_offer_compatible_with_account(
        &friend,
        &v_global_gift,
        false,
        None
    ));
    assert!(!is_offer_compatible_with_account(
        &friend,
        &v_global_key,
        false,
        Some(&steam_off)
    ));
}

#[test]
fn test_distill_prefix_currency_skeleton_and_main_excerpt() {
    let usd_html = r#"<html><head><title>KeyShop</title><meta name="description" content="head-only-marker"></head>
        <body><main>
            <div class="game-card"><a href="/g/1"><h3 class="title">Terraria</h3><span class="price">$4.99</span></a></div>
            <div class="game-card"><a href="/g/2"><h3 class="title">Hades</h3><span class="price">$9.99</span></a></div>
        </main></body></html>"#;
    let d_usd = distill_html_for_llm(usd_html, "https://keyshop.example/search?q=Terraria");
    assert!(
        !d_usd.candidate_groups.is_empty(),
        "prefix currency ($4.99) must be detected"
    );
    assert_eq!(d_usd.detected_currency, "USD");
    assert!(!d_usd.is_empty_spa_shell);
    assert!(d_usd.dom_excerpt.contains("game-card"));
    assert!(!d_usd.dom_excerpt.contains("head-only-marker"));

    let skeleton_html = format!(
        r#"<html><head><title>SkeletonShop</title></head><body><nav>{}</nav><main><div class="catalog-content"><div class="description-price placeholder medium"></div></div></main></body></html>"#,
        "Menu link ".repeat(80)
    );
    let d_skel = distill_html_for_llm(&skeleton_html, "https://skeleton.example/games");
    assert!(d_skel.candidate_groups.is_empty());
    assert!(
        d_skel.is_empty_spa_shell,
        "large SSR page with price skeleton placeholders must be flagged for JS rendering"
    );
    assert!(d_skel.dom_excerpt.contains("description-price placeholder"));
}

#[test]
fn test_single_word_exact_token_and_token_alignment() {
    let mk = |title: &str| Offer {
        offer_id: "store:1".into(),
        source: "ggsel_2".into(),
        title: title.into(),
        description: "Steam Key RU/CIS".into(),
        price_rub: Some(515.0),
        url: "https://example.com/item/1".into(),
        ..Default::default()
    };

    // Single-word collisions must be rejected deterministically (Witchfire != Witchspire)
    let v_ws = evaluate_offer_deterministic("Witchfire", &mk("Witchspire (PC)"), Some(false));
    assert!(!v_ws.is_valid_steam_game);
    assert_eq!(v_ws.reason, "different_game_title");

    let v_terr = evaluate_offer_deterministic(
        "Terraria",
        &mk("Terrain of Magical Expertise (PC)"),
        Some(false),
    );
    assert!(!v_terr.is_valid_steam_game);

    let v_hades = evaluate_offer_deterministic("Hades", &mk("Shades (PC)"), Some(false));
    assert!(!v_hades.is_valid_steam_game);
    assert_eq!(v_hades.reason, "different_game_title");

    // Exact single-word match still passes
    let v_ok =
        evaluate_offer_deterministic("Witchfire", &mk("Witchfire Steam Gift RU/CIS"), Some(false));
    assert!(v_ok.is_valid_steam_game);

    // Multi-word short-token alignment rejects 1-char different short words (God != Gold)
    let v_gow =
        evaluate_offer_deterministic("God of War", &mk("Gold of War Steam Key"), Some(false));
    assert!(!v_gow.is_valid_steam_game);
}

#[test]
fn test_audit_regressions_emoji_sequels_subtitles_region_locks_and_html_href() {
    let mk = |source: &str, title: &str, desc: &str, url: &str| Offer {
        offer_id: format!("{source}:reg"),
        source: source.into(),
        title: title.into(),
        description: desc.into(),
        price_rub: Some(499.0),
        url: url.into(),
        ..Default::default()
    };

    // 1. Emoji-glued sequel digit ("2✅STEAM")
    let v_rdr = evaluate_offer_deterministic(
        "Red Dead Redemption",
        &mk(
            "plati",
            "Red Dead Redemption 2✅STEAM GIFT AUTO✅RU+МИР",
            "Steam gift",
            "https://plati.market/itm/3907107",
        ),
        Some(false),
    );
    assert!(!v_rdr.is_valid_steam_game);
    assert_eq!(v_rdr.reason, "prefilter:sequel_or_spinoff");

    // 2. Strict token coverage on STAR WARS Jedi: Survivor and Section 13
    for title in [
        "Star Wars Jedi Knight : Mysteries of the Sith",
        "Star Wars: Episode I: Jedi Power Battle",
    ] {
        let v = evaluate_offer_deterministic(
            "STAR WARS Jedi: Survivor™",
            &mk("zaka_zaka", title, "Steam Windows", "https://example.com/1"),
            Some(false),
        );
        assert!(!v.is_valid_steam_game, "expected reject for {title}");
    }
    let v_s13 = evaluate_offer_deterministic(
        "Section 13",
        &mk(
            "zaka_zaka",
            "XIII",
            "Steam",
            "https://zaka-zaka.com/game/xiii",
        ),
        Some(false),
    );
    assert!(!v_s13.is_valid_steam_game);

    // 3. Guild Wars 2 - 3 Rewards Twitch Drop rejected for Guild Wars 3
    let v_gw = evaluate_offer_deterministic(
        "Guild Wars 3™",
        &mk(
            "plati",
            "Guild Wars 2 - 3 Rewards Ghoul Backpack Twitch Drop",
            "Steam",
            "https://plati.market/itm/6271208",
        ),
        Some(false),
    );
    assert!(!v_gw.is_valid_steam_game);

    // 4. 1-word query collisions vs valid editions/regions
    let v_bw = evaluate_offer_deterministic(
        "BLACKWOOD",
        &mk(
            "iwillplay",
            "The Blackwood Legacy",
            "Steam",
            "https://iwillplay.ru/game/the-blackwood-legacy",
        ),
        Some(false),
    );
    assert!(!v_bw.is_valid_steam_game);
    assert_eq!(v_bw.reason, "prefilter:different_game_title");

    assert!(
        evaluate_offer_deterministic(
            "Returnal",
            &mk(
                "plati",
                "Returnal Deluxe Edition Steam Gift RU",
                "Steam",
                "https://plati.market/itm/1"
            ),
            Some(false),
        )
        .is_valid_steam_game
    );
    assert!(
        evaluate_offer_deterministic(
            "EXODUS",
            &mk(
                "plati",
                "EXODUS Select Edition UA KZ SNG TR AR Steam Auto",
                "Steam",
                "https://plati.market/itm/2"
            ),
            Some(false),
        )
        .is_valid_steam_game
    );

    // 5. Unrequested subtitles (enhanced query & 1-word explicit separator)
    let v_cd = evaluate_offer_deterministic(
        "Crimson Desert Enhanced",
        &mk(
            "iwillplay",
            "Crimson Desert Enhanced: Charting the Unknown",
            "Steam",
            "https://iwillplay.ru/game/crimson-desert-enhanced-charting-the-unknown",
        ),
        Some(false),
    );
    assert!(!v_cd.is_valid_steam_game);
    assert_eq!(v_cd.reason, "unrequested_subtitle_or_dlc");

    for (q, t) in [
        ("Willow Guard", "Willow Guard: Frostreign"),
        (
            "Heroes of Science and Fiction",
            "Heroes of Science and Fiction - Beastmasters",
        ),
    ] {
        let v = evaluate_offer_deterministic(
            q,
            &mk("plati", t, "Steam Gift RU", "https://plati.market/itm/3"),
            Some(false),
        );
        assert!(!v.is_valid_steam_game, "expected reject for {q} -> {t}");
        assert_eq!(v.reason, "unrequested_subtitle_or_dlc");
    }

    // 6. Steam Guard account bots & Closed Beta Test
    let v_sg = evaluate_offer_deterministic(
        "Vampire Crawlers",
        &mk(
            "plati",
            "Vampire Crawlers • Автовыдача Steam Guard",
            "Выдаётся логин и пароль",
            "https://plati.market/itm/5840877",
        ),
        Some(false),
    );
    assert!(!v_sg.is_valid_steam_game);
    assert_eq!(v_sg.reason, "prefilter:account_rental_or_service");

    let v_beta = evaluate_offer_deterministic(
        "The Legend of California",
        &mk(
            "plati",
            "The Legend of California Closed Beta Test Steam Key",
            "Global",
            "https://plati.market/itm/6399467",
        ),
        Some(false),
    );
    assert!(!v_beta.is_valid_steam_game);
    assert_eq!(v_beta.reason, "prefilter:beta_or_twitch_drop");

    // 7. ONLY EUROPA / EU ONLY must be OTHER, not GLOBAL
    let v_eu = evaluate_offer_deterministic(
        "Deck of Souls",
        &mk(
            "plati",
            "Deck of Souls Steam Key ONLY EUROPA",
            "Activation EU only",
            "https://plati.market/itm/deck-of-souls-steam-key-only-europa/5709966",
        ),
        Some(false),
    );
    assert!(v_eu.is_valid_steam_game);
    assert_eq!(v_eu.region_tag, "OTHER");

    // 8. Cross-script reject & unenriched Plati offer go to LLM in hybrid_all
    let ru_q = "Песнь Копья";
    let en_offer = mk(
        "plati",
        "Spear Song Steam Key",
        "Steam Key RU",
        "https://plati.market/itm/5126986",
    );
    let en_det = evaluate_offer_deterministic(ru_q, &en_offer, Some(false));
    assert!(!en_det.is_valid_steam_game);
    assert!(needs_llm_review(ru_q, &en_offer, &en_det, Some(329.0)));

    let unenriched_plati = mk(
        "plati",
        "Witchfire Steam Gift RU",
        "",
        "https://plati.market/itm/9",
    );
    let up_det = evaluate_offer_deterministic("Witchfire", &unenriched_plati, Some(false));
    assert!(needs_llm_review(
        "Witchfire",
        &unenriched_plati,
        &up_det,
        Some(1189.0)
    ));

    // 9. parse_custom_html falls back when link_selector misses and skips cards with empty href
    let html = r#"
    <html><body>
      <div class="card">
        <a class="title-link" href="/game/ok-1">Valid Game</a>
        <div class="price">500 ₽</div>
      </div>
      <div class="card">
        <span class="title-link">No Link Game</span>
        <div class="price">400 ₽</div>
      </div>
    </body></html>"#;
    let store = StoreConfig {
        id: "test_shop".into(),
        name: "TestShop".into(),
        kind: "custom_html".into(),
        limit: 8,
        card_selector: "div.card".into(),
        title_selector: ".title-link".into(),
        price_selector: ".price".into(),
        link_selector: "a.missing-selector".into(),
        ..Default::default()
    };
    let fx = FxConverter::new();
    let rates = fallback_rates();
    let parsed = parse_custom_html(
        html,
        "https://shop.example/search?q=Valid",
        "Valid Game",
        &store,
        &fx,
        &rates,
    );
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].url, "https://shop.example/game/ok-1");

    // 10. Cyrillic query on Latin-only store (gamesplanet_eu) skips LLM review
    let gp_offer = mk(
        "gamesplanet_eu",
        "Europa Universalis IV",
        "Steam Key EU",
        "https://de.gamesplanet.com/game/europa-universalis-iv-steam-key--1357-1",
    );
    let gp_det = evaluate_offer_deterministic("Ведьмак 4", &gp_offer, Some(false));
    assert!(!gp_det.is_valid_steam_game);
    assert!(!needs_llm_review("Ведьмак 4", &gp_offer, &gp_det, None));

    // 11. Russian storefront delivery/instant noise words stripped so valid offers keep high match
    let tr49 = mk(
        "plati",
        "TR-49 Steam | GLOBAL | Моментальная выдача | Бонус за отзыв",
        "Steam Key GLOBAL",
        "https://plati.market/itm/111",
    );
    let tr49_det = evaluate_offer_deterministic("TR-49", &tr49, Some(false));
    assert!(tr49_det.is_valid_steam_game);

    // 12. 1-word Cyrillic -> multi-word subtitled Latin rejected; simple translations still go to LLM
    let zarya = mk(
        "igrovoy_rt",
        "Zarya-1: Mystery on the Moon",
        "Steam Key",
        "https://igrovoy.rt.ru/catalog/games/111061/card-zarya-1-mystery-on-the-moon-steam",
    );
    let zarya_det = evaluate_offer_deterministic("Заря", &zarya, Some(false));
    assert!(!zarya_det.is_valid_steam_game);
    assert!(!needs_llm_review("Заря", &zarya, &zarya_det, None));

    let dimraeth = mk(
        "iwillplay",
        "Dimraeth",
        "Steam Key",
        "https://iwillplay.ru/game/dimraeth",
    );
    let dim_det = evaluate_offer_deterministic("Димрейт", &dimraeth, Some(false));
    assert!(!dim_det.is_valid_steam_game);
    assert!(needs_llm_review(
        "Димрейт",
        &dimraeth,
        &dim_det,
        Some(739.0)
    ));

    // 13. Official English Steam title matching catches cross-script lookalikes & allows umlaut folding
    let choc = mk(
        "zaka_zaka",
        "Chocolate Factory Simulator",
        "Steam Windows",
        "https://zaka-zaka.com/game/chocolate-factory-simulator",
    );
    assert!(
        !evaluate_offer_deterministic("Kaizen: A Factory Story", &choc, Some(false))
            .is_valid_steam_game
    );
    let gow_r = mk(
        "igrovoy_rt",
        "God of War Ragnarok",
        "Steam Key",
        "https://igrovoy.rt.ru/catalog/games/103552/card-god-of-war-ragnarok-steam",
    );
    assert!(
        evaluate_offer_deterministic("God of War Ragnarök", &gow_r, Some(false))
            .is_valid_steam_game
    );

    // 14. igrovoy.rt.ru Next.js RSC payload extraction (launcher vs Steam vs CIS_NO_RU)
    let rsc_inner = r#"1:{"catalog":{"products":[{"mcardId":100586,"markers":{"is_launcher":true},"system_activations":[],"regions":[]},{"mcardId":100720,"markers":{"is_launcher":false},"system_activations":[{"name":"Steam"}],"regions":[{"name":"Россия","ref_id":"ru"},{"name":"СНГ","ref_id":"sng"}]},{"mcardId":104085,"markers":{"is_launcher":false},"system_activations":[{"name":"Steam"}],"regions":[{"name":"Азербайджан","ref_id":"az"},{"name":"Казахстан","ref_id":"kz"},{"name":"Украина","ref_id":"ua"}]},{"mcardId":110861,"markers":{"is_launcher":false},"system_activations":[{"name":"Steam"}],"regions":[{"name":"СНГ","ref_id":"sng"}]}]}}"#;
    let rsc_literal = serde_json::to_string(rsc_inner).unwrap();
    let html_rsc = format!(r#"<script>self.__next_f.push([1,{rsc_literal}])</script>"#);
    let parsed_rsc = parse_igrovoy_rt_rsc_products(&html_rsc);

    let (p_likho, r_likho) = parsed_rsc.get("100586").unwrap();
    assert_eq!(p_likho.as_deref(), Some("Лаунчер Ростелеком"));
    assert!(r_likho.is_none());
    let likho_offer = mk(
        "igrovoy_rt",
        "Лихо одноглазое",
        "Ростелеком Игры. Платформа (по карточке): Лаунчер Ростелеком.",
        "https://igrovoy.rt.ru/catalog/games/100586/likho",
    );
    let likho_det = evaluate_offer_deterministic("As One We Survive", &likho_offer, Some(false));
    assert!(!likho_det.is_valid_steam_game);
    assert!(likho_det.reason.starts_with("wrong_platform:"));
    assert!(!needs_llm_review(
        "As One We Survive",
        &likho_offer,
        &likho_det,
        None
    ));

    let struny_offer = mk(
        "igrovoy_rt",
        "Струны судьбы XI: Волшебный сон",
        "Ростелеком Игры. Платформа (по карточке): Лаунчер Ростелеком.",
        "https://igrovoy.rt.ru/catalog/games/100766/stringsoffatemagicdream",
    );
    let struny_det = evaluate_offer_deterministic(
        "Струны судьбы XI: Волшебный сон",
        &struny_offer,
        Some(false),
    );
    assert!(!struny_det.is_valid_steam_game);
    assert!(struny_det.reason.starts_with("wrong_platform:"));
    assert!(!needs_llm_review(
        "Струны судьбы XI: Волшебный сон",
        &struny_offer,
        &struny_det,
        None
    ));

    let (p_ash, r_ash) = parsed_rsc.get("100720").unwrap();
    assert_eq!(p_ash.as_deref(), Some("Steam"));
    assert_eq!(
        r_ash.as_deref(),
        Some("Регион активации: Россия и СНГ (RU+CIS).")
    );
    let ash_offer = mk(
        "igrovoy_rt",
        "Of Ash and Steel",
        "Ростелеком Игры. Платформа (по карточке): Steam. Регион активации: Россия и СНГ (RU+CIS).",
        "https://igrovoy.rt.ru/catalog/games/100720/ofashandsteel",
    );
    let ash_det = evaluate_offer_deterministic("Of Ash and Steel", &ash_offer, Some(false));
    assert!(ash_det.is_valid_steam_game);
    assert_eq!(ash_det.region_tag, "RU_CIS");

    let (p_ctrl, r_ctrl) = parsed_rsc.get("104085").unwrap();
    assert_eq!(p_ctrl.as_deref(), Some("Steam"));
    assert_eq!(
        r_ctrl.as_deref(),
        Some("Регион активации: СНГ кроме РФ (без РФ).")
    );
    let ctrl_offer = mk(
        "igrovoy_rt",
        "Control Resonant",
        "Ростелеком Игры. Платформа (по карточке): Steam. Регион активации: СНГ кроме РФ (без РФ).",
        "https://igrovoy.rt.ru/catalog/games/104085/card-control-resonant-steam",
    );
    let ctrl_det = evaluate_offer_deterministic("CONTROL Resonant", &ctrl_offer, Some(false));
    assert!(ctrl_det.is_valid_steam_game);
    assert_eq!(ctrl_det.region_tag, "CIS_NO_RU");
    let acc_ru = SteamAccount {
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
    };
    let acc_kz = SteamAccount {
        id: Some(2),
        name: "KZ".into(),
        region: "KZ".into(),
        currency: "KZT".into(),
        ..acc_ru.clone()
    };
    assert!(!is_offer_compatible_with_account(
        &acc_ru,
        &ctrl_det,
        false,
        Some(&ctrl_offer)
    ));
    assert!(is_offer_compatible_with_account(
        &acc_kz,
        &ctrl_det,
        false,
        Some(&ctrl_offer)
    ));

    let (_, r_exp) = parsed_rsc.get("110861").unwrap();
    assert_eq!(
        r_exp.as_deref(),
        Some("Регион активации: СНГ кроме РФ (без РФ).")
    );

    assert!(
        non_steam_body_line_re().is_match("Ростелеком Игры. Платформа (по карточке): Xbox Live.")
    );
    assert!(non_steam_body_line_re()
        .is_match("Ростелеком Игры. Платформа (по карточке): Лаунчер Ростелеком."));

    // 15. Multi-word prefix and interleaved-word title wrappers (Stone of Adventure / This Bed We Made)
    let sacred = mk(
        "plati",
        "The Sacred Stone A Story Adventure STEAM KEY GLOBAL +🎁",
        "Steam Key GLOBAL",
        "https://plati.market/itm/1",
    );
    assert_eq!(
        hard_prefilter_offer("Stone of Adventure", &sacred)
            .unwrap()
            .reason,
        "prefilter:different_game_title"
    );
    let interleaved = mk(
        "plati",
        "Stone A Story Adventure Steam Key GLOBAL",
        "Steam Key GLOBAL",
        "https://plati.market/itm/2",
    );
    assert_eq!(
        hard_prefilter_offer("Stone of Adventure", &interleaved)
            .unwrap()
            .reason,
        "prefilter:different_game_title"
    );
    let spinoff = mk(
        "plati",
        "Lost & Found: A This Bed We Made Story✅STEAM GIFT AUTO✅RU+МИР",
        "Steam Gift",
        "https://plati.market/itm/3",
    );
    assert_eq!(
        hard_prefilter_offer("This Bed We Made", &spinoff)
            .unwrap()
            .reason,
        "prefilter:different_game_title"
    );
    let fear = mk(
        "plati",
        "Ru+СНГ \"Fear and Hunger - Full Version\" Steam Gift",
        "Steam Gift RU",
        "https://plati.market/itm/4",
    );
    assert!(evaluate_offer_deterministic("Fear & Hunger", &fear, Some(false)).is_valid_steam_game);
    let se2 = mk(
        "iwillplay",
        "Space Engineers 2 Pioneer Edition",
        "Steam Key RU",
        "https://iwillplay.ru/game/space-engineers-2",
    );
    assert!(
        evaluate_offer_deterministic("Space Engineers 2", &se2, Some(false)).is_valid_steam_game
    );
}

#[test]
fn test_ultrareview_wave1_and_wave2_regressions() {
    use steam_deal_hunter::collectors::custom_store::{parse_custom_html, parse_custom_json};
    use steam_deal_hunter::collectors::plati::apply_digiseller_region_options_for_region;
    use steam_deal_hunter::fx::FxConverter;
    use steam_deal_hunter::models::StoreConfig;
    use steam_deal_hunter::security::validate_public_http_url_syntax;

    // R1-1: Trailing dot in hostname must be normalized out so reqwest DNS pinning key matches
    let norm = validate_public_http_url_syntax("https://example.com./search?q=1").unwrap();
    assert_eq!(norm, "https://example.com/search?q=1");

    // R2-1: Digit '1' before "кроме РФ" / "не для РФ" must NOT invert CIS_NO_RU into RU_CIS
    let excl_1 = Offer {
        offer_id: "u1".into(),
        query: "Hades".into(),
        source: "plati".into(),
        title: "Hades 1 Steam Gift (кроме РФ)".into(),
        description: "Доставка 1-5 мин. 100% гарантия. Игра НЕ для РФ!".into(),
        price_rub: Some(500.0),
        url: "https://plati.market/itm/1".into(),
        ..Default::default()
    };
    let v_excl = evaluate_offer_deterministic("Hades", &excl_1, Some(false));
    assert_eq!(v_excl.region_tag, "CIS_NO_RU");

    // Legitimate numbered option list "1. Россия" still overrides exclusion
    let opt_ru = Offer {
        offer_id: "u2".into(),
        query: "Hades".into(),
        source: "plati".into(),
        title: "Hades Steam Gift".into(),
        description: "Варианты: 1. Россия (РФ); 2. СНГ (кроме РФ)".into(),
        price_rub: Some(700.0),
        url: "https://plati.market/itm/2".into(),
        ..Default::default()
    };
    let v_opt = evaluate_offer_deterministic("Hades", &opt_ru, Some(false));
    assert_ne!(v_opt.region_tag, "CIS_NO_RU");

    // R2-2: ".ru" domain and "/ru/" URL slug must NOT trigger RU_CIS or suppress OTHER (EU ONLY)
    let eu_on_ru_path = Offer {
        offer_id: "u3".into(),
        query: "Elden Ring".into(),
        source: "custom".into(),
        title: "Elden Ring Steam Key (EU ONLY)".into(),
        description: "Activation Europe only. Site: shop.ru".into(),
        price_rub: Some(2500.0),
        url: "https://shop.example/ru/games/elden-ring-eu-only".into(),
        raw_meta: HashMap::from([("slug".into(), json!("ru/games/elden-ring-eu-only"))]),
        ..Default::default()
    };
    let v_eu = evaluate_offer_deterministic("Elden Ring", &eu_on_ru_path, Some(false));
    assert_eq!(v_eu.region_tag, "OTHER");

    let iwp_neutral = Offer {
        offer_id: "u4".into(),
        query: "Terraria".into(),
        source: "iwillplay".into(),
        title: "Terraria".into(),
        description: "Агрегатор цен iwillplay.ru (Steam). От 350 ₽.".into(),
        price_rub: Some(350.0),
        url: "https://iwillplay.ru/game/terraria".into(),
        ..Default::default()
    };
    let v_iwp = evaluate_offer_deterministic("Terraria", &iwp_neutral, Some(false));
    assert_eq!(v_iwp.region_tag, "GLOBAL");

    // R2-3: Digiseller "Выберите вариант" with edition names must NOT mark digiseller_has_ru_option=false
    let mut plati_ed = Offer {
        offer_id: "u5".into(),
        query: "Returnal".into(),
        source: "plati".into(),
        title: "Returnal Steam Gift RU".into(),
        price_rub: Some(2000.0),
        ..Default::default()
    };
    let prod_json = json!({
        "is_available": 1,
        "options": [
            {"label": "Выберите регион", "variants": [{"text": "Россия"}, {"text": "Казахстан"}]},
            {"label": "Выберите вариант", "variants": [{"text": "Standard"}, {"text": "Deluxe"}]}
        ]
    });
    assert!(apply_digiseller_region_options_for_region(
        &mut plati_ed,
        &prod_json,
        "RU"
    ));
    assert_eq!(
        plati_ed.raw_meta.get("digiseller_has_ru_option"),
        Some(&json!(true))
    );
    assert!(!plati_ed.description.contains("без РФ"));

    // R2-4: collapse_space_thousands must not merge distinct numbers like "1999 599 ₽" or "Cyberpunk 2077 999 ₽"
    assert_eq!(
        parse_price_and_currency("1 299 ₽", "RUB"),
        (Some(1299.0), "RUB".into())
    );
    let (p_old_new, _) = parse_price_and_currency("1999 599 ₽", "RUB");
    assert!(
        p_old_new.unwrap() < 10_000.0,
        "must not merge 1999 and 599 into 1999599: got {p_old_new:?}"
    );
    let (p_cp, _) = parse_price_and_currency("Cyberpunk 2077 999 ₽", "RUB");
    assert!(
        p_cp.unwrap() < 10_000.0,
        "must not merge 2077 and 999 into 2077999: got {p_cp:?}"
    );
    assert_eq!(
        parse_price_and_currency("50 BYN", "RUB"),
        (Some(50.0), "BYN".into())
    );

    // R2-5: Cross-script offer with Cyrillic marketplace suffix must trigger needs_llm_review
    let witcher_mixed = Offer {
        offer_id: "u6".into(),
        query: "Ведьмак 3: Дикая Охота".into(),
        source: "plati".into(),
        title: "The Witcher 3: Wild Hunt Steam Ключ РФ+СНГ".into(),
        description: "Steam key".into(),
        price_rub: Some(800.0),
        url: "https://plati.market/itm/6".into(),
        ..Default::default()
    };
    let v_w = evaluate_offer_deterministic("Ведьмак 3: Дикая Охота", &witcher_mixed, Some(false));
    assert!(needs_llm_review(
        "Ведьмак 3: Дикая Охота",
        &witcher_mixed,
        &v_w,
        Some(1200.0)
    ));

    // R2-10: distill_html_for_llm must skip invalid Tailwind classes like w-1/2 and bg-[#111]
    let tw_html = r#"<html><body><main>
        <div class="w-1/2 hover:shadow-lg bg-[#111] product-card"><a href="/g/1"><h3 class="text-[#fff] card-title">Terraria</h3><span class="p-2 card-price">350 ₽</span></a></div>
        <div class="w-1/2 hover:shadow-lg bg-[#111] product-card"><a href="/g/2"><h3 class="text-[#fff] card-title">Hades</h3><span class="p-2 card-price">790 ₽</span></a></div>
    </main></body></html>"#;
    let distilled = distill_html_for_llm(tw_html, "https://tw.example/search?q=Terraria");
    let card_sel = distilled.heuristic_config["card_selector"]
        .as_str()
        .unwrap_or("");
    assert!(
        !card_sel.contains('/') && !card_sel.contains(':') && !card_sel.contains('['),
        "invalid Tailwind selector emitted: {card_sel}"
    );
    assert!(scraper::Selector::parse(card_sel).is_ok());

    // R4-5 & R4-7: custom_json price_rur fallback uses RUB; auto-HTML parses prefix $ and грн/тг/BYN
    let fx = FxConverter::new();
    let rates = steam_deal_hunter::fx::fallback_rates();
    let json_store = StoreConfig {
        id: "j1".into(),
        name: "J1".into(),
        kind: "custom_json".into(),
        enabled: true,
        is_builtin: false,
        url_template: "https://shop.example/api?q={query}".into(),
        default_currency: "USD".into(),
        limit: 10,
        card_selector: String::new(),
        title_selector: String::new(),
        price_selector: String::new(),
        link_selector: String::new(),
        desc_selector: String::new(),
        items_path: "items".into(),
        title_field: "name".into(),
        price_field: "price_usd".into(),
        url_field: "url".into(),
        desc_field: String::new(),
        notes: String::new(),
    };
    let parsed_j = parse_custom_json(
        &json!({"items": [{"name": "Terraria", "price_rur": 400, "url": "https://shop.example/1"}]}),
        "https://shop.example/api",
        "Terraria",
        &json_store,
        &fx,
        &rates,
    );
    assert_eq!(parsed_j.len(), 1);
    assert_eq!(parsed_j[0].native_currency, "RUB");
    assert_eq!(parsed_j[0].price_rub, Some(400.0));

    let auto_store = StoreConfig {
        kind: "custom_html".into(),
        default_currency: "USD".into(),
        items_path: String::new(),
        title_field: String::new(),
        price_field: String::new(),
        url_field: String::new(),
        ..json_store
    };
    let auto_html = r#"<html><body>
        <article class="product-card"><a href="/g/1"><h3>Terraria US</h3><span>$19.99</span></a></article>
        <article class="product-card"><a href="/g/2"><h3>Terraria UA</h3><span>599 грн</span></a></article>
        <article class="product-card"><a href="/g/3"><h3>Terraria BY</h3><span>50 BYN</span></a></article>
    </body></html>"#;
    let parsed_h = parse_custom_html(
        auto_html,
        "https://shop.example/search",
        "Terraria",
        &auto_store,
        &fx,
        &rates,
    );
    assert_eq!(parsed_h.len(), 3);
}
