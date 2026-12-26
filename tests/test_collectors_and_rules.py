from __future__ import annotations

from deal_hunter.collectors.base import detect_antibot_challenge, parse_price_and_currency
from deal_hunter.collectors.custom_store import parse_custom_html, parse_custom_json
from deal_hunter.collectors.steam_store import _is_exact_steam_game
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.rules import (
    evaluate_offer_deterministic,
    hard_prefilter_offer,
    is_region_compatible,
    needs_llm_review,
)
from deal_hunter.models import Offer, StoreConfig


def test_antibot_detector():
    assert detect_antibot_challenge(401, '<script src="/__qrator/qauth.js"></script>') is not None
    assert detect_antibot_challenge(200, '<div class="cf-turnstile"></div>') is not None
    assert detect_antibot_challenge(200, "<html><body>Normal shop page with Terraria 199 RUB</body></html>") is None


def test_price_and_currency_parser():
    assert parse_price_and_currency("1 299 ₽") == (1299.0, "RUB")
    assert parse_price_and_currency("5 399 ₸") == (5399.0, "KZT")
    assert parse_price_and_currency("$9.99") == (9.99, "USD")
    assert parse_price_and_currency("225 грн") == (225.0, "UAH")


def test_custom_html_and_steampay_css_parser():
    html = """
    <div class="catalog">
      <a href="/game/terraria" class="catalog-item">
        <div class="catalog-item__name">Terraria</div>
        <div class="catalog-item__info"><img alt="STEAM" src="/icons/steam.svg"></div>
        <div class="catalog-item__price">299 ₽</div>
      </a>
    </div>
    """
    store = StoreConfig(
        id="steampay",
        name="Steampay",
        kind="custom_html",
        url_template="https://steampay.com/search?q={query}",
        card_selector="a.catalog-item",
        title_selector=".catalog-item__name",
        price_selector=".catalog-item__price",
        desc_selector=".catalog-item__info",
    )
    fx = FxConverter()
    offers = parse_custom_html(html, "https://steampay.com/search?q=Terraria", "Terraria", store, fx, {"RUB": 1.0})
    assert len(offers) == 1
    assert offers[0].title == "Terraria"
    assert offers[0].price_rub == 299.0
    assert offers[0].url == "https://steampay.com/game/terraria"


def test_custom_json_parser_converts_currency():
    data = {
        "data": {
            "products": [
                {"id": 42, "name": "Elden Ring Steam Key KZ", "price": 15000, "currency": "KZT", "url": "https://shop.test/42"}
            ]
        }
    }
    store = StoreConfig(
        id="kz_shop",
        name="KZ Shop",
        kind="custom_json",
        url_template="https://shop.test/api?q={query}",
        default_currency="KZT",
        items_path="data.products",
        title_field="name",
        price_field="price",
        url_field="url",
    )
    fx = FxConverter()
    offers = parse_custom_json(data, "https://shop.test", "Elden Ring", store, fx, {"RUB": 1.0, "KZT": 0.18})
    assert len(offers) == 1
    assert offers[0].native_currency == "KZT"
    assert offers[0].price_rub == 2700.0


def test_prefilter_and_region_compatibility():
    o_xbox = Offer(offer_id="p1", query="Cyberpunk 2077", source="plati", title="Cyberpunk 2077 XBOX KEY", price_rub=2000, url="https://x")
    o_kcd2 = Offer(offer_id="p2", query="Kingdom Come: Deliverance", source="plati", title="Kingdom Come: Deliverance II Steam Key", price_rub=1200, url="https://x")
    o_cis = Offer(offer_id="p3", query="Helldivers 2", source="plati", title="Helldivers 2 Steam Key СНГ без РФ", price_rub=1499, url="https://x")
    o_ru_only = Offer(offer_id="p4", query="Stardew Valley", source="plati", title="Stardew Valley (Steam Gift Россия)", description="Не отправляем в страны СНГ, кроме России!", price_rub=225, url="https://x")

    assert hard_prefilter_offer("Cyberpunk 2077", o_xbox) is not None
    assert hard_prefilter_offer("Kingdom Come: Deliverance", o_kcd2) is not None
    v_cis = evaluate_offer_deterministic("Helldivers 2", o_cis)
    assert v_cis.region_tag == "CIS_NO_RU"
    assert is_region_compatible("RU", v_cis.region_tag) is False
    assert is_region_compatible("KZ", v_cis.region_tag) is True
    v_ru = evaluate_offer_deterministic("Stardew Valley", o_ru_only)
    assert v_ru.region_tag == "RU_ONLY"
    assert is_region_compatible("RU", v_ru.region_tag) is True


