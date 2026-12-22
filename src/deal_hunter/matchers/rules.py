from __future__ import annotations

import re

from rapidfuzz import fuzz

from deal_hunter.models import (
    DeliveryType,
    EditionTier,
    Offer,
    OfferVerdict,
    RegionTag,
    SteamAccount,
)

ROMAN_MAP = {"ii": "2", "iii": "3", "iv": "4", "v": "5", "vi": "6", "vii": "7", "viii": "8"}

BONUS_FOOTER_RE = re.compile(
    r"(?:бонус|подарок|gift\s*bonus|bonus)\s*[:!\-—]?\s*(?:случайн\w*|random|рандом\w*).*$",
    re.I | re.S,
)

NON_STEAM_TITLE_RE = re.compile(
    r"\b(?:gog(?:\.com)?|epic\s*games?|egs|rockstar(?:\s+social\s+club|\s+launcher)?|"
    r"ubisoft(?:\s+connect)?|uplay|ea\s*app|origin|battle\.?net|vk\s*play|"
    r"microsoft\s*store|xbox(?:\s+one|\s+series|\s+live)?|playstation|ps[345]|nintendo|switch|"
    r"app\s*store|appstore|iphone|ipad|ios)\b",
    re.I,
)

NON_STEAM_BODY_LINE_RE = re.compile(
    r"(?:платформа|platform|активация(?:\s+ключа)?(?:\s+на\s+сайте)?|launcher|лаунчер|сервис)"
    r"\s*[:\-—]?\s*(?:пк\s+|pc\s+)?(?:gog(?:\.com)?|epic\s*games?|rockstar|social\s*club|"
    r"ubisoft|uplay|ea\s*app|origin|battle\.?net|vk\s*play|microsoft\s*store|xbox|ps[45]|playstation|nintendo)",
    re.I,
)

STEAM_POSITIVE_RE = re.compile(r"\bsteam\b|\bстим\b", re.I)

HARD_ACCOUNT_TITLE_RE = re.compile(
    r"(?:офф?лайн\s*активаци|offline\s*activat|общий\s*аккаунт|shared\s*account|"
    r"steam\s*account|аккаунт\s*steam|аккаунт\s+с\s+игрой|готов\w*\s+аккаунт|"
    r"аренда|rental|rent\b|подписк\w*|смена\s+региона|region\s+change|"
    r"пополнени[ея]\s+баланс|top[\s-]?up|рандомн?\w*\s+ключ|случайн\w*\s+игр|"
    r"random\s+(?:key|game)|супер\s*кредиты|super\s*credits)",
    re.I,
)

ACCOUNT_BODY_RE = re.compile(
    r"(?:логин\s*[:и/]\s*пароль|общий\s+аккаунт|вход\s+в\s+офф?лайн|"
    r"офф?лайн\s+режим|передача\s+аккаунта|я\s+зайду\s+на\s+ваш\s+аккаунт|"
    r"изменяем\s+регион|аренда\s+аккаунта|доступ\s+к\s+аккаунту\s+предоставляется)",
    re.I,
)

DLC_ONLY_RE = re.compile(
    r"(?:\bdlc\b|\bдополнени[ея]\b|\bсаундтрек\b|\bsoundtrack\b|\bost\b|\bartbook\b|"
    r"\bартбук\b|\bseason\s+pass\b|\bexpansion\s+pass\b|\bupgrade\s+pack\b|"
    r"\bdeluxe\s+upgrade\b|\bweapon\s+exclusive\s+upgrade\s+ticket\b|"
    r"\bphantom\s+liberty\b|\bshadow\s+of\s+the\s+erdtree\b|"
    r"\bseparate\s+ways\b|\bblood\s+and\s+wine\b|\bhearts\s+of\s+stone\b|"
    r"\bspace\s+age\b|\btreasures\s+of\s+the\s+past\b|\bpremium\s+bundle\b)",
    re.I,
)

EXPANDED_EDITION_RE = re.compile(
    r"\b(?:ultimate|deluxe|goty|game\s+of\s+the\s+year|complete|royal|gold|"
    r"definitive|super\s+citizen|super\s+edition|collector'?s?|special\s+edition|"
    r"shadow\s+of\s+the\s+erdtree\s+edition|4[\s-]?pack)\b",
    re.I,
)

STRIP_NOISE_RE = re.compile(
    r"\b(?:steam|gift|key|cd[\s-]?key|pc|пк|гифт|ключ|россия|рф|ру|снг|ru|cis|global|ww|row|"
    r"region\s*free|автодоставка|авто|auto|мгновенно|моментально|быстро|бонус|bonus|"
    r"выбор\s+издания|select\s+edition|edition|издание|deluxe|ultimate|gold|royal|complete|"
    r"goty|game\s+of\s+the\s+year|definitive|super\s+citizen|standard|стандартное|remake|"
    r"remastered|все\s+страны|любой\s+регион|без\s+комиссии|официально|предзаказ)\b",
    re.I,
)

