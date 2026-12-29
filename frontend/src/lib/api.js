export const PROVIDER_PRESETS = [
  { id: 'openrouter', label: 'OpenRouter (:free + все модели)', baseUrl: 'https://openrouter.ai/api/v1', needsKey: true, defaultModel: 'nvidia/nemotron-3.5-super-vl:free' },
  { id: 'groq', label: 'Groq (сверхбыстрый LPU)', baseUrl: 'https://api.groq.com/openai/v1', needsKey: true, defaultModel: 'llama-3.3-70b-versatile' },
  { id: 'deepseek', label: 'DeepSeek API', baseUrl: 'https://api.deepseek.com/v1', needsKey: true, defaultModel: 'deepseek-chat' },
  { id: 'openai', label: 'OpenAI', baseUrl: 'https://api.openai.com/v1', needsKey: true, defaultModel: 'gpt-4o-mini' },
  { id: 'gemini', label: 'Google Gemini (OpenAI-compat)', baseUrl: 'https://generativelanguage.googleapis.com/v1beta/openai', needsKey: true, defaultModel: 'gemini-2.5-flash' },
  { id: 'together', label: 'Together AI', baseUrl: 'https://api.together.xyz/v1', needsKey: true, defaultModel: 'meta-llama/Llama-3.3-70B-Instruct-Turbo' },
  { id: 'cerebras', label: 'Cerebras Inference', baseUrl: 'https://api.cerebras.ai/v1', needsKey: true, defaultModel: 'llama-3.3-70b' },
  { id: 'mistral', label: 'Mistral AI', baseUrl: 'https://api.mistral.ai/v1', needsKey: true, defaultModel: 'mistral-small-latest' },
  { id: 'ollama', label: 'Ollama (локально, без ключа)', baseUrl: 'http://127.0.0.1:11434/v1', needsKey: false, defaultModel: 'qwen2.5:7b' },
  { id: 'lmstudio', label: 'LM Studio (локально, без ключа)', baseUrl: 'http://127.0.0.1:1234/v1', needsKey: false, defaultModel: 'local-model' },
  { id: 'custom', label: 'Свой OpenAI-совместимый URL', baseUrl: '', needsKey: false, defaultModel: '' },
];

export const SUPPORTED_CURRENCIES = ['UAH', 'USD', 'EUR', 'RUB', 'KZT', 'TRY', 'PLN', 'GBP', 'CHF', 'BYN'];

export const CURR_SYM = {
  RUB: '₽',
  KZT: '₸',
  UAH: '₴',
  TRY: '₺',
  USD: '$',
  EUR: '€',
  GBP: '£',
  CHF: 'CHF',
  PLN: 'zł',
  BYN: 'Br',
  ARS: 'ARS$',
  BRL: 'R$',
};

export const REGION_TO_CURRENCY = {
  RU: 'RUB',
  KZ: 'KZT',
  UA: 'UAH',
  CIS: 'USD',
  TR: 'TRY',
  AR: 'USD',
  US: 'USD',
  EU: 'EUR',
  CH: 'CHF',
  UNKNOWN: 'USD',
  GLOBAL: 'USD',
};

export const REGION_LABELS = {
  RU: 'РФ',
  KZ: 'Казахстан',
  UA: 'Украина',
  CIS: 'СНГ',
  TR: 'Турция',
  AR: 'Аргентина',
  US: 'США',
  EU: 'Еврозона (витрина Германии)',
  CH: 'Швейцария',
  UNKNOWN: 'Неизвестен (только Global)',
  GLOBAL: 'Global (все регионы)',
  RU_CIS: 'РФ + СНГ',
  RU_ONLY: 'Только РФ',
  CIS_NO_RU: 'СНГ без РФ',
  KZ_ONLY: 'Только КЗ',
  UA_ONLY: 'Только УКР',
  TR_ONLY: 'Только Турция',
  OTHER: 'Другой',
};

export const CUSTOM_REGION_TAGS = [
  'RU_ONLY',
  'RU_CIS',
  'CIS_NO_RU',
  'KZ_ONLY',
  'UA_ONLY',
  'TR_ONLY',
  'GLOBAL',
];

