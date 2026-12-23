<script>
  import {
    fmtRub,
    fmtNative,
    formatFxUnitRate,
    safeExternalUrl,
    REGION_LABELS,
  } from './api.js';

  let {
    searchResult = null,
    fxRates = {},
    onSelectTab = () => {},
  } = $props();

  let collapsed = $state(true);
  let effectiveFx = $derived(
    searchResult?.fx_rates && Object.keys(searchResult.fx_rates).length
      ? searchResult.fx_rates
      : fxRates
  );
  let accountOnly = $derived(searchResult?.search_mode === 'account_only');
  let accountSteamRegion = $derived(
    (searchResult?.steam_baseline?.region || searchResult?.account?.region || 'RU').toUpperCase()
  );

  let bars = $derived.by(() => {
    if (!searchResult) return [];
    const items = [];

    if (accountOnly) {
      const seenSources = new Set();
      for (const e of searchResult.account_offers || []) {
        const o = e?.offer;
        if (!o || o.source === 'steam_official' || o.price_rub === null || o.price_rub === undefined) continue;
        if (seenSources.has(o.source)) continue;
        seenSources.add(o.source);
        const isDeluxe = e.verdict?.edition_tier === 'expanded';
        items.push({
          id: `acc_store_${o.source}`,
          kindBadge: 'КЛЮЧ/ГИФТ',
          label: o.source_name || o.source,
          sub: `Для вашего аккаунта (${searchResult.account?.region || 'RU'})${isDeluxe ? ' · Deluxe' : ''}`,
          priceRub: o.price_rub,
          native: o.native_currency !== 'RUB' ? fmtNative(o.native_price, o.native_currency) : '',
          unitRate:
            o.native_currency !== 'RUB'
              ? formatFxUnitRate(o.native_currency, effectiveFx, true, o.native_price, o.price_rub)
              : '',
          tone: 'cyan',
          tab: 'account',
          url: safeExternalUrl(o.url),
        });
        if (seenSources.size >= 6) break;
      }
    } else {
      const bestThirdPartyAcc = (searchResult.account_offers || []).find(
        (e) => e.offer?.source !== 'steam_official' && e.offer?.price_rub !== null && e.offer?.price_rub !== undefined
      );
      if (bestThirdPartyAcc) {
        const o = bestThirdPartyAcc.offer;
        const isDeluxe = bestThirdPartyAcc.verdict?.edition_tier === 'expanded';
        items.push({
          id: 'acc_best_store',
          kindBadge: 'КЛЮЧ/ГИФТ',
          label: o.source_name || o.source,
          sub: `Для вашего аккаунта (${searchResult.account?.region || 'RU'})${isDeluxe ? ' · Deluxe' : ''}`,
          priceRub: o.price_rub,
          native: o.native_currency !== 'RUB' ? fmtNative(o.native_price, o.native_currency) : '',
          unitRate:
            o.native_currency !== 'RUB'
              ? formatFxUnitRate(o.native_currency, effectiveFx, true, o.native_price, o.price_rub)
              : '',
          tone: 'cyan',
          tab: 'account',
          url: safeExternalUrl(o.url),
        });
      }

      const bestThirdPartyOther = (searchResult.other_region_offers || []).find(
        (e) => e.offer?.source !== 'steam_official' && e.offer?.price_rub !== null && e.offer?.price_rub !== undefined
      );
      if (bestThirdPartyOther) {
        const o = bestThirdPartyOther.offer;
        const rLab =
          REGION_LABELS[bestThirdPartyOther.verdict?.region_tag] ||
          bestThirdPartyOther.verdict?.region_tag ||
          'Global';
        const isDeluxe = bestThirdPartyOther.verdict?.edition_tier === 'expanded';
        items.push({
          id: 'other_best_store',
          kindBadge: 'ДРУГОЙ РЕГ.',
          label: o.source_name || o.source,
          sub: `Маркетплейс (${rLab})${isDeluxe ? ' · Deluxe' : ''}`,
          priceRub: o.price_rub,
          native: o.native_currency !== 'RUB' ? fmtNative(o.native_price, o.native_currency) : '',
          unitRate:
            o.native_currency !== 'RUB'
              ? formatFxUnitRate(o.native_currency, effectiveFx, true, o.native_price, o.price_rub)
              : '',
          tone: 'ok',
          tab: 'other',
          url: safeExternalUrl(o.url),
        });
      }
    }

    for (const sr of searchResult.steam_regional || []) {
      if (sr.available && sr.price_rub !== null && sr.price_rub !== undefined) {
        if (accountOnly && (sr.region || '').toUpperCase() !== accountSteamRegion) continue;
        items.push({
          id: `steam_${sr.region}`,
          kindBadge: 'STEAM',
          label: `Steam ${sr.region} (${REGION_LABELS[sr.region] || sr.region})`,
          sub: sr.discount_percent ? `Офиц. −${Math.abs(sr.discount_percent)}%` : 'Офиц. витрина',
          priceRub: sr.price_rub,
          native: sr.currency !== 'RUB' ? fmtNative(sr.native_price, sr.currency) : '',
          unitRate:
            sr.currency !== 'RUB'
              ? formatFxUnitRate(sr.currency, effectiveFx, true, sr.native_price, sr.price_rub)
              : '',
          tone: sr.region === searchResult.account?.region ? 'amber' : 'slate',
          tab: 'steam',
          url: safeExternalUrl(sr.url),
          isBaseline: sr.region === (searchResult?.steam_baseline?.region || searchResult.account?.region),
        });
      }
    }

    return items.sort((a, b) => a.priceRub - b.priceRub);
  });

  let maxPrice = $derived(bars.length ? Math.max(...bars.map((b) => b.priceRub), 1) : 1);
  let minPrice = $derived(bars.length ? Math.min(...bars.map((b) => b.priceRub)) : 0);

  let baselineRow = $derived(
    accountOnly
      ? searchResult?.steam_baseline?.account_region_price || null
      : searchResult?.steam_baseline?.account_region_price ||
          searchResult?.steam_baseline?.cheapest_steam_price ||
          null
  );
  let baselineSteam = $derived(
    baselineRow && baselineRow.price_rub !== null && baselineRow.price_rub !== undefined
      ? baselineRow.price_rub
      : null
  );
  let baselineRegionLabel = $derived(baselineRow?.region || searchResult?.steam_baseline?.region || '');

  let baseLineX = $derived(
    baselineSteam !== null && baselineSteam > 0 && baselineSteam <= maxPrice
      ? Math.min(99.5, Math.max(1, (baselineSteam / maxPrice) * 100))
      : null
  );

  let enrichedBars = $derived(
    bars.map((b) => ({
      ...b,
      widthPct: Math.max(4, Math.round((b.priceRub / maxPrice) * 100)),
      vsBasePct:
        baselineSteam !== null && baselineSteam > 0
          ? Math.round(((b.priceRub - baselineSteam) / baselineSteam) * 100)
          : null,
    }))
  );

  function barFill(tone) {
    if (tone === 'cyan') return 'var(--accent)';
    if (tone === 'ok') return 'var(--ok)';
    if (tone === 'amber') return 'var(--amber)';
    return 'color-mix(in srgb, var(--muted) 58%, transparent)';
  }