def test_compound_plural_accounts_and_dlc_tier():
    # Compound-word plural mismatches
    for q, t in [
        ("Star Field", "Starfields Steam Key"),
        ("Starfield", "Star Fields Steam Key"),
        ("Starfields", "Star Field Steam Key"),
    ]:
        res = hard_prefilter_offer(q, Offer(offer_id="p:sf", query=q, source="plati", title=t, price_rub=99, url="https://x"))
        assert res is not None and res.reason == "prefilter:plural_mismatch"

    # Account seller leaks rejected
    for acc_title in [
        "Outcast - A New Beginning | STEAM АККАУНТ",
        "Outcast - A New Beginning Личный аккаунт",
        "Outcast - A New Beginning Офлайн-активация",
        "Outcast - A New Beginning Семейный доступ",
    ]:
        res = hard_prefilter_offer(
            "Outcast - A New Beginning",
            Offer(offer_id="p:acc", query="Outcast - A New Beginning", source="plati", title=acc_title, price_rub=99, url="https://x"),
        )
        assert res is not None and res.reason == "prefilter:account_rental_or_service"

    # Valid gift "на ваш аккаунт" allowed
    assert (
        hard_prefilter_offer(
            "Outcast - A New Beginning",
            Offer(
                offer_id="p:gift",
                query="Outcast - A New Beginning",
                source="plati",
                title="Outcast - A New Beginning Гифт на ваш аккаунт РФ",
                price_rub=1200,
                url="https://x",
            ),
        )
        is None
    )

    # Words ending in "rent" allowed
    assert hard_prefilter_offer("Different", Offer(offer_id="p:d", query="Different", source="plati", title="Different Steam Key", price_rub=400, url="https://x")) is None
    assert hard_prefilter_offer("Torrent", Offer(offer_id="p:t", query="Torrent", source="plati", title="Torrent Steam Key", price_rub=400, url="https://x")) is None

    # Bonus footer stripped so key stays "key"
    kv = evaluate_offer_deterministic(
        "Returnal",
        Offer(
            offer_id="p:ret",
            query="Returnal",
            source="plati",
            title="Returnal Steam Ключ РФ",
            description="Официальный ключ. Подарок за отзыв!",
            price_rub=1499,
            url="https://x",
        ),
    )
    assert kv.delivery_type == "key"

    # Deluxe Edition - Season Pass rejected as standalone DLC (must hit DLC filter, not 1-word wrapper guard)
    sp = evaluate_offer_deterministic(
        "Outcast A New Beginning",
        Offer(
            offer_id="p:sp",
            query="Outcast A New Beginning",
            source="plati",
            title="Outcast - A New Beginning Deluxe Edition - Season Pass Steam Key",
            price_rub=300,
            url="https://x",
        ),
        allow_dlc=False,
    )
    assert sp.is_valid_steam_game is False
    assert sp.edition_tier == "dlc"
    assert sp.reason == "standalone_dlc"

    # Official Steam store match must reject plural/compound mismatches like Star Fields
    assert _is_exact_steam_game("Starfield", "Star Fields", "game") is False
    assert _is_exact_steam_game("Star Field", "Star Fields", "game") is False
    assert _is_exact_steam_game("Starfield", "Starfield", "game") is True

    # Account bundle titles ("+ ИГРЫ Steam") and shared-account body instructions rejected
    v_bundle_acc = hard_prefilter_offer(
        "Vampire Syndicate: Gangs of MoonFall",
        Offer(
            offer_id="p:vs",
            query="Vampire Syndicate: Gangs of MoonFall",
            source="plati",
            title="💎Vampire Syndicate: Gangs of MoonFall + ИГРЫ Steam ✔️",
            price_rub=166.16,
            url="https://x",
        ),
    )
    assert v_bundle_acc is not None and v_bundle_acc.reason == "prefilter:account_rental_or_service"

    v_body_acc = evaluate_offer_deterministic(
        "Vampire Syndicate: Gangs of MoonFall",
        Offer(
            offer_id="p:vsb",
            query="Vampire Syndicate: Gangs of MoonFall",
            source="plati",
            title="Vampire Syndicate: Gangs of MoonFall Steam",
            description="Login:Password от общего аккаунта steam с игрой. Доступ к аккаунту остается навсегда.",
            price_rub=166.16,
            url="https://x",
        ),
        allow_dlc=False,
    )
    assert v_body_acc.is_valid_steam_game is False
    assert v_body_acc.reason == "body_account_or_region_swap"

    # Exact-name DLC match allowed in Steam Store lookup; partial base->DLC match rejected
    assert _is_exact_steam_game("Hotel Tales - Thunderbound Vixens", "Hotel Tales - Thunderbound Vixens", "dlc") is True
    assert _is_exact_steam_game("Hotel Tales", "Hotel Tales - Thunderbound Vixens", "dlc") is False


