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

ROMAN_MAP: dict[str, str] = {
    "ii": "2",
    "iii": "3",
    "iv": "4",
    "v": "5",
    "vi": "6",
    "vii": "7",
    "viii": "8",
    "ix": "9",
    "x": "10",
    "xi": "11",
    "xii": "12",
    "xiii": "13",
    "xiv": "14",
    "xv": "15",
    "xvi": "16",
    "xvii": "17",
    "xviii": "18",
    "xix": "19",
    "xx": "20",
}

ACCOUNT_REGION_TO_CC: dict[str, str] = {
    "RU": "RU",
    "KZ": "KZ",
    "UA": "UA",
    "CIS": "KZ",
    "TR": "TR",
    "AR": "AR",
    "US": "US",
    "EU": "DE",
    "CH": "CH",
    "GLOBAL": "US",
}

BONUS_FOOTER_RE = re.compile(
    r"(?:(?:^|[\n.!?]\s*)\s*(?:бонус|подарок|gift\s*bonus|bonus)\s*[:!\-—]?\s*"
    r"(?:случайн\w*|random|рандом\w*)[^\n]*$"
    r"|(?:бонус|подарок|gift)\s+за\s+(?:положительн\w*\s+)?отзыв[^\n]*$)",
    re.I,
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
    r"(?:офф?лайн(?:[\s-]*активаци|\b)|offline(?:[\s-]*activat|\b)|"
    r"общ\w*\s+аккаунт|shared\s*account|"
    r"steam\s*(?:account|аккаунт)|аккаунт\s*steam|аккаунт\s+с\s+игрой|"
    r"(?:готов|личн|нов)\w*\s+аккаунт|аккаунт\s*\+\s*почт|"
    r"семейн\w*\s+доступ|family\s+sharing|полн\w*\s+перепривязк|"
    r"аренда|rental|\brent\b|подписк\w*|смена\s+региона|region\s+change|"
    r"пополнени[ея]\s+баланс|top[\s-]?up|рандомн?\w*\s+ключ|случайн\w*\s+игр|"
    r"random\s+(?:key|game)|супер\s*кредиты|super\s*credits|\+\s*(?:игр[ыа]|games)\b)",
    re.I,
)

STANDALONE_ACCOUNT_TITLE_RE = re.compile(r"\b(?:аккаунт\w*|account)\b", re.I)

SAFE_GIFT_TO_ACCOUNT_RE = re.compile(
    r"(?:(?:gift|гифт|подарок|подарком|отправка|доставка).{0,35}на\s+ваш\s+аккаунт|"
    r"на\s+ваш\s+аккаунт.{0,25}(?:gift|гифт|подарок))",
    re.I,
)

ACCOUNT_BODY_RE = re.compile(
    r"(?:логин\s*[:и/]\s*пароль|login\s*[:/&]\s*password|\bid\s*[-:/]\s*пароль|"
    r"общ\w*\s+аккаунт|общ\w*\s+учетн\w*\s+запис|shared\s+(?:steam\s+)?account|"
    r"вход\s+в\s+офф?лайн|офф?лайн[\s-]*активаци|offline[\s-]*activat|"
    r"офф?лайн\s+режим|автономн\w*\s+режим|offline\s+mode|"
    r"передача\s+аккаунта|я\s+зайду\s+на\s+ваш\s+аккаунт|"
    r"поставляется\s+как\s+(?:[«\"']?steam[»\"']?\s+)?аккаунт|"
    r"данные\s+(?:от\s+аккаунта|для\s+входа)|смена\s+почты|родная\s+почта|"
    r"вы\s+получаете\s+аккаунт|семейн\w*\s+библиотек|family\s+sharing|"
    r"изменяем\s+регион|аренда\s+аккаунта|доступ\s+к\s+аккаунту|войти\s+в\s+(?:полученн\w*\s+)?аккаунт|аккаунт\s+steam\s+с\s+игрой)",
    re.I,
)

KNOWN_EXPANSION_SUBTITLES_RE = re.compile(
    r"(?:\bkeepers\s+of\s+(?:the\s+)?stone\b|\bphantom\s+liberty\b|\bshadow\s+of\s+(?:the\s+)?erdtree\b|"
    r"\bseparate\s+ways\b|\bblood\s+and\s+wine\b|\bhearts\s+of\s+stone\b|"
    r"\bspace\s+age\b|\btreasures\s+of\s+(?:the\s+)?past\b|\biceborne\b|\bsunbreak\b|"
    r"\bbiotech\b|\bideology\b|\broyalty\b|\banomaly\b|\bdawntrail\b|\bvessel\s+of\s+hatred\b|"
    r"\bburning\s+shores\b|\bfrozen\s+wilds\b|\bashes\s+of\s+ariandel\b|\bringed\s+city\b|\bold\s+hunters\b)",
    re.I,
)