</script>

{#if bars.length > 0}
  <section class="ed-card p-4 flex flex-col gap-3">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex flex-col gap-0.5">
        <div class="flex flex-wrap items-center gap-2">
          <span class="inline-block w-2 h-2 rounded-full" style="background: var(--accent)"></span>
          <h3 class="text-xs font-bold uppercase tracking-wider" style="color: var(--fg)">
            {accountOnly
              ? `Шкала выгоды: маркетплейсы vs Steam (${accountSteamRegion})`
              : 'Шкала выгоды: маркетплейсы vs официальные регионы Steam'}
          </h3>
          {#if bars.length >= 2}
            <span
              class="text-[11px] font-mono tabular px-2 py-0.5 rounded"
              style="background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd)"
            >
              Разница min/max: {fmtRub(maxPrice - minPrice)}
            </span>
          {/if}
        </div>
        <p class="text-[11.5px]" style="color: var(--muted)">
          Все цены переведены в рубли по курсу ЦБ РФ. Нажмите на карточку, чтобы переключить таблицу ниже, или <code>↗</code> для перехода в магазин.
        </p>
      </div>

      <div class="flex items-center gap-2">
        {#if baselineSteam !== null}
          <span class="hidden sm:inline-flex items-center gap-1.5 text-[11px] font-mono px-2.5 py-1 rounded" style="background: var(--surface-2); color: var(--muted)">
            <span class="inline-block w-2.5 h-0.5" style="background: var(--amber)"></span>
            Эталон Steam {baselineRegionLabel}: {fmtRub(baselineSteam)}
          </span>
        {/if}
        <button
          type="button"
          class="ed-btn !py-1 !px-2.5 text-xs"
          onclick={() => (collapsed = !collapsed)}
        >
          {collapsed ? 'Показать шкалу ▼' : 'Свернуть ▲'}
        </button>
      </div>
    </div>

    {#if !collapsed}
      <div class="grid grid-cols-1 md:grid-cols-2 gap-2.5">
        {#each enrichedBars as b, idx (b.id)}
          <div
            class="rounded-lg p-2.5 transition-colors cursor-pointer radar-row {idx === 0 ? 'radar-row-min' : ''}"
            role="button"
            tabindex="0"
            onclick={() => onSelectTab(b.tab)}
            onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && onSelectTab(b.tab)}
          >
            <div class="flex items-start justify-between gap-2 text-xs mb-1.5">
              <div class="flex flex-col gap-0.5 min-w-0">
                <div class="flex items-center gap-1.5 min-w-0">
                  {#if idx === 0}
                    <span
                      class="px-1.5 py-0.5 rounded text-[10px] font-bold uppercase shrink-0"
                      style="background: var(--accent); color: var(--accent-ink)"
                    >
                      ВЫГОДНЕЕ ВСЕГО
                    </span>
                  {:else}
                    <span
                      class="px-1.5 py-0.5 rounded text-[10px] font-mono shrink-0"
                      style="background: var(--surface-3); color: var(--muted)"
                    >
                      {b.kindBadge}
                    </span>
                  {/if}
                  <span class="font-semibold truncate">{b.label}</span>
                </div>
                <div class="text-[11px] truncate" style="color: var(--muted)">
                  {b.sub}
                  {#if b.unitRate}
                    <span class="font-mono"> · {b.unitRate}</span>
                  {/if}
                </div>
              </div>

              <div class="flex items-center gap-2 shrink-0 font-mono tabular">
                <div class="text-right">
                  <div class="flex items-center justify-end gap-1.5">
                    {#if b.isBaseline}
                      <span class="text-[10px] px-1.5 py-0.2 rounded" style="background: var(--amber-soft); color: var(--amber)">
                        Эталон
                      </span>
                    {:else if b.vsBasePct !== null && b.vsBasePct !== 0}
                      <span
                        class="text-[11px] font-semibold"
                        style="color: {b.vsBasePct < 0 ? 'var(--ok)' : 'var(--rose)'}"
                      >
                        {b.vsBasePct > 0 ? `+${b.vsBasePct}%` : `${b.vsBasePct}%`}
                      </span>
                    {/if}
                    <span class="font-bold text-sm">{fmtRub(b.priceRub)}</span>
                  </div>
                  {#if b.native}
                    <div class="text-[11px]" style="color: var(--muted)">{b.native}</div>
                  {/if}
                </div>

                {#if b.url}
                  <a
                    href={b.url}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="ed-btn !py-1 !px-2 text-xs"
                    title="Открыть страницу в магазине"
                    onclick={(e) => e.stopPropagation()}
                  >
                    ↗
                  </a>
                {/if}
              </div>
            </div>

            <svg class="w-full h-2 block overflow-visible" viewBox="0 0 100 5" preserveAspectRatio="none" aria-hidden="true">
              <rect x="0" y="0" width="100" height="5" rx="2.5" fill="var(--surface-3)" />
              <rect x="0" y="0" width={b.widthPct} height="5" rx="2.5" fill={barFill(b.tone)} />
              {#if baseLineX !== null}
                <line
                  x1={baseLineX}
                  y1="-1"
                  x2={baseLineX}
                  y2="6"
                  stroke="var(--amber)"
                  stroke-width="0.85"
                  stroke-dasharray="1.5 1"
                />
              {/if}
            </svg>
          </div>
        {/each}
      </div>
    {/if}
  </section>
{/if}