def test_needs_llm_review_gray_zone():
    # Clean green-zone accept -> skips LLM
    green = Offer(offer_id="p:1", query="Returnal", source="plati", title="Returnal Steam Gift RU", description="Автодоставка.", price_rub=1500, url="https://x")
    vg = evaluate_offer_deterministic("Returnal", green, allow_dlc=False)
    assert needs_llm_review("Returnal", green, vg, baseline_rub=2000.0) is False

    # Suspiciously cheap (<= -65%) -> goes to LLM
    cheap = Offer(offer_id="p:2", query="Returnal", source="plati", title="Returnal Steam Gift RU", description="Автодоставка.", price_rub=200, url="https://x")
    vc = evaluate_offer_deterministic("Returnal", cheap, allow_dlc=False)
    assert needs_llm_review("Returnal", cheap, vc, baseline_rub=2000.0) is True

    # Silent default GLOBAL -> goes to LLM
    silent = Offer(offer_id="p:3", query="Returnal", source="plati", title="Returnal Steam Key", description="Быстрая доставка", price_rub=1500, url="https://x")
    vs = evaluate_offer_deterministic("Returnal", silent, allow_dlc=False)
    assert vs.region_tag == "GLOBAL"
    assert needs_llm_review("Returnal", silent, vs, baseline_rub=2000.0) is True

    # Long description -> goes to LLM
    long_d = Offer(offer_id="p:4", query="Returnal", source="plati", title="Returnal Steam Gift RU", description="a" * 250, price_rub=1500, url="https://x")
    vl = evaluate_offer_deterministic("Returnal", long_d, allow_dlc=False)
    assert needs_llm_review("Returnal", long_d, vl, baseline_rub=2000.0) is True

    # Clear deterministic reject -> skips LLM
    ost = Offer(offer_id="p:5", query="Returnal", source="plati", title="Returnal - Soundtrack OST Steam Key", price_rub=200, url="https://x")
    vo = evaluate_offer_deterministic("Returnal", ost, allow_dlc=False)
    assert vo.is_valid_steam_game is False
    assert needs_llm_review("Returnal", ost, vo, baseline_rub=2000.0) is False