export const DELIVERY_LABELS = {
  key: 'Ключ',
  gift: 'Гифт',
  account_offline: 'Аккаунт / Оффлайн',
  service: 'Услуга / Пополнение',
  other: 'Другое',
};

export const EDITION_LABELS = {
  standard: 'Standard',
  expanded: 'Deluxe / GOTY',
  dlc: 'DLC',
  other: 'Издание',
};

export const QUICK_GAMES = [
  'Cyberpunk 2077',
  'Against the Storm - Keepers of the Stone',
  'Elden Ring',
  'Terraria',
  'Helldivers 2',
  'Baldur’s Gate 3',
];

export function safeExternalUrl(raw) {
  const s = String(raw ?? '').trim();
  return /^https?:\/\//i.test(s) ? s : null;
}

export async function api(url, opts = {}) {
  const headers = { 'X-SDH-Client': '1', ...(opts.headers || {}) };
  let body = opts.body;
  if (body && typeof body === 'object' && !(body instanceof FormData)) {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(body);
  }
  const res = await fetch(url, { ...opts, headers, body });
  const text = await res.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { detail: text };
    }
  }
  if (!res.ok) {
    const msg = (data && (data.detail || data.error || data.message)) || `HTTP ${res.status}`;
    throw new Error(typeof msg === 'string' ? msg : JSON.stringify(msg));
  }
  return data;
}

export function fmtRub(val) {
  if (val === null || val === undefined || Number.isNaN(Number(val))) return '—';
  return `${Math.round(Number(val)).toLocaleString('ru-RU')} ₽`;
}

export function fmtNative(val, curr = 'RUB') {
  if (val === null || val === undefined || Number.isNaN(Number(val))) return '';
  const sym = CURR_SYM[curr] || curr;
  const num = Number(val);
  const formatted = Number.isInteger(num)
    ? num.toLocaleString('ru-RU')
    : num.toLocaleString('ru-RU', { minimumFractionDigits: 0, maximumFractionDigits: 2 });
  return `${formatted} ${sym}`;
}

export function formatFxUnitRate(code, fxRates = {}, compact = false, fallbackNative = null, fallbackRub = null) {
  const up = (code || '').toUpperCase().trim();
  if (!up || up === 'RUB' || up === 'RUR') return '';
  let rate = fxRates?.[up];
  if ((!rate || rate <= 0) && fallbackNative && fallbackRub && Number(fallbackNative) > 0) {
    rate = Number(fallbackRub) / Number(fallbackNative);
  }
  if (!rate || rate <= 0) return '';
  const sym = CURR_SYM[up] || up;

  if (rate < 1.0) {
    const r1 = rate.toLocaleString('ru-RU', {
      minimumFractionDigits: 2,
      maximumFractionDigits: compact ? 2 : 3,
    });
    return `1 ${sym} = ${r1} ₽`;
  }

  const rFmt = rate.toLocaleString('ru-RU', {
    minimumFractionDigits: rate >= 20 ? 1 : 2,
    maximumFractionDigits: 2,
  });
  return `1 ${sym} = ${rFmt} ₽`;
}

export function fmtRating(val) {
  if (val === null || val === undefined || Number.isNaN(Number(val))) return '';
  const n = Number(val);
  if (n >= 10) return Math.round(n).toLocaleString('ru-RU');
  return n.toLocaleString('ru-RU', { minimumFractionDigits: 0, maximumFractionDigits: 1 });
}

export function fmtDate(iso) {
  if (!iso) return '—';
  try {
    const d = new Date(iso);
    return d.toLocaleString('ru-RU', {
      day: '2-digit',
      month: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
    });
  } catch {
    return iso;
  }
}

export function isLocalProvider(providerId, baseUrl = '') {
  if (providerId === 'ollama' || providerId === 'lmstudio') return true;
  return /^https?:\/\/(127\.0\.0\.1|localhost)(:\d+)?/i.test(baseUrl || '');
}
