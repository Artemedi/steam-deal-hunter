<script>
  import { fmtRub, fmtNative, REGION_LABELS } from './api.js';

  let { searchResult = null, onSelectTab = () => {} } = $props();

  let bars = $derived.by(() => {
    if (!searchResult) return [];
    const items = [];

    // Pick best third-party marketplace offer for active account (avoid duplicating official Steam bars)
    const bestThirdPartyAcc = (searchResult.account_offers || []).find(
      (e) => e.offer?.source !== 'steam_official' && e.offer?.price_rub !== null && e.offer?.price_rub !== undefined
    );
    if (bestThirdPartyAcc) {
      const isDeluxe = bestThirdPartyAcc.verdict?.edition_tier === 'expanded';
      items.push({
        id: 'acc_best_store',
        label: `${bestThirdPartyAcc.offer.source_name || bestThirdPartyAcc.offer.source}`,
        sub: `Ваш аккаунт (${searchResult.account?.region || 'RU'})${isDeluxe ? ' · Deluxe' : ''}`,
        priceRub: bestThirdPartyAcc.offer.price_rub,
        native:
          bestThirdPartyAcc.offer.native_currency !== 'RUB'
            ? fmtNative(bestThirdPartyAcc.offer.native_price, bestThirdPartyAcc.offer.native_currency)
            : '',
        tone: 'cyan',
        tab: 'account',
      });
    }

    // Pick best third-party marketplace offer in other regions
    const bestThirdPartyOther = (searchResult.other_region_offers || []).find(
      (e) => e.offer?.source !== 'steam_official' && e.offer?.price_rub !== null && e.offer?.price_rub !== undefined
    );
    if (bestThirdPartyOther) {
      const rLab =
        REGION_LABELS[bestThirdPartyOther.verdict?.region_tag] ||
        bestThirdPartyOther.verdict?.region_tag ||
        'Global';
      const isDeluxe = bestThirdPartyOther.verdict?.edition_tier === 'expanded';
      items.push({
        id: 'other_best_store',
        label: `${bestThirdPartyOther.offer.source_name || bestThirdPartyOther.offer.source}`,
        sub: `Другой регион (${rLab})${isDeluxe ? ' · Deluxe' : ''}`,
        priceRub: bestThirdPartyOther.offer.price_rub,
        native:
          bestThirdPartyOther.offer.native_currency !== 'RUB'
            ? fmtNative(bestThirdPartyOther.offer.native_price, bestThirdPartyOther.offer.native_currency)
            : '',
        tone: 'ok',
        tab: 'other',
      });
    }

    for (const sr of searchResult.steam_regional || []) {
      if (sr.available && sr.price_rub !== null && sr.price_rub !== undefined) {
        items.push({
          id: `steam_${sr.region}`,
          label: `Steam ${sr.region}`,
          sub: sr.discount_percent ? `Офиц. витрина (−${Math.abs(sr.discount_percent)}%)` : 'Офиц. витрина',
          priceRub: sr.price_rub,
          native: sr.currency !== 'RUB' ? fmtNative(sr.native_price, sr.currency) : '',
          tone: sr.region === searchResult.account?.region ? 'amber' : 'slate',
          tab: 'steam',
        });
      }
    }

    return items.sort((a, b) => a.priceRub - b.priceRub);
  });

  let maxPrice = $derived(bars.length ? Math.max(...bars.map((b) => b.priceRub), 1) : 1);
  let minPrice = $derived(bars.length ? Math.min(...bars.map((b) => b.priceRub)) : 0);

  let baselineRow = $derived(
    searchResult?.steam_baseline?.account_region_price ||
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

<div class="ed-card p-4 flex flex-col gap-3">
  <div class="flex flex-wrap items-center justify-between gap-2">
    <div class="flex items-center gap-2">
      <span class="inline-block w-2 h-2 rounded-full" style="background: var(--accent)"></span>
      <h3 class="text-xs font-bold uppercase tracking-wider" style="color: var(--muted)">
        Сравнение цен // Магазины и регионы Steam
      </h3>
    </div>
    {#if bars.length >= 2}
      <span
        class="text-xs font-mono tabular px-2 py-0.5 rounded"
        style="background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd)"
      >
        Разброс: {fmtRub(maxPrice - minPrice)}
      </span>
    {/if}
  </div>

  {#if bars.length === 0}
    <div class="text-xs py-4 text-center" style="color: var(--muted)">
      Нет региональных данных для визуального сравнения.
    </div>
  {:else}
    <div class="flex flex-col gap-2">
      {#each enrichedBars as b, idx (b.id)}
        <div
          class="rounded-lg p-2.5 transition-colors cursor-pointer radar-row {idx === 0 ? 'radar-row-min' : ''}"
          role="button"
          tabindex="0"
          onclick={() => onSelectTab(b.tab)}
          onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && onSelectTab(b.tab)}
        >
          <div class="flex items-center justify-between gap-2 text-xs mb-1.5">
            <div class="flex items-center gap-2 min-w-0">
              {#if idx === 0}
                <span
                  class="px-1.5 py-0.5 rounded text-[10px] font-bold uppercase shrink-0"
                  style="background: var(--accent); color: var(--accent-ink)"
                >
                  MIN
                </span>
              {/if}
              <span class="font-semibold truncate">{b.label}</span>
              <span class="truncate hidden sm:inline" style="color: var(--muted)">· {b.sub}</span>
            </div>

            <div class="flex items-center gap-2 shrink-0 font-mono tabular">
              {#if b.native}
                <span class="text-[11px]" style="color: var(--muted)">({b.native})</span>
              {/if}
              {#if b.vsBasePct !== null && b.vsBasePct !== 0}
                <span
                  class="text-[11px] font-semibold"
                  style="color: {b.vsBasePct < 0 ? 'var(--ok)' : 'var(--rose)'}"
                >
                  {b.vsBasePct > 0 ? `+${b.vsBasePct}%` : `${b.vsBasePct}%`}
                </span>
              {/if}
              <span class="font-bold text-sm">{fmtRub(b.priceRub)}</span>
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

    {#if baselineSteam !== null}
      <div class="flex flex-wrap items-center justify-between gap-2 text-[11px]" style="color: var(--muted)">
        <span class="flex items-center gap-1.5">
          <span class="inline-block w-2.5 h-0.5" style="background: var(--amber)"></span>
          Пунктир — эталон Steam {baselineRegionLabel} ({fmtRub(baselineSteam)})
        </span>
        <span>Нажмите на строку для перехода к таблице</span>
      </div>
    {/if}
  {/if}
</div>
