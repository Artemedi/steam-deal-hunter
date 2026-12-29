<script>
  import {
    DISPLAY_CURRENCIES,
    displayCurrency,
    fmtMoney,
    formatDisplayRate,
    hasCurrencyRate,
  } from './money.svelte.js';
  import { currencyRate } from './money.js';
  import { CURR_SYM, REGION_TO_CURRENCY } from './api.js';

  let {
    fxRates = {},
    fxSource = 'cbr',
    activeAccount = null,
    searchResult = null,
    loadingBoot = false,
    onChangeDisplayCurrency = () => {},
  } = $props();

  let selectedCode = $state('USD');
  let showCalc = $state(false);
  let calcAmount = $state('100');
  let lastSyncKey = '';

  // Collect currencies relevant to active account + current search regional prices + common currencies,
  // excluding the currently selected display currency (so RUB appears when displayCurrency is non-RUB).
  let currencyCodes = $derived.by(() => {
    const ordered = [];
    const dispCode = (displayCurrency.code || 'RUB').toUpperCase();
    const pushCode = (c) => {
      const up = (c || '').toUpperCase().trim().replace(/^RUR$/, 'RUB');
      if (up && up !== dispCode && currencyRate(up, fxRates) !== null && !ordered.includes(up)) {
        ordered.push(up);
      }
    };

    if (activeAccount?.currency) pushCode(activeAccount.currency);
    if (activeAccount?.region && REGION_TO_CURRENCY[activeAccount.region]) {
      pushCode(REGION_TO_CURRENCY[activeAccount.region]);
    }
    for (const sr of searchResult?.steam_regional || []) {
      if (sr.available && sr.currency) pushCode(sr.currency);
    }
    for (const c of ['USD', 'EUR', 'RUB', 'KZT', 'UAH', 'TRY']) {
      pushCode(c);
    }
    return ordered.slice(0, 6);
  });

  // Automatically switch displayed currency when user switches display currency or active Steam account,
  // or once FX rates arrive asynchronously.
  $effect(() => {
    const accId = activeAccount?.id ?? null;
    const dispCode = (displayCurrency.code || 'RUB').toUpperCase();
    const accCurr = (
      activeAccount?.currency && activeAccount.currency !== dispCode
        ? activeAccount.currency
        : REGION_TO_CURRENCY[activeAccount?.region] || ''
    ).toUpperCase();
    const syncKey = `${dispCode}:${accId}:${accCurr}:${currencyCodes.join(',')}`;
    if (syncKey !== lastSyncKey) {
      lastSyncKey = syncKey;
      if (accCurr && accCurr !== dispCode && currencyCodes.includes(accCurr)) {
        selectedCode = accCurr;
      } else if (!currencyCodes.includes(selectedCode) && currencyCodes.length > 0) {
        selectedCode = currencyCodes[0];
      }
    }
  });

  let activeRate = $derived(currencyRate(selectedCode, fxRates));
  let activeRateLabel = $derived(
    activeRate !== null ? formatDisplayRate(selectedCode, fxRates, false) : ''
  );
  let convertedRub = $derived.by(() => {
    if (activeRate === null) return null;
    const n = Number(String(calcAmount).replace(',', '.'));
    if (Number.isNaN(n) || n < 0) return null;
    return n * activeRate;
  });
</script>

<div class="flex flex-col gap-1.5 pt-1.5" style="border-top: 1px solid var(--border)">
  <div class="flex items-center justify-between gap-2">
    <label for="display-currency" class="text-[11px]" style="color: var(--muted)">
      Основная валюта:
    </label>
    <select
      id="display-currency"
      class="ed-input !py-0.5 !px-1.5 text-[11px] font-mono font-semibold !w-auto"
      value={displayCurrency.code}
      onchange={(event) => onChangeDisplayCurrency(event.currentTarget.value)}
    >
      {#each DISPLAY_CURRENCIES as code (code)}
        <option value={code} disabled={!hasCurrencyRate(code)}>{code}</option>
      {/each}
    </select>
  </div>
  {#if !loadingBoot && !hasCurrencyRate(displayCurrency.code)}
    <div class="text-[10.5px]" style="color: var(--amber)">
      Курс {displayCurrency.code} недоступен
    </div>
  {/if}

  {#if currencyCodes.length > 0}
    <div class="flex items-center justify-between gap-1 pt-1" style="border-top: 1px solid var(--border)">
      <span class="text-[11px]" style="color: var(--muted)">
        Курс валют ({fxSource === 'cbr' ? 'ЦБ РФ' : 'резерв'}):
      </span>
      <button
        type="button"
        class="text-[10.5px] font-mono cursor-pointer hover:underline"
        style="color: var(--accent-text)"
        onclick={() => (showCalc = !showCalc)}
        title="Пересчёт в основную валюту"
      >
        {showCalc ? 'Скрыть ×' : 'Калькулятор'}
      </button>
    </div>

    <!-- Switchable Currency Pills -->
    <div class="flex flex-wrap items-center gap-1">
      {#each currencyCodes as code (code)}
        <button
          type="button"
          class="px-1.5 py-0.5 rounded font-mono text-[10.5px] cursor-pointer transition-colors"
          style="background: {selectedCode === code ? 'var(--accent-soft)' : 'var(--surface-2)'}; color: {selectedCode === code ? 'var(--accent-text)' : 'var(--muted)'}; border: 1px solid {selectedCode === code ? 'var(--accent-bd)' : 'var(--border)'}"
          onclick={() => (selectedCode = code)}
        >
          {code}
        </button>
      {/each}
    </div>

    <!-- Equivalent in the selected display currency -->
    {#if activeRateLabel}
      <div class="font-mono tabular text-[11.5px] font-semibold px-2 py-1 rounded" style="background: var(--surface-2); color: var(--fg)">
        {activeRateLabel}
      </div>
    {/if}

    {#if showCalc && activeRate}
      <div class="flex items-center gap-1.5 pt-0.5 font-mono tabular text-xs">
        <input
          type="text"
          inputmode="decimal"
          class="ed-input !py-1 !px-2 w-20 text-xs font-mono tabular"
          bind:value={calcAmount}
          aria-label="Сумма в валюте"
        />
        <span class="text-[11px]" style="color: var(--muted)">{CURR_SYM[selectedCode] || selectedCode} =</span>
        <span class="font-bold text-xs" style="color: var(--ok)">
          {fmtMoney(convertedRub)}
        </span>
      </div>
    {/if}
  {/if}
</div>