DLC_ONLY_RE = re.compile(
    r"(?:\bdlc\b|\badd[\s-]?on\b|\bдополнени[ея]\b|\bсаундтрек\b|\bsoundtrack\b|\bost\b|\bartbook\b|"
    r"\bартбук\b|\bseason\s+pass\b|\bexpansion\s+pass\b|\bupgrade\s+pack\b|"
    r"\bdeluxe\s+upgrade\b|\bweapon\s+exclusive\s+upgrade\s+ticket\b|\bpremium\s+bundle\b|"
    r"\b(?:supporter|starter|skin|cosmetic|character|content|map)\s+pack\b|"
    + KNOWN_EXPANSION_SUBTITLES_RE.pattern
    + r")",
    re.I,
)

STRICT_NON_GAME_ADDON_RE = re.compile(
    r"(?:\bсаундтрек\b|\bsoundtrack\b|\bost\b|\bartbook\b|\bартбук\b|"
    r"\bupgrade\s+pack\b|\bdeluxe\s+upgrade\b|\bdigital\s+deluxe\s+edition\s+dlc\b|"
    r"\bweapon\s+exclusive\s+upgrade\b)",
    re.I,
)

EXPANDED_EDITION_RE = re.compile(
    r"(?:\b(?:ultimate|deluxe|goty|game\s+of\s+the\s+year|complete|royal|gold|"
    r"definitive|super\s+citizen|super\s+edition|collector'?s?|special\s+edition|"
    r"anniversary|legendary|premium|director'?s?\s+cut|enhanced|supporter|founder'?s?|"
    r"shadow\s+of\s+the\s+erdtree\s+edition|4[\s-]?pack)\b|\+\s*(?:\d+\s*)?dlc\b)",
    re.I,
)

STRIP_NOISE_RE = re.compile(
    r"\b(?:steam|gift|key|cd[\s-]?key|pc|пк|гифт|ключ\w*|подарок|подарком|росси\w*|рф|ру|снг|ru|cis|global|ww|row|"
    r"казахстан\w*|kz|украин\w*|ua|турци\w*|tr|аргентин\w*|ar|сша|us|usa|европ\w*|eu|"
    r"только|only|для|for|кроме|без|excl(?:uding)?|активаци\w*|регион\w*|лицензи\w*|"
    r"region\s*free|автодоставка|авто|auto|autodelivery|мгновенно|моментально|быстро|бонус|bonus|"
    r"экшен\w*|приключени\w*|стратеги\w*|ролев\w*|хоррор\w*|шутер\w*|выбор|"
    r"выбор\s+издания|select\s+edition|edition|издание|deluxe|ultimate|gold|royal|complete|"
    r"goty|game\s+of\s+the\s+year|definitive|super\s+citizen|standard|стандартное|remake|"
    r"remastered|4[\s-]?pack|все\s+страны|любой\s+регион|без\s+комиссии|официально|предзаказ)\b",
    re.I,
)

REGION_COMPATIBILITY: dict[str, set[RegionTag]] = {
    "RU": {"GLOBAL", "RU_CIS", "RU_ONLY"},
    "KZ": {"GLOBAL", "RU_CIS", "CIS_NO_RU", "KZ_ONLY"},
    "UA": {"GLOBAL", "RU_CIS", "CIS_NO_RU", "UA_ONLY"},
    "CIS": {"GLOBAL", "RU_CIS", "CIS_NO_RU", "KZ_ONLY"},
    "TR": {"GLOBAL", "TR_ONLY"},
    "AR": {"GLOBAL"},
    "US": {"GLOBAL"},
    "EU": {"GLOBAL"},
    "CH": {"GLOBAL"},
    "GLOBAL": {"GLOBAL", "RU_CIS", "RU_ONLY", "CIS_NO_RU", "KZ_ONLY", "UA_ONLY", "TR_ONLY", "OTHER"},
}


def query_targets_dlc(query: str) -> bool:
    """Return True only when the user's search query itself explicitly asks for a DLC, OST, or known expansion."""
    return bool(DLC_ONLY_RE.search(query or ""))