REGION_COMPATIBILITY: dict[str, set[RegionTag]] = {
    "RU": {"GLOBAL", "RU_CIS", "RU_ONLY"},
    "KZ": {"GLOBAL", "RU_CIS", "CIS_NO_RU", "KZ_ONLY"},
    "UA": {"GLOBAL", "RU_CIS", "CIS_NO_RU", "UA_ONLY"},
    "CIS": {"GLOBAL", "RU_CIS", "CIS_NO_RU"},
    "TR": {"GLOBAL", "TR_ONLY"},
    "AR": {"GLOBAL", "OTHER"},
    "US": {"GLOBAL", "OTHER"},
    "EU": {"GLOBAL", "OTHER"},
    "GLOBAL": {"GLOBAL", "RU_CIS", "RU_ONLY", "CIS_NO_RU", "KZ_ONLY", "UA_ONLY", "TR_ONLY", "OTHER"},
}


def is_region_compatible(account_region: str, offer_region: RegionTag) -> bool:
    allowed = REGION_COMPATIBILITY.get(account_region.upper(), {"GLOBAL"})
    return offer_region in allowed


def is_offer_compatible_with_account(account: SteamAccount, verdict: OfferVerdict) -> bool:
    if not verdict.is_valid_steam_game:
        return False
    if verdict.edition_tier not in ("standard", "expanded"):
        return False
    if verdict.delivery_type == "gift" and not account.allow_gifts:
        return False
    if verdict.delivery_type == "key" and not account.allow_keys:
        return False
    if verdict.delivery_type in ("account_offline", "service"):
        return False
    return is_region_compatible(account.region, verdict.region_tag)


def find_matching_accounts(accounts: list[SteamAccount], verdict: OfferVerdict) -> list[str]:
    return [a.name for a in accounts if is_offer_compatible_with_account(a, verdict)]


def _normalize(text: str) -> str:
    s = (text or "").lower()
    s = re.sub(r"[®™©]", "", s)
    s = re.sub(r"[:\-—–/·•|+_.,!?()\[\]{}\"']", " ", s)
    s = re.sub(r"\bthe\b", " ", s)
    return " ".join(ROMAN_MAP.get(t, t) for t in s.split())


def _core(text: str) -> str:
    return " ".join(STRIP_NOISE_RE.sub(" ", _normalize(text)).split())


def has_sequel_mismatch(query: str, title: str) -> bool:
    qn = _normalize(query)
    tn = _normalize(title)

    for sp in ("silksong", "nightreign"):
        if sp in tn and sp not in qn:
            return True

    q_nums = {t for t in qn.split() if t.isdigit()}
    t_clean = re.sub(r"\b(?:24\s*7|100|202\d|1000|500|0)\b", " ", tn)
    t_clean = re.sub(r"\b4\s*pack\b", "pack", t_clean)
    t_nums = set(re.findall(r"\b([1-9])\b", t_clean))

    if not q_nums and t_nums:
        q_last = qn.split()[-1] if qn.split() else ""
        for num in t_nums:
            if re.search(rf"\b{re.escape(qn)}\s+{num}\b", t_clean):
                return True
            if num in {"2", "3", "4", "5"} and q_last and re.search(rf"\b{re.escape(q_last)}\s+{num}\b", t_clean):
                return True
    if q_nums:
        for num in q_nums:
            if not re.search(rf"\b{re.escape(num)}\b", t_clean):
                return True
    return False


def hard_prefilter_offer(query: str, offer: Offer) -> OfferVerdict | None:
    """Universal conservative prefilter applied across ALL stores before OpenRouter."""
    title = offer.title or ""
    if offer.source == "steam_official":
        return None  # Handled directly as authoritative official Steam listing

    if has_sequel_mismatch(query, title):
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="prefilter",
            reason="prefilter:sequel_or_spinoff",
        )

    slug_hint = str((offer.raw_meta or {}).get("slug_platform_hint") or "")
    if slug_hint and slug_hint.lower() != "steam":
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="prefilter",
            reason=f"prefilter:platform_{slug_hint}",
        )

    if NON_STEAM_TITLE_RE.search(title) and not STEAM_POSITIVE_RE.search(title):
        m = NON_STEAM_TITLE_RE.search(title)
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="prefilter",
            reason=f"prefilter:non_steam_{m.group(0) if m else 'other'}",
        )

    if HARD_ACCOUNT_TITLE_RE.search(title):
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="account_offline",
            region_tag="OTHER",
            filter_stage="prefilter",
            reason="prefilter:account_rental_or_service",
        )

    if offer.price_rub is None or offer.price_rub <= 0:
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="prefilter",
            reason="prefilter:missing_price",
        )

    return None


