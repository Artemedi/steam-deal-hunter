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

  function classifyOfferPrice(offer, steamBaseline) {
    if (!offer || typeof offer !== 'object') {
      return { tone: 'neutral', label: '', shortLabel: '', diffRub: null, diffPct: null };
    }
    if (offer.source === 'steam_official') {
      return { tone: 'steam', label: 'Офиц. Steam', shortLabel: 'Steam', diffRub: 0, diffPct: 0 };
    }

    const basePrice =
      steamBaseline && typeof steamBaseline.price_rub === 'number' && Number.isFinite(steamBaseline.price_rub)
        ? steamBaseline.price_rub
        : null;

    let diffRub = null;
    let diffPct = null;

    if (typeof offer.vs_steam_rub === 'number' && Number.isFinite(offer.vs_steam_rub)) {
      diffRub = offer.vs_steam_rub;
      if (typeof offer.vs_steam_pct === 'number' && Number.isFinite(offer.vs_steam_pct)) {
        diffPct = offer.vs_steam_pct;
      } else if (basePrice !== null && basePrice > 0) {
        diffPct = (diffRub / basePrice) * 100;
      }
    } else if (
      typeof offer.price_rub === 'number' &&
      Number.isFinite(offer.price_rub) &&
      basePrice !== null &&
      basePrice > 0
    ) {
      diffRub = offer.price_rub - basePrice;
      diffPct = (diffRub / basePrice) * 100;
    }

    if (diffRub === null) {
      return { tone: 'neutral', label: '', shortLabel: '', diffRub: null, diffPct: null };
    }

    if (diffRub < -1) {
      const pct = diffPct !== null ? Math.round(Math.abs(diffPct)) : 0;
      const rub = Math.round(Math.abs(diffRub)).toLocaleString('ru-RU');
      const shortLabel = pct > 0 ? `−${pct}%` : `−${rub} ₽`;
      return {
        tone: 'cheaper',
        label: `${shortLabel} к Steam`,
        shortLabel,
        diffRub,
        diffPct,
      };
    }

    if (diffRub > 1) {
      const pct = diffPct !== null ? Math.round(Math.abs(diffPct)) : 0;
      const rub = Math.round(Math.abs(diffRub)).toLocaleString('ru-RU');
      const shortLabel = pct > 0 ? `+${pct}%` : `+${rub} ₽`;
      return {
        tone: 'pricier',
        label: `${shortLabel} к Steam`,
        shortLabel,
        diffRub,
        diffPct,
      };
    }

    return {
      tone: 'same',
      label: '= цене Steam',
      shortLabel: '= Steam',
      diffRub,
      diffPct: 0,
    };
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
    classifyOfferPrice,
    DELIVERY_LABELS,
    REGION_LABELS,
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = api;
  } else {
    root.SDHShared = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : window);