def expand_custom_regions(regions: list[str]) -> set[str]:
    """Accept both RegionTag ('KZ_ONLY', 'CIS_NO_RU') and AccountRegion ('KZ', 'CIS') tokens."""
    out: set[str] = set()
    for r in regions:
        tok = (r or "").strip().upper()
        if not tok:
            continue
        out.add(tok)
        if tok in REGION_COMPATIBILITY:
            out |= set(REGION_COMPATIBILITY[tok])
    return out


def is_region_compatible(account_region: str, offer_region: RegionTag) -> bool:
    allowed = REGION_COMPATIBILITY.get(account_region.upper(), {"GLOBAL"})
    return offer_region in allowed


def is_offer_compatible_with_account(
    account: SteamAccount,
    verdict: OfferVerdict,
    allow_dlc: bool = False,
    offer: Offer | None = None,
) -> bool:
    if not verdict.is_valid_steam_game:
        return False
    allowed_tiers = ("standard", "expanded", "dlc") if allow_dlc else ("standard", "expanded")
    if verdict.edition_tier not in allowed_tiers:
        return False

    # Official Steam storefront purchase is a direct store buy in that country, not a third-party gift
    if offer is not None and offer.source == "steam_official":
        st_reg = str((offer.raw_meta or {}).get("steam_official_region") or "").upper()
        acc_cc = ACCOUNT_REGION_TO_CC.get(account.region.upper(), account.region.upper())
        if account.region.upper() == "GLOBAL":
            return True
        if st_reg:
            return st_reg == acc_cc
        return is_region_compatible(account.region, verdict.region_tag)

    if verdict.delivery_type == "gift" and not account.allow_gifts:
        return False
    if verdict.delivery_type == "key" and not account.allow_keys:
        return False
    if verdict.delivery_type in ("account_offline", "service"):
        return False
    return is_region_compatible(account.region, verdict.region_tag)


def find_matching_accounts(
    accounts: list[SteamAccount],
    verdict: OfferVerdict,
    allow_dlc: bool = False,
    offer: Offer | None = None,
) -> list[str]:
    return [a.name for a in accounts if is_offer_compatible_with_account(a, verdict, allow_dlc=allow_dlc, offer=offer)]


def canonicalize_search_query(query: str) -> str:
    """Normalize punctuation/hyphens/quotes while preserving intra-word apostrophes and '++'."""
    s = (query or "").strip()
    # Normalize curly apostrophes inside words ("Baldur’s" -> "Baldur's", "Don’t" -> "Don't")
    s = re.sub(r"(?<=\w)[’‘`](?=\w)", "'", s)
    # Strip outer quotes, guillemets, trademarks, and standalone apostrophes not inside words
    s = re.sub(r"[®™©«»“”„\"]", " ", s)
    s = re.sub(r"(?<!\w)'|'(?!\w)", " ", s)
    # Replace separator punctuation (dashes, colons, pipes, slashes, single '+'), preserving '++' (e.g. N++)
    s = re.sub(r"[:\-—–―/|•·\\_]+", " ", s)
    s = re.sub(r"(?<!\+)\+(?!\+)", " ", s)
    return " ".join(s.split())


def _normalize(text: str) -> str:
    s = (text or "").lower()
    s = re.sub(r"(?<=\w)[’‘`'](?=\w)", "", s)
    s = re.sub(r"[®™©«»“”„\"'`]", " ", s)
    s = re.sub(r"[:\-—–―/·•|+_.,!?()\[\]{}\\]", " ", s)
    s = re.sub(r"\bthe\b", " ", s)
    return " ".join(ROMAN_MAP.get(t, t) for t in s.split())


def _core(text: str) -> str:
    s = re.sub(r"(?<!\w)0%", " ", _normalize(text))
    s = STRIP_NOISE_RE.sub(" ", s)
    s = re.sub(r"\b4\s*pack\b", " ", s)
    return " ".join(s.split())