def test_universal_dlc_pack_and_unrequested_subtitle():
    for pack_title in [
        "The Mound: Omen of Cthulhu- Lost Explorers'' Swords Pack",
        "The Mound: Omen of Cthulhu - Characters & Items Pack",
    ]:
        v = evaluate_offer_deterministic(
            "The Mound: Omen of Cthulhu",
            Offer(offer_id="p:pk", query="The Mound: Omen of Cthulhu", source="plati", title=pack_title, price_rub=144.0, url="https://x"),
            allow_dlc=False,
        )
        assert v.is_valid_steam_game is False
        assert v.edition_tier == "dlc"
        assert v.reason == "standalone_dlc_pack"

    gr = evaluate_offer_deterministic(
        "Gunfire Reborn",
        Offer(offer_id="p:gr", query="Gunfire Reborn", source="plati", title="Gunfire Reborn - Visitors of Spirit Realm", price_rub=199.0, url="https://x"),
        allow_dlc=False,
    )
    assert gr.is_valid_steam_game is False
    assert gr.edition_tier == "dlc"
    assert gr.reason == "unrequested_subtitle_or_dlc"

    # Emoji and variation-selector prefixes must not bypass unrequested subtitle detection
    achilles = evaluate_offer_deterministic(
        "Achilles: Survivor",
        Offer(
            offer_id="p:ach",
            query="Achilles: Survivor",
            source="plati",
            title="🚀 Achilles: Survivor - The Cursed Necromancer 🤖 Steam Gift",
            price_rub=92.0,
            url="https://x",
        ),
        allow_dlc=False,
    )
    assert achilles.is_valid_steam_game is False
    assert achilles.edition_tier == "dlc"
    assert achilles.reason == "unrequested_subtitle_or_dlc"

    mafia = evaluate_offer_deterministic(
        "Mafia: The Old Country",
        Offer(
            offer_id="p:maf",
            query="Mafia: The Old Country",
            source="plati",
            title="\ufe0fMafia: The Old Country - Man of Honor STEAM GIFT",
            price_rub=893.01,
            url="https://x",
        ),
        allow_dlc=False,
    )
    assert mafia.is_valid_steam_game is False
    assert mafia.edition_tier == "dlc"
    assert mafia.reason == "unrequested_subtitle_or_dlc"

    # Positive guards
    deluxe = evaluate_offer_deterministic(
        "The Mound: Omen of Cthulhu",
        Offer(offer_id="p:dx", query="The Mound: Omen of Cthulhu", source="plati", title="The Mound: Omen of Cthulhu - Deluxe Edition", price_rub=858.0, url="https://x"),
        allow_dlc=False,
    )
    assert deluxe.is_valid_steam_game is True
    assert deluxe.edition_tier == "expanded"

    base = evaluate_offer_deterministic(
        "The Mound: Omen of Cthulhu",
        Offer(offer_id="p:b", query="The Mound: Omen of Cthulhu", source="plati", title="The Mound: Omen of Cthulhu STEAM GIFT АВТОДОСТАВКА", price_rub=1081.0, url="https://x"),
        allow_dlc=False,
    )
    assert base.is_valid_steam_game is True
    assert base.edition_tier == "standard"

    outcast = evaluate_offer_deterministic(
        "outcast a new",
        Offer(offer_id="p:oc", query="outcast a new", source="plati", title="Outcast - A New Beginning Steam Gift RU", price_rub=350.0, url="https://x"),
        allow_dlc=False,
    )
    assert outcast.is_valid_steam_game is True

    four_pack = evaluate_offer_deterministic(
        "Terraria",
        Offer(offer_id="p:4p", query="Terraria", source="plati", title="Terraria 4-Pack Steam Gift", price_rub=999.0, url="https://x"),
        allow_dlc=False,
    )
    assert four_pack.is_valid_steam_game is True
    assert four_pack.edition_tier == "expanded"


def test_plati_disguised_shared_account_rejected_after_digiseller_enrichment():
    from deal_hunter.collectors.builtins import _apply_digiseller_region_options

    offer = Offer(
        offer_id="plati:4070767",
        query="Hellboy Web of Wyrd",
        source="plati",
        title="⭐️ Hellboy Web of Wyrd [Steam/Global][CashBack]",
        price_rub=112.02,
        url="https://plati.market/itm/hellboy-web-of-wyrd-steam-global-cashback/4070767",
    )
    product = {
        "is_available": 1,
        "info": "✅It is a SHARED STEAM account only used in offline mode!<br />✅Это ОБЩАЯ учетная запись STEAM, используемая только в автономном режиме!<br />✅Товар поставляется как аккаунт Steam.<br />✅Тип доставки (ID - Пароль)",
        "add_info": "- Поставляется как «Steam» аккаунт. Его информация не меняется.",
    }
    avail, _ = _apply_digiseller_region_options(offer, product)
    assert avail is True
    assert offer.description

    verdict = evaluate_offer_deterministic("Hellboy Web of Wyrd", offer, allow_dlc=False)
    assert verdict.is_valid_steam_game is False
    assert verdict.delivery_type == "account_offline"
    assert verdict.reason == "body_account_or_region_swap"

    for desc in (
        "It is a SHARED STEAM account for PC.",
        "Это ОБЩАЯ учетная запись STEAM.",
        "Товар поставляется как аккаунт Steam.",
        "Поставляется как «Steam» аккаунт.",
        "Тип доставки (ID - Пароль)",
    ):
        o = offer.model_copy(update={"description": desc})
        v = evaluate_offer_deterministic("Hellboy Web of Wyrd", o, allow_dlc=False)
        assert v.is_valid_steam_game is False, f"expected reject for desc: {desc}"
        assert v.delivery_type == "account_offline"

