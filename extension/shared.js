/* Pure shared helpers for Steam Deal Hunter browser extension (MV3 Chromium + Firefox). */
(function (root) {
  'use strict';

  function parseSteamAppId(urlStr) {
    const m = String(urlStr || '').match(/\/app\/(\d+)(?:\/|\?|#|$)/i);
    if (!m) return null;
    const id = Number(m[1]);
    return Number.isSafeInteger(id) && id > 0 ? id : null;
  }

  function cleanSteamTitle(raw) {
    return String(raw || '')
      .replace(/\s+on\s+Steam\s*$/i, '')
      .replace(/\s+в\s+Steam\s*$/i, '')
      .replace(/^Save\s+\d+%\s+on\s+/i, '')
      .replace(/^Сэкономьте\s+\d+%\s+при\s+покупке\s+/i, '')
      .replace(/\s+/g, ' ')
      .trim()
      .slice(0, 140);
  }

  function safeHttpUrl(raw) {
    const s = String(raw ?? '').trim();
    if (!/^https?:\/\//i.test(s)) return null;
    try {
      const u = new URL(s);
      return u.protocol === 'http:' || u.protocol === 'https:' ? u.href : null;
    } catch {
      return null;
    }
  }

  function clampPort(raw, fallback = 8765) {
    const n = Number(raw);
    if (!Number.isInteger(n) || n < 1024 || n > 65535) return fallback;
    return n;
  }

  function formatRub(val) {
    if (val === null || val === undefined || !Number.isFinite(Number(val))) return '—';
    return `${Math.round(Number(val)).toLocaleString('ru-RU')} ₽`;
  }

  const DELIVERY_LABELS = {
    key: 'Ключ',
    gift: 'Гифт',
    account_offline: 'Аккаунт',
    service: 'Услуга',
    other: 'Другое',
  };

  const REGION_LABELS = {
    RU: 'РФ',
    KZ: 'КЗ',
    UA: 'УКР',
    CIS: 'СНГ',
    TR: 'ТР',
    AR: 'АРГ',
    US: 'США',
    EU: 'ЕС',
    CH: 'Швейц.',
    GLOBAL: 'Global',
    RU_CIS: 'РФ + СНГ',
    RU_ONLY: 'Только РФ',
    CIS_NO_RU: 'СНГ без РФ',
    KZ_ONLY: 'Только КЗ',
    UA_ONLY: 'Только УКР',
    TR_ONLY: 'Только ТР',
    OTHER: 'Другой',
  };

  const api = {
    parseSteamAppId,
    cleanSteamTitle,
    safeHttpUrl,
    clampPort,
    formatRub,
    DELIVERY_LABELS,
    REGION_LABELS,
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = api;
  } else {
    root.SDHShared = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : window);