def has_sequel_mismatch(query: str, title: str) -> bool:
    # Strip "+ 2 DLC" / "(2 шт)" bundle counts before punctuation removal so "Doom + 2 DLC" != "Doom 2"
    raw_title_clean = re.sub(r"(?:\+|плюс|plus)\s*\d+\s*dlc\b", " ", title or "", flags=re.I)
    raw_title_clean = re.sub(r"\(\s*\d+\s*(?:dlc|шт|ключ\w*|игр\w*)\s*\)", " ", raw_title_clean, flags=re.I)

    qn = _normalize(query)
    tn = _normalize(raw_title_clean)

    for sp in ("silksong", "nightreign"):
        if sp in tn and sp not in qn:
            return True

    q_nums = {t for t in qn.split() if t.isdigit()}

    # 1. Every number explicitly present in the query (including 0, 100, 2024, etc.) MUST appear in tn
    if q_nums:
        for num in q_nums:
            if not re.search(rf"\b{re.escape(num)}\b", tn):
                return True

    # 2. Strip seller marketing noise numbers before checking for unrequested sequel numbers
    t_clean = re.sub(r"\b(?:24\s*7|100|202\d|1000|500|0)\b", " ", tn)
    t_clean = re.sub(r"\b4\s*pack\b", "pack", t_clean)

    # Check if offer appends an unrequested sequel number right after the full query ("Left 4 Dead 2" for "Left 4 Dead")
    if qn and re.search(rf"\b{re.escape(qn)}\s+([2-9]|1\d)\b", t_clean):
        return True

    if not q_nums:
        t_nums = set(re.findall(r"\b([1-9]|1\d)\b", t_clean))
        q_last = qn.split()[-1] if qn.split() else ""
        for num in t_nums:
            if num in {"2", "3", "4", "5", "6", "7"} and q_last and re.search(rf"\b{re.escape(q_last)}\s+{num}\b", t_clean):
                return True

    return False


_PREFIX_MARKETING_LATIN = {
    "buy", "new", "hot", "top", "sale", "promo", "vip", "pro", "best", "cheap",
    "official", "original", "instant", "fast", "auto", "autodelivery", "delivery", "eu", "ru", "us",
    "uk", "kz", "ua", "tr", "cis", "ww", "row", "global", "steam", "pc", "key", "gift",
}


def _is_plural_pair(a: str, b: str) -> bool:
    if len(a) < 4 or len(b) < 4 or a == b or not a.isascii() or not a.isalpha() or not b.isascii() or not b.isalpha():
        return False
    short, long_ = (a, b) if len(a) <= len(b) else (b, a)
    if len(long_) == len(short) + 1 and long_.startswith(short) and long_.endswith("s"):
        return True
    if len(long_) == len(short) + 2 and long_.startswith(short) and long_.endswith("es"):
        return True
    if short.endswith("y") and len(long_) == len(short) + 2 and long_.endswith("ies") and long_[:-3] == short[:-1]:
        return True
    return False


def has_title_mismatch(query: str, title: str) -> str | None:
    """Catch exact singular/plural mismatches ('Serial Cleaners' vs 'Serial Cleaner',
    'Star Field' vs 'Starfields') and foreign game-title wrappers ('Wartorn' inside
    'Quest For Wartorn Brotherhood', 'EXODUS' inside 'Metro Exodus')."""
    qc = _core(query)
    tc = _core(title)
    if not qc or not tc:
        return None

    q_tokens = qc.split()
    t_tokens = tc.split()
    t_set = set(t_tokens)

    # 1. Exact singular/plural word form check for ASCII words >= 4 chars
    # Skip tokens that originally came from a possessive "'s" (e.g. "Baldur's" -> "baldurs")
    possessive_norms = {
        re.sub(r"[’‘`']s\b", "s", tok.lower())
        for tok in re.findall(r"[A-Za-z]+[’‘`']s\b", query or "")
    }
    for qt in q_tokens:
        if len(qt) < 4 or not qt.isascii() or not qt.isalpha():
            continue
        if qt in possessive_norms:
            continue
        if qt in t_set:
            continue
        if any(_is_plural_pair(qt, tt) for tt in t_tokens):
            return "prefilter:plural_mismatch"

    # Compound-word plural check: "Star Field" <-> "Starfields", "Starfield" <-> "Star Fields"
    if len(q_tokens) >= 2 and all(t.isascii() and t.isalpha() for t in q_tokens) and not all(t in t_set for t in q_tokens):
        q_compact = "".join(q_tokens)
        if any(_is_plural_pair(q_compact, tt) for tt in t_tokens):
            return "prefilter:plural_mismatch"
    if len(q_tokens) == 1:
        qt = q_tokens[0]
        if len(qt) >= 5 and qt.isascii() and qt.isalpha() and qt not in possessive_norms and qt not in t_set:
            for i in range(len(t_tokens) - 1):
                if t_tokens[i].isascii() and t_tokens[i].isalpha() and t_tokens[i + 1].isascii() and t_tokens[i + 1].isalpha():
                    if _is_plural_pair(qt, f"{t_tokens[i]}{t_tokens[i + 1]}"):
                        return "prefilter:plural_mismatch"

    # 2. Foreign Latin title prefix/wrapper for short queries (1-2 words)
    if len(q_tokens) <= 2 and q_tokens[0] in t_set:
        first_idx = t_tokens.index(q_tokens[0])
        # Check for foreign Latin title words appearing BEFORE the query ("Metro Exodus", "Quest For Wartorn...")
        prefix_latin = [
            tok for tok in t_tokens[:first_idx]
            if len(tok) >= 3 and tok.isascii() and tok.isalpha() and tok not in _PREFIX_MARKETING_LATIN
        ]
        if prefix_latin:
            return "prefilter:different_game_title"

        # For 1-word queries, also reject when 2+ foreign Latin title words surround the query
        if len(q_tokens) == 1:
            qt = q_tokens[0]
            extra_latin = [
                tok for tok in t_tokens
                if tok != qt and len(tok) >= 3 and tok.isascii() and tok.isalpha() and tok not in _PREFIX_MARKETING_LATIN
            ]
            if len(extra_latin) >= 2:
                return "prefilter:different_game_title"

    return None


