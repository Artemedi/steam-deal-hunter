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


def parse_price_and_currency(text: str | None, default_currency: str = "RUB") -> tuple[float | None, str]:
    if not text:
        return None, default_currency
    s = text.replace("\xa0", " ").strip()
    currency = default_currency.upper()
    if "₽" in s or re.search(r"\bруб|\brur|\brub\b", s, re.I):
        currency = "RUB"
    elif "₸" in s or re.search(r"\bkzt\b|\bтг\b|\bтенге", s, re.I):
        currency = "KZT"
    elif "₴" in s or re.search(r"\buah\b|\bгрн", s, re.I):
        currency = "UAH"
    elif "₺" in s or re.search(r"\btry\b|\bлир", s, re.I):
        currency = "TRY"
    elif "€" in s or re.search(r"\beur\b", s, re.I):
        currency = "EUR"
    elif "$" in s or re.search(r"\busd\b", s, re.I):
        currency = "USD"

    # Prefer numbers close to currency symbols or standalone formatted numbers (e.g. "1 299 ₽" or "299.00")
    cleaned = re.sub(r"(?<=\d)\s+(?=\d{3}\b)", "", s)
    matches = re.findall(r"\d+(?:[.,]\d{1,2})?", cleaned)
    if not matches:
        return None, currency
    # Ignore percentage numbers like "75%"
    for m in matches:
        idx = cleaned.find(m)
        tail = cleaned[idx + len(m) : idx + len(m) + 3]
        if "%" in tail:
            continue
        try:
            val = float(m.replace(",", "."))
            if val > 0:
                return val, currency
        except ValueError:
            continue
    return None, currency


def parse_discount(text: str | None) -> int | None:
    if not text:
        return None
    m = re.search(r"-\s*(\d{1,2})\s*%", text)
    if not m:
        return None
    return -abs(int(m.group(1)))
