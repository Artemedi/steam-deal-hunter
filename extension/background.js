/* Isolated background worker for Steam Deal Hunter Companion (Chromium + Firefox MV3).
 * Security invariant: ONLY this worker reads `extToken` from storage and calls 127.0.0.1.
 * Content scripts on store.steampowered.com NEVER receive the pairing token.
 */
'use strict';

const ext = globalThis.browser ?? globalThis.chrome;

const DEFAULT_CFG = {
  port: 8765,
  token: '',
  autoSearchFast: false,
  hideWhenOffline: false,
};

function clampPort(raw) {
  const n = Number(raw);
  return Number.isInteger(n) && n >= 1024 && n <= 65535 ? n : 8765;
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

async function loadConfig() {
  const res = await ext.storage.local.get(DEFAULT_CFG);
  return {
    port: clampPort(res.port),
    token: String(res.token || '').trim(),
    autoSearchFast: Boolean(res.autoSearchFast),
    hideWhenOffline: Boolean(res.hideWhenOffline),
  };
}

function sanitizeSummary(summary) {
  if (!summary || typeof summary !== 'object') return null;
  const cleanOffer = (o) => {
    if (!o || typeof o !== 'object') return null;
    return {
      title: String(o.title || ''),
      source: String(o.source || ''),
      source_name: String(o.source_name || ''),
      price_rub: typeof o.price_rub === 'number' ? o.price_rub : null,
      native_price: typeof o.native_price === 'number' ? o.native_price : null,
      native_currency: String(o.native_currency || ''),
      url: safeHttpUrl(o.url),
      delivery_type: String(o.delivery_type || ''),
      edition_tier: String(o.edition_tier || ''),
      region_tag: String(o.region_tag || ''),
      vs_steam_rub: typeof o.vs_steam_rub === 'number' ? o.vs_steam_rub : null,
      vs_steam_pct: typeof o.vs_steam_pct === 'number' ? o.vs_steam_pct : null,
      price_anomaly: Boolean(o.price_anomaly),
    };
  };
  return {
    query: String(summary.query || ''),
    steam_app_id: typeof summary.steam_app_id === 'number' ? summary.steam_app_id : null,
    effective_matcher: String(summary.effective_matcher || ''),
    best_offer: cleanOffer(summary.best_offer),
    top_offers: Array.isArray(summary.top_offers)
      ? summary.top_offers.map(cleanOffer).filter(Boolean).slice(0, 3)
      : [],
    steam_baseline: summary.steam_baseline || null,
    steam_regional: Array.isArray(summary.steam_regional)
      ? summary.steam_regional.slice(0, 6)
      : [],
    checked_at: summary.checked_at || null,
  };
}

async function sdhFetch(path, { method = 'GET', body = null, portOverride = null, tokenOverride = null, timeoutMs = 20000 } = {}) {
  const cfg = await loadConfig();
  const port = portOverride ? clampPort(portOverride) : cfg.port;
  const token = tokenOverride !== null ? String(tokenOverride).trim() : cfg.token;

  if (!token) {
    return { ok: false, code: 'NO_TOKEN', error: 'Укажите токен сопряжения в настройках расширения.' };
  }

  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const headers = {
      Authorization: `Bearer ${token}`,
      'X-SDH-Client': '1',
    };
    let payload;
    if (body !== null) {
      headers['Content-Type'] = 'application/json';
      payload = JSON.stringify(body);
    }
    const resp = await fetch(`http://127.0.0.1:${port}${path}`, {
      method,
      headers,
      body: payload,
      signal: ctrl.signal,
    });
    let data = null;
    try {
      data = await resp.json();
    } catch {
      data = null;
    }
    if (!resp.ok) {
      const code =
        resp.status === 401
          ? 'BAD_TOKEN'
          : resp.status === 403
            ? 'DISABLED'
            : `HTTP_${resp.status}`;
      return {
        ok: false,
        code,
        status: resp.status,
        error: (data && data.detail) || `HTTP ${resp.status}`,
      };
    }
    return { ok: true, port, data };
  } catch (err) {
    return {
      ok: false,
      code: err?.name === 'AbortError' ? 'TIMEOUT' : 'OFFLINE',
      error: err?.name === 'AbortError' ? 'Таймаут ответа локального SDH.' : 'Локальный SDH не запущен.',
    };
  } finally {
    clearTimeout(timer);
  }
}