def hard_prefilter_offer(query: str, offer: Offer) -> OfferVerdict | None:
    """Universal conservative prefilter applied across ALL stores before OpenRouter."""
    title = offer.title or ""
    if offer.source == "steam_official":
        return None  # Handled directly as authoritative official Steam listing

    if not offer.url:
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="prefilter",
            reason="prefilter:invalid_url",
        )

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

    title_err = has_title_mismatch(query, title)
    if title_err:
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="prefilter",
            reason=title_err,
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

    if HARD_ACCOUNT_TITLE_RE.search(title) or (
        STANDALONE_ACCOUNT_TITLE_RE.search(title) and not SAFE_GIFT_TO_ACCOUNT_RE.search(title)
    ):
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
    if re.search(r"не\s+отправля\w*\s+в\s+стран\w*\s+снг.*кроме\s+росси", blob, re.S):
        return "RU_ONLY"
    if re.search(r"(?:только|only)\s+(?:для\s+)?(?:казахстан\w*|kz\b)|\bkz\s+only\b", blob):
        return "KZ_ONLY"
    if re.search(r"(?:только|only)\s+(?:для\s+)?(?:украин\w*|ua\b)|\bua\s+only\b", blob):
        return "UA_ONLY"
    if re.search(r"(?:только|only)\s+(?:для\s+)?(?:турци\w*|tr\b)|\btr\s+only\b", blob):
        return "TR_ONLY"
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
    if re.search(r"\bрф\b|\bросси[яию]\b|\bru\b|\bснг\b|\bcis\b", blob):
        return "RU_CIS"
    return "GLOBAL"


_TAIL_ALLOWLIST = {
    "buy", "new", "hot", "top", "sale", "promo", "vip", "pro", "best", "cheap",
    "official", "original", "instant", "fast", "auto", "autodelivery", "delivery",
    "online", "digital", "directors", "cut", "anniversary", "enhanced", "legendary",
    "premium", "special", "collectors", "collector", "bundle", "collection", "trilogy",
    "anthology", "franchise", "super", "citizen", "royal", "preorder", "bonus", "free",
    "worldwide", "global", "russia", "cis", "europe", "turkey", "ukraine", "kazakhstan",
    "and", "the", "for", "with", "from", "into",
}

_PACK_WORD_RE = re.compile(r"\bpack\b", re.I)
_ALLOWED_PACK_RE = re.compile(
    r"(?:\b[2-6][\s-]?pack\b|\b(?:complete|ultimate|collection|trilogy|anthology|franchise|bundle|mega|super|dual)\s+pack\b)",
    re.I,
)


def _trim_alnum_tokens(text: str) -> list[str]:
    out: list[str] = []
    for raw in text.split():
        i = 0
        j = len(raw)
        while i < j and not raw[i].isalnum():
            i += 1
        while j > i and not raw[j - 1].isalnum():
            j -= 1
        tok = raw[i:j].lower()
        if tok:
            out.append(tok)
    return out


