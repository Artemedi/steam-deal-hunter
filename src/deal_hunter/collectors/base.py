from __future__ import annotations

import re

DEFAULT_HEADERS = {
    "User-Agent": (
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) "
        "AppleWebKit/537.36 (KHTML, like Gecko) "
        "Chrome/131.0.0.0 Safari/537.36"
    ),
    "Accept-Language": "ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7",
}

ANTIBOT_MARKERS = [
    (re.compile(r"/__qrator/qauth\.js", re.I), "Qrator anti-bot JS challenge (/__qrator/qauth.js)"),
    (re.compile(r"qrator", re.I), "Qrator anti-bot protection"),
    (re.compile(r"cf-turnstile|challenges\.cloudflare\.com", re.I), "Cloudflare Turnstile challenge"),
    (re.compile(r"<title>\s*Just a moment\.\.\.\s*</title>", re.I), "Cloudflare browser check"),
    (re.compile(r"ddos-guard", re.I), "DDoS-Guard anti-bot challenge"),
    (re.compile(r"smartcaptcha|yandex\.ru/captcha", re.I), "Yandex SmartCaptcha"),
    (re.compile(r"g-recaptcha|hcaptcha\.com", re.I), "CAPTCHA challenge"),
]

CURRENCY_PATTERNS: list[tuple[re.Pattern[str], str]] = [
    (re.compile(r"₽|(?:(?<=\d)|(?<=\s)|\b)(?:руб\.?|р\.(?!\w)|rur\b|rub\b)", re.I), "RUB"),
    (re.compile(r"₸|(?:(?<=\d)|(?<=\s)|\b)(?:kzt\b|тг\.?|тенге)", re.I), "KZT"),
    (re.compile(r"₴|(?:(?<=\d)|(?<=\s)|\b)(?:uah\b|грн\.?)", re.I), "UAH"),
    (re.compile(r"₺|(?:(?<=\d)|(?<=\s)|\b)(?:try\b|лир\w*)", re.I), "TRY"),
    (re.compile(r"ARS\s*\$|\bars\b", re.I), "ARS"),
    (re.compile(r"R\$|\bbrl\b", re.I), "BRL"),
    (re.compile(r"HK\$|\bhkd\b", re.I), "HKD"),
    (re.compile(r"NT\$|\btwd\b", re.I), "TWD"),
    (re.compile(r"(?:CDN|CA)\$|\bcad\b", re.I), "CAD"),
    (re.compile(r"AU?\$|\baud\b", re.I), "AUD"),
    (re.compile(r"(?:Mex|MX)\$|\bmxn\b", re.I), "MXN"),
    (re.compile(r"\bchf\b|\bsfr\.?|\bfr\.", re.I), "CHF"),
    (re.compile(r"£|\bgbp\b", re.I), "GBP"),
    (re.compile(r"zł|\bpln\b", re.I), "PLN"),
    (re.compile(r"€|\beur\b", re.I), "EUR"),
    (re.compile(r"\$|\busd\b", re.I), "USD"),
]

_NUM_TOKEN_RE = re.compile(
    r"\d{1,3}(?:[.,]\d{3})+(?:[.,]\d{1,2})?(?!\d)|\d+(?:[.,]\d{1,2})?(?!\d)"
)


def detect_antibot_challenge(status_code: int | None, html: str) -> str | None:
    sample = html[:20000] if html else ""
    for pattern, label in ANTIBOT_MARKERS:
        if pattern.search(sample):
            if "CAPTCHA" in label and status_code == 200 and len(html) > 25000:
                continue
            if label == "Qrator anti-bot protection" and status_code == 200 and len(html) > 25000:
                continue
            return label
    if status_code in (401, 403) and len(sample) < 8000:
        return f"HTTP {status_code} access gate"
    return None


def _parse_numeric_token(token: str) -> float | None:
    t = token.strip()
    if not t:
        return None
    # Both separators present: e.g. "1,299.50" or "1.299,50" -> last separator is decimal
    if "," in t and "." in t:
        if t.rfind(".") > t.rfind(","):
            t = t.replace(",", "")
        else:
            t = t.replace(".", "").replace(",", ".")
    elif "," in t:
        parts = t.split(",")
        if len(parts) > 2 or (len(parts) == 2 and len(parts[1]) == 3):
            t = "".join(parts)
        else:
            t = t.replace(",", ".")
    elif "." in t:
        parts = t.split(".")
        if len(parts) > 2 or (len(parts) == 2 and len(parts[1]) == 3):
            t = "".join(parts)

    try:
        val = float(t)
        return val if val > 0 else None
    except ValueError:
        return None


def parse_price_and_currency(text: str | None, default_currency: str = "RUB") -> tuple[float | None, str]:
    if not text:
        return None, default_currency
    s = text.replace("\xa0", " ").replace("\u202f", " ").strip()

    currency = default_currency.upper()
    curr_spans: list[tuple[int, int]] = []
    for pat, code in CURRENCY_PATTERNS:
        found = list(pat.finditer(s))
        if found:
            currency = code
            curr_spans = [(m.start(), m.end()) for m in found]
            break

    # Collapse space thousands separators safely even right before Cyrillic ("1 299р." -> "1299р.")
    cleaned = re.sub(r"(?<=\d)\s+(?=\d{3}(?!\d))", "", s)
    if curr_spans:
        curr_spans = []
        for pat, code in CURRENCY_PATTERNS:
            if code == currency:
                curr_spans = [(m.start(), m.end()) for m in pat.finditer(cleaned)]
                break

    candidates: list[tuple[int, float]] = []
    for m in _NUM_TOKEN_RE.finditer(cleaned):
        tail = cleaned[m.end() : m.end() + 3]
        if "%" in tail:
            continue
        val = _parse_numeric_token(m.group(0))
        if val is None:
            continue
        # Priority 0 if directly adjacent (within 5 chars) to a currency symbol/token, else 1
        near_curr = any(
            (0 <= cs - m.end() <= 5) or (0 <= m.start() - ce <= 5)
            for cs, ce in curr_spans
        )
        candidates.append((0 if near_curr else 1, val))

    if not candidates:
        return None, currency

    near = [val for prio, val in candidates if prio == 0]
    if near:
        return near[0], currency
    return candidates[0][1], currency


def parse_discount(text: str | None) -> int | None:
    if not text:
        return None
    m = re.search(r"[-−–]\s*(\d{1,3})\s*%", text)
    if not m:
        return None
    pct = abs(int(m.group(1)))
    if pct > 100:
        return None
    return -pct