def _detect_region_tag_deterministic(title: str, clean_desc: str, slug: str) -> RegionTag:
    blob = f"{title}\n{clean_desc}\n{slug}".lower()
    # Special case: "не отправляем в СНГ ... кроме России" -> RU_ONLY
    if re.search(r"не\s+отправля\w*\s+в\s+стран\w*\s+снг.*кроме\s+росси", blob, re.S):
        return "RU_ONLY"
    if re.search(r"(?:только|only)\s+(?:для\s+)?(?:казахстан|kz)\b|\bkz\s+only\b", blob):
        return "KZ_ONLY"
    if re.search(r"(?:только|only)\s+(?:для\s+)?(?:украин|ua)\b|\bua\s+only\b", blob):
        return "UA_ONLY"
    if re.search(r"(?:только|only)\s+(?:для\s+)?(?:турци|tr)\b|\btr\s+only\b", blob):
        return "TR_ONLY"
    # Multi-option listing explicitly offering Russia option 1
    has_ru_option = bool(re.search(r"1[.)]?\s*.*\(?\s*(?:россия|рф)\s*\)?", blob))
    has_ru_excl = bool(
        re.search(
            r"кроме\s+(?:рф|ру|россии|ru|russia)|без\s+(?:рф|россии)|"
            r"krome[-_]rf|bez[-_]rf|не\s+для\s+рф|не\s+отправляется\s+на\s+росси|"
            r"недоступн\w*\s+.*росси|excl(?:uding|\.)?\s*(?:ru|russia|рф)",
            blob,
        )
    )
    if has_ru_excl and not has_ru_option:
        return "CIS_NO_RU"
    if re.search(r"global|worldwide|\bww\b|\brow\b|region\s*free|все\s+страны|ру\s*\+\s*мир|ru\s*/\s*мир|мир\s+авто", blob):
        return "GLOBAL"
    if re.search(r"только\s+для\s+росси|для\s+россии|steam\s+gift\s+россия", blob):
        return "RU_ONLY"
    if re.search(r"\bрф\b|\bроссия\b|\bru\b|\bснг\b|\bcis\b", blob):
        return "RU_CIS"
    return "GLOBAL"


def evaluate_offer_deterministic(query: str, offer: Offer) -> OfferVerdict:
    title = offer.title or ""
    clean_desc = BONUS_FOOTER_RE.sub("", offer.description or "").strip()
    slug = str((offer.raw_meta or {}).get("href") or (offer.raw_meta or {}).get("slug") or "")

    pre = hard_prefilter_offer(query, offer)
    if pre is not None:
        return pre

    qc = _core(query)
    tc = _core(title)
    score = max(
        fuzz.partial_ratio(qc, tc) if qc and tc else 0,
        fuzz.token_set_ratio(qc, tc) if qc and tc else 0,
    )
    # Stricter guard for unrelated partial matches like "Rue Valley" vs "Stardew Valley"
    if fuzz.token_set_ratio(qc, tc) < 75 and fuzz.ratio(qc, tc) < 72:
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason=f"low_similarity:{score:.0f}",
        )

    body_non = NON_STEAM_BODY_LINE_RE.search(clean_desc)
    if body_non and not STEAM_POSITIVE_RE.search(title):
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason=f"wrong_platform:{body_non.group(0)[:30]}",
        )

    if ACCOUNT_BODY_RE.search(clean_desc):
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="account_offline",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason="body_account_or_region_swap",
        )

    if DLC_ONLY_RE.search(title) and not re.search(
        r"(?:shadow\s+of\s+the\s+erdtree\s+edition|ultimate|complete|goty|royal|gold|deluxe\s+edition|\+\s*6\s*dlc|\+\s*dlc\s+steam\s+ключ)",
        title,
        re.I,
    ):
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="dlc",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason="standalone_dlc",
        )
    if re.search(r"digital\s+deluxe\s+edition\s+dlc|weapon\s+exclusive\s+upgrade|treasures\s+of\s+the\s+past|premium\s+bundle", title, re.I):
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="dlc",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason="standalone_dlc_title",
        )

    # Delivery type
    delivery: DeliveryType = "key"
    if re.search(r"gift|гифт|подарок|подарком", f"{title} {clean_desc}", re.I):
        delivery = "gift"

    region_tag = _detect_region_tag_deterministic(title, clean_desc, slug)
    edition: EditionTier = "expanded" if EXPANDED_EDITION_RE.search(title) else "standard"
    if re.search(r"super\s+citizen|shadow\s+of\s+the\s+erdtree\s+edition", title, re.I):
        edition = "expanded"

    return OfferVerdict(
        offer_id=offer.offer_id,
        is_valid_steam_game=True,
        edition_tier=edition,
        delivery_type=delivery,
        region_tag=region_tag,
        filter_stage="deterministic",
        reason=f"det_ok:{region_tag}",
    )