def is_unrequested_dlc_pack_or_subtitle(query: str, title: str) -> str | None:
    """Detect unrequested DLC/item packs ('... Pack') or unrequested multi-word ASCII subtitles
    (emoji/variation-selector resilient) when searching for a base game."""
    if not _PACK_WORD_RE.search(query) and _PACK_WORD_RE.search(title) and not _ALLOWED_PACK_RE.search(title):
        return "standalone_dlc_pack"

    q_toks = _trim_alnum_tokens(_core(query))
    if (
        len(q_toks) >= 2
        and any(t.isascii() and t.isalpha() for t in q_toks)
        and not EXPANDED_EDITION_RE.search(title)
    ):
        t_toks = _trim_alnum_tokens(_core(title))
        q_len = len(q_toks)
        for pos in range(len(t_toks) - q_len + 1):
            if t_toks[pos : pos + q_len] == q_toks:
                extra_latin_tail = [
                    w
                    for w in t_toks[pos + q_len :]
                    if len(w) >= 3 and w.isascii() and w.isalpha() and w not in _TAIL_ALLOWLIST
                ]
                if len(extra_latin_tail) >= 2:
                    return "unrequested_subtitle_or_dlc"
                break
    return None


def evaluate_offer_deterministic(
    query: str,
    offer: Offer,
    allow_dlc: bool | None = None,
) -> OfferVerdict:
    title = offer.title or ""
    clean_desc = BONUS_FOOTER_RE.sub("", offer.description or "").strip()
    slug = str((offer.raw_meta or {}).get("href") or (offer.raw_meta or {}).get("slug") or "")

    pre = hard_prefilter_offer(query, offer)
    if pre is not None:
        return pre

    is_dlc_target = query_targets_dlc(query) if allow_dlc is None else allow_dlc

    qc = _core(query)
    tc = _core(title)
    if is_dlc_target:
        tc_cmp = " ".join(re.sub(r"\b(?:dlc|дополнени[ея]|addon)\b", " ", tc, flags=re.I).split())
    else:
        tc_cmp = tc

    score = max(
        fuzz.partial_ratio(qc, tc_cmp) if qc and tc_cmp else 0,
        fuzz.token_set_ratio(qc, tc_cmp) if qc and tc_cmp else 0,
    )
    if fuzz.token_set_ratio(qc, tc_cmp) < 75 and fuzz.ratio(qc, tc_cmp) < 72:
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason=f"low_similarity:{score:.0f}",
        )

    # Guard against short-query false subset matches ("Squad" vs "Suicide Squad...", "Inside" vs "Dead Inside")
    if len(qc.split()) == 1 and fuzz.token_sort_ratio(qc, tc_cmp) < 72:
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason="different_game_title",
        )

    # Ensure significant query tokens (e.g. DLC subtitles like "Keepers of the Stone") are present in offer title
    q_sig_tokens = [
        tok for tok in qc.split() if len(tok) >= 3 and tok not in {"and", "for", "with", "edition", "dlc"}
    ]
    if len(q_sig_tokens) >= 2:
        tc_tokens = tc_cmp.split()
        matched_q = sum(1 for qt in q_sig_tokens if any(fuzz.ratio(qt, tt) >= 82 for tt in tc_tokens))
        if (matched_q / len(q_sig_tokens)) < 0.74:
            return OfferVerdict(
                offer_id=offer.offer_id,
                is_valid_steam_game=False,
                edition_tier="other",
                delivery_type="other",
                region_tag="OTHER",
                filter_stage="deterministic",
                reason="missing_query_subtitle",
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

    if ACCOUNT_BODY_RE.search(offer.description or "") or ACCOUNT_BODY_RE.search(clean_desc):
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="other",
            delivery_type="account_offline",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason="body_account_or_region_swap",
        )

    # Reject OST / Artbook / Upgrade tickets unless the query explicitly asked for them
    if STRICT_NON_GAME_ADDON_RE.search(title) and not STRICT_NON_GAME_ADDON_RE.search(query):
        return OfferVerdict(
            offer_id=offer.offer_id,
            is_valid_steam_game=False,
            edition_tier="dlc",
            delivery_type="other",
            region_tag="OTHER",
            filter_stage="deterministic",
            reason="standalone_ost_or_upgrade",
        )

    if not is_dlc_target:
        keep_bundle = re.search(
            r"(?:shadow\s+of\s+the\s+erdtree\s+edition|ultimate|complete|goty|royal|gold|deluxe\s+edition|\+\s*6\s*dlc|\+\s*dlc\s+steam\s+ключ)",
            title,
            re.I,
        )
        addon_marker = re.search(
            r"\b(?:season\s+pass|expansion\s+pass|upgrade|soundtrack|ost|artbook|артбук|add[\s-]?on)\b|(?:\b(?:dlc|дополнени[ея])\b)",
            title,
            re.I,
        )
        has_plus_bundle = bool(re.search(r"\+\s*(?:\d+\s*)?dlc\b", title, re.I))
        if DLC_ONLY_RE.search(title) and (not keep_bundle or (addon_marker and not has_plus_bundle)):
            return OfferVerdict(
                offer_id=offer.offer_id,
                is_valid_steam_game=False,
                edition_tier="dlc",
                delivery_type="other",
                region_tag="OTHER",
                filter_stage="deterministic",
                reason="standalone_dlc",
            )
        if re.search(
            r"digital\s+deluxe\s+edition\s+dlc|weapon\s+exclusive\s+upgrade|treasures\s+of\s+the\s+past|premium\s+bundle",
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
                reason="standalone_dlc_title",
            )
        dlc_reason = is_unrequested_dlc_pack_or_subtitle(query, title)
        if dlc_reason is not None:
            return OfferVerdict(
                offer_id=offer.offer_id,
                is_valid_steam_game=False,
                edition_tier="dlc",
                delivery_type="other",
                region_tag="OTHER",
                filter_stage="deterministic",
                reason=dlc_reason,
            )

    delivery: DeliveryType = "key"
    if re.search(r"gift|гифт|подарок|подарком", f"{title} {clean_desc}", re.I):
        delivery = "gift"

    region_tag = _detect_region_tag_deterministic(title, clean_desc, slug)
    if is_dlc_target or DLC_ONLY_RE.search(title):
        edition: EditionTier = "dlc"
    else:
        edition = "expanded" if EXPANDED_EDITION_RE.search(title) else "standard"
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


