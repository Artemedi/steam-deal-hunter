import { CURR_SYM } from './api.js';

// API/database amounts remain in RUB; these helpers only convert at the UI boundary.
export function currencyRate(code, rates = {}) {
  if (code === 'RUB' || code === 'RUR') return 1;
  const rate = Number(rates[code]);
  return Number.isFinite(rate) && rate > 0 ? rate : null;
}

export function rubToCurrency(value, code, rates = {}) {
  const rate = currencyRate(code, rates);
  if (value === null || value === undefined || value === '' || !Number.isFinite(Number(value)) || rate === null) return null;
  return Number(value) / rate;
}

export function currencyToRub(value, code, rates = {}) {
  const rate = currencyRate(code, rates);
  if (value === null || value === undefined || value === '' || !Number.isFinite(Number(value)) || rate === null) return null;
  return Number(value) * rate;
}

export function formatMoney(valueRub, code, rates = {}) {
  const value = rubToCurrency(valueRub, code, rates);
  if (value === null) return '—';
  const digits = code === 'RUB' ? 0 : 2;
  const rounded = Number(value.toFixed(digits));
  return `${(Object.is(rounded, -0) ? 0 : rounded).toLocaleString('ru-RU', { maximumFractionDigits: digits })} ${CURR_SYM[code] || code}`;
}

export function formatMoneyDelta(valueRub, code, rates = {}) {
  const value = rubToCurrency(valueRub, code, rates);
  if (value === null) return '—';
  const rounded = Number(value.toFixed(code === 'RUB' ? 0 : 2));
  const sign = rounded < 0 ? '−' : rounded > 0 ? '+' : '';
  return `${sign}${formatMoney(Math.abs(Number(valueRub)), code, rates)}`;
}

export function formatCurrencyRate(source, target, rates = {}, compact = false, native = null, rub = null) {
  const code = (source || '').toUpperCase().trim().replace(/^RUR$/, 'RUB');
  if (!code || code === target) return '';
  let sourceRate = currencyRate(code, rates);
  if (sourceRate === null && Number(native) > 0 && Number(rub) > 0) sourceRate = Number(rub) / Number(native);
  const targetRate = currencyRate(target, rates);
  if (sourceRate === null || targetRate === null) return '';
  const rate = (sourceRate / targetRate).toLocaleString('ru-RU', { maximumFractionDigits: compact ? 2 : 4 });
  return `1 ${CURR_SYM[code] || code} = ${rate} ${CURR_SYM[target] || target}`;
}
