import test from 'node:test';
import assert from 'node:assert/strict';
import { currencyRate, rubToCurrency, currencyToRub, formatMoney, formatMoneyDelta, formatCurrencyRate } from '../src/lib/money.js';

const rates = { UAH: 2, USD: 80, EUR: 90, KZT: 0.2, CHF: 100 };

test('converts RUB to all display currencies and preserves the stored amount on round trips', () => {
  for (const code of ['RUB', 'UAH', 'USD', 'EUR', 'KZT', 'CHF']) {
    const converted = rubToCurrency(1800, code, rates);
    assert.ok(Math.abs(currencyToRub(converted, code, rates) - 1800) < 1e-9);
  }
  assert.equal(rubToCurrency(1800, 'UAH', rates), 900);
  assert.equal(currencyToRub(900, 'UAH', rates), 1800);
  assert.equal(currencyRate('RUR'), 1);
});

test('missing or invalid prices and rates never become zero or mislabeled RUB', () => {
  for (const value of [null, undefined, '', NaN, Infinity, 'invalid']) {
    assert.equal(formatMoney(value, 'UAH', rates), '—');
    assert.equal(currencyToRub(value, 'UAH', rates), null);
  }
  for (const rate of [undefined, 0, -1, NaN, Infinity, 'invalid']) {
    assert.equal(rubToCurrency(10, 'UAH', { UAH: rate }), null);
    assert.equal(formatMoney(10, 'UAH', { UAH: rate }), '—');
  }
  assert.equal(formatMoney(0, 'UAH', rates), '0 ₴');
});

test('formats fractional prices and signed savings without negative zero', () => {
  assert.equal(formatMoney(1801, 'UAH', rates), '900,5 ₴');
  assert.equal(formatMoney(1801, 'USD', rates), '22,51 $');
  assert.equal(formatMoney(1801, 'CHF', rates), '18,01 CHF');
  assert.equal(formatMoneyDelta(-200, 'UAH', rates), '−100 ₴');
  assert.equal(formatMoneyDelta(200, 'UAH', rates), '+100 ₴');
  assert.equal(formatMoneyDelta(-0.001, 'UAH', rates), '0 ₴');
  assert.equal(formatMoney(-0.001, 'UAH', rates), '0 ₴');
});

test('cross rates use the selected currency, including RUB and per-offer fallback', () => {
  assert.equal(formatCurrencyRate('USD', 'UAH', rates), '1 $ = 40 ₴');
  assert.equal(formatCurrencyRate('RUB', 'UAH', rates), '1 ₽ = 0,5 ₴');
  assert.equal(formatCurrencyRate('UAH', 'USD', rates), '1 ₴ = 0,025 $');
  assert.equal(formatCurrencyRate('UAH', 'UAH', rates), '');
  assert.equal(formatCurrencyRate('USD', 'UAH', { UAH: 2 }, false, 10, 800), '1 $ = 40 ₴');
  assert.equal(formatCurrencyRate('USD', 'UAH', {}), '');
});