async function handleMessage(msg) {
  if (!msg || typeof msg !== 'object') return { ok: false, error: 'Invalid message' };

  if (msg.type === 'SDH_PING') {
    const res = await sdhFetch('/api/ext/ping', {
      portOverride: msg.port,
      tokenOverride: msg.token !== undefined ? msg.token : null,
      timeoutMs: 3500,
    });
    return res;
  }

  if (msg.type === 'SDH_SCAN_PORT') {
    const token = msg.token !== undefined ? msg.token : null;
    for (let p = 8765; p <= 8770; p += 1) {
      const res = await sdhFetch('/api/ext/ping', {
        portOverride: p,
        tokenOverride: token,
        timeoutMs: 1200,
      });
      if (res.ok || res.code === 'BAD_TOKEN' || res.code === 'DISABLED') {
        return { ok: true, foundPort: p, ping: res };
      }
    }
    return { ok: false, code: 'OFFLINE', error: 'Локальный SDH не найден на портах 8765–8770.' };
  }

  if (msg.type === 'SDH_LOOKUP') {
    const cfg = await loadConfig();
    const qs = new URLSearchParams();
    if (msg.appId) qs.set('app_id', String(msg.appId));
    if (msg.query) qs.set('query', String(msg.query));
    const res = await sdhFetch(`/api/ext/lookup?${qs.toString()}`, { timeoutMs: 4000 });
    if (!res.ok) {
      return {
        ...res,
        hideWhenOffline: cfg.hideWhenOffline,
        appUrl: `http://127.0.0.1:${cfg.port}/?q=${encodeURIComponent(String(msg.query || ''))}`,
      };
    }
    return {
      ok: true,
      port: cfg.port,
      autoSearchFast: cfg.autoSearchFast,
      hideWhenOffline: cfg.hideWhenOffline,
      appUrl: `http://127.0.0.1:${cfg.port}/?q=${encodeURIComponent(String(msg.query || ''))}`,
      cached: Boolean(res.data.cached),
      in_wishlist: Boolean(res.data.in_wishlist),
      wishlist_item: res.data.wishlist_item
        ? { ...res.data.wishlist_item, last_best_url: safeHttpUrl(res.data.wishlist_item.last_best_url) }
        : null,
      summary: sanitizeSummary(res.data.summary),
      active_account: res.data.active_account || null,
    };
  }

  if (msg.type === 'SDH_SEARCH') {
    const cfg = await loadConfig();
    const res = await sdhFetch('/api/ext/search', {
      method: 'POST',
      body: {
        query: String(msg.query || '').trim(),
        matcher_mode: msg.fastDeterministic ? 'deterministic' : undefined,
      },
      timeoutMs: 45000,
    });
    if (!res.ok) return res;
    return {
      ok: true,
      port: cfg.port,
      appUrl: `http://127.0.0.1:${cfg.port}/?q=${encodeURIComponent(String(msg.query || ''))}`,
      summary: sanitizeSummary(res.data.summary),
      active_account: res.data.active_account || null,
    };
  }

  if (msg.type === 'SDH_ADD_WISHLIST') {
    const res = await sdhFetch('/api/ext/wishlist', {
      method: 'POST',
      body: {
        query: String(msg.query || '').trim(),
        app_id: typeof msg.appId === 'number' ? msg.appId : undefined,
      },
      timeoutMs: 5000,
    });
    return res;
  }

  return { ok: false, error: 'Unknown message type' };
}

ext.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  handleMessage(msg)
    .then(sendResponse)
    .catch((err) => sendResponse({ ok: false, error: String(err?.message || err) }));
  return true;
});