_EXPLICIT_GLOBAL_RE = re.compile(
    r"(?:global|worldwide|region\s*free|все\s+страны|\bww\b|\brow\b)",
    re.I,
)

_AMBIGUOUS_GRAY_ZONE_RE = re.compile(
    r"(?:выбор\s+региона|варианты|кроме|без\s+рф|"
    r"аккаунт|account|офф?лайн|offline|логин|почт|аренда|"
    r"\bdlc\b|season|upgrade|deluxe|ultimate|gold)",
    re.I,
)


def needs_llm_review(
    query: str,
    offer: Offer,
    det: OfferVerdict,
    baseline_rub: float | None = None,
) -> bool:
    """Return True when an offer is ambiguous ('gray zone') and should be reviewed by the LLM
    in `hybrid_all` mode. High-confidence rejects and clean 'green-zone' accepts skip the LLM."""
    if offer.source == "steam_official" or det.filter_stage == "prefilter":
        return False

    if not det.is_valid_steam_game:
        reason = det.reason or ""
        if reason.startswith(
            (
                "body_account",
                "wrong_platform:",
                "standalone_ost_or_upgrade",
                "standalone_dlc",
                "unrequested_subtitle_or_dlc",
                "missing_query_subtitle",
                "different_game_title",
            )
        ):
            return False
        if reason.startswith("low_similarity:"):
            try:
                if float(reason.split(":", 1)[1].strip()) < 60.0:
                    return False
            except ValueError:
                pass
        return True

    # 1. Price sanity vs Steam baseline (not suspiciously cheap <= -65%)
    if baseline_rub is None or offer.price_rub is None or baseline_rub < 200.0 or offer.price_rub < baseline_rub * 0.35:
        return True

    # 2. Strong title match
    qc = _core(query)
    tc = _core(offer.title or "")
    if not qc or not tc or fuzz.token_set_ratio(qc, tc) < 96.0 or fuzz.ratio(qc, tc) < 80.0:
        return True

    # 3. Explicit region (not silent fallback to GLOBAL)
    blob = f"{offer.title or ''} {offer.description or ''}"
    if det.region_tag == "GLOBAL" and not _EXPLICIT_GLOBAL_RE.search(blob):
        return True

    # 4. Short, clean text without ambiguous triggers
    if len(offer.description or "") > 220 or _AMBIGUOUS_GRAY_ZONE_RE.search(blob):
        return True

    return False
