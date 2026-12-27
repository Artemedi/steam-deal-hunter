import { CURR_SYM } from './api.js';
import { currencyRate, rubToCurrency, currencyToRub, formatMoney, formatMoneyDelta, formatCurrencyRate } from './money.js';

export const DISPLAY_CURRENCIES = ['UAH', 'USD', 'EUR', 'RUB', 'KZT', 'TRY', 'PLN', 'GBP', 'CHF'];

function savedCurrency() {
  try {
    const code = localStorage.getItem('sdh_display_currency');
    return DISPLAY_CURRENCIES.includes(code) ? code : 'RUB';
  } catch {
    return 'RUB';
  }
}

export const displayCurrency = $state({ code: savedCurrency(), rates: {} });
export const displaySymbol = () => CURR_SYM[displayCurrency.code] || displayCurrency.code;
export const hasCurrencyRate = (code) => currencyRate(code, displayCurrency.rates) !== null;
export const fmtMoney = (value) => formatMoney(value, displayCurrency.code, displayCurrency.rates);
export const fmtDelta = (value) => formatMoneyDelta(value, displayCurrency.code, displayCurrency.rates);
export const toDisplayMoney = (value) => rubToCurrency(value, displayCurrency.code, displayCurrency.rates);
export const toStoredMoney = (value) => currencyToRub(value, displayCurrency.code, displayCurrency.rates);
export const formatDisplayRate = (code, rates = displayCurrency.rates, compact = false, native = null, rub = null) =>
  formatCurrencyRate(code, displayCurrency.code, rates, compact, native, rub);
