<script>
  import { displayCurrency, fmtMoney, fmtDelta, formatDisplayRate } from './money.svelte.js';
  import {
    fmtNative,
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

  // 5 dual-half capsule blocks (= 10 half-segments); Steam baseline is anchored at EXACTLY 3 full blocks (6 half-segments)
  const BLOCK_COUNT = 5;
  const TOTAL_HALVES = BLOCK_COUNT * 2;
  const BASELINE_HALVES = 6;

  let baselineRow = $derived(
    searchResult?.steam_baseline?.account_region_price ||
      searchResult?.steam_baseline?.cheapest_steam_price ||
      null
  );
  let baselineSteam = $derived(
    baselineRow && baselineRow.price_rub !== null && baselineRow.price_rub !== undefined
      ? Number(baselineRow.price_rub)
      : null
  );

  let rows = $derived.by(() => {
    if (!searchResult) return [];
    const items = [];

    // Best offer per marketplace source compatible with account
    const seenSources = new Set();
    for (const e of searchResult.account_offers || []) {
      const o = e?.offer;
      if (!o || o.source === 'steam_official' || e.price_anomaly || o.price_rub === null || o.price_rub === undefined) continue;
      if (seenSources.has(o.source)) continue;
      seenSources.add(o.source);
      const isDeluxe = e.verdict?.edition_tier === 'expanded';
      items.push({
        id: `acc_store_${o.source}`,
        kindBadge: isDeluxe ? 'DELUXE' : 'КЛЮЧ/ГИФТ',
        label: o.source_name || o.source,
        sub: o.seller ? `${o.seller} · ${REGION_LABELS[e.verdict?.region_tag] || e.verdict?.region_tag}` : (REGION_LABELS[e.verdict?.region_tag] || ''),
        priceRub: Number(o.price_rub),
        native: o.native_currency !== displayCurrency.code ? fmtNative(o.native_price, o.native_currency) : '',
        unitRate:
          o.native_currency !== displayCurrency.code
            ? formatDisplayRate(o.native_currency, effectiveFx, true, o.native_price, o.price_rub)
            : '',
        isBaseline: false,
        tab: 'account',
        url: safeExternalUrl(o.url),
      });
      if (seenSources.size >= 4) break;
    }

    // Best third-party offer in another region (only when compare_all / custom_regions)
    if (!accountOnly) {
      const bestOther = (searchResult.other_region_offers || []).find(
        (e) => e.offer?.source !== 'steam_official' && !e.price_anomaly && e.offer?.price_rub !== null && e.offer?.price_rub !== undefined
      );
      if (bestOther) {
        const o = bestOther.offer;
        items.push({
          id: 'other_best_store',
          kindBadge: 'ДРУГОЙ РЕГ.',
          label: o.source_name || o.source,
          sub: REGION_LABELS[bestOther.verdict?.region_tag] || bestOther.verdict?.region_tag || 'Global',
          priceRub: Number(o.price_rub),
          native: o.native_currency !== displayCurrency.code ? fmtNative(o.native_price, o.native_currency) : '',
          unitRate:
            o.native_currency !== displayCurrency.code
              ? formatDisplayRate(o.native_currency, effectiveFx, true, o.native_price, o.price_rub)
              : '',
          isBaseline: false,
          tab: 'other',
          url: safeExternalUrl(o.url),
        });
      }
    }

    // Official Steam regional prices
    const anchorRegion = (baselineRow?.region || accountSteamRegion || '').toUpperCase();
    for (const sr of searchResult.steam_regional || []) {
      if (sr.available && sr.price_rub !== null && sr.price_rub !== undefined) {
        const srReg = (sr.region || '').toUpperCase();
        const isAccReg = srReg === accountSteamRegion;
        const isAnchor = srReg === anchorRegion;
        if (accountOnly && !isAccReg && !isAnchor) continue;
        items.push({
          id: `steam_${sr.region}`,
          kindBadge: 'STEAM',
          label: `Steam ${sr.region} (${REGION_LABELS[sr.region] || sr.region})`,
          sub: sr.discount_percent ? `Офиц. −${Math.abs(sr.discount_percent)}%` : 'Офиц. витрина',
          priceRub: Number(sr.price_rub),
          native: sr.currency !== displayCurrency.code ? fmtNative(sr.native_price, sr.currency) : '',
          unitRate:
            sr.currency !== displayCurrency.code
              ? formatDisplayRate(sr.currency, effectiveFx, true, sr.native_price, sr.price_rub)
              : '',
          isBaseline: isAnchor,
          baselineLabel: isAccReg ? 'База Steam' : `Эталон ${srReg}`,
          tab: 'steam',
          url: safeExternalUrl(sr.url),
        });
      }
    }

    items.sort((a, b) => a.priceRub - b.priceRub);

    const ref = baselineSteam && baselineSteam > 0 ? baselineSteam : (items[0]?.priceRub || 1);
    return items.map((item) => {
      const ratio = item.priceRub / ref;
      const halves = item.isBaseline
        ? BASELINE_HALVES
        : Math.max(1, Math.min(TOTAL_HALVES, Math.round(ratio * BASELINE_HALVES)));
      const diffRub = baselineSteam && baselineSteam > 0 ? (item.priceRub - baselineSteam) : null;
      const diffPct = baselineSteam && baselineSteam > 0 ? Math.round(((item.priceRub - baselineSteam) / baselineSteam) * 100) : null;
      const mood = item.isBaseline ? 'base' : (diffRub !== null && diffRub < -1 ? 'ok' : diffRub !== null && diffRub > 1 ? 'bad' : 'base');
      return { ...item, halves, diffRub, diffPct, mood };
    });
  });

  function halfBg(row, halfIdx) {
    if (halfIdx > row.halves) return 'var(--surface-3)';
    if (row.mood === 'ok') return 'var(--ok)';
    if (row.mood === 'base') return 'var(--accent)';
    return halfIdx <= BASELINE_HALVES ? 'color-mix(in srgb, var(--accent) 52%, transparent)' : 'var(--rose)';
  }
</script>

{#if rows.length > 0}
  <section class="ed-card p-4 flex flex-col gap-3">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex flex-col gap-0.5">
        <div class="flex flex-wrap items-center gap-2">
          <span class="inline-block w-2 h-2 rounded-full" style="background: var(--accent)"></span>
          <h3 class="text-xs font-bold uppercase tracking-wider" style="color: var(--fg)">
            Сегментная шкала цен (1 столбец · 3 блока = База Steam)
          </h3>
        </div>
        <p class="text-[11.5px]" style="color: var(--muted)">
          Каждый блок разделён пополам (1 полусегмент ≈ 16,7% цены Steam). Вертикальный маркер Базы Steam проходит сквозь все строки.
        </p>
      </div>

      <button
        type="button"
        class="ed-btn !py-1 !px-2.5 text-xs"
        onclick={() => (collapsed = !collapsed)}
      >
        {collapsed ? 'Показать шкалу ▼' : 'Свернуть ▲'}
      </button>
    </div>

    {#if !collapsed}
      <div class="flex flex-col gap-2">
        {#each rows as r (r.id)}
          <div
            class="rounded-lg p-2.5 transition-colors cursor-pointer radar-row"
            style={r.isBaseline ? 'background: var(--surface-2); border-color: var(--accent-bd);' : ''}
            role="button"
            tabindex="0"
            onclick={() => onSelectTab(r.tab)}
            onkeydown={(e) => {
              if (e.target !== e.currentTarget) return;
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                onSelectTab(r.tab);
              }
            }}
          >
            <div class="flex flex-wrap items-center justify-between gap-2 text-xs mb-2">
              <div class="flex items-center gap-2 min-w-0">
                <span
                  class="px-2 py-0.5 rounded-full text-[10px] font-mono font-semibold shrink-0"
                  style={r.isBaseline || r.kindBadge === 'DELUXE'
                    ? 'background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd);'
                    : 'background: var(--surface-3); color: var(--muted); border: 1px solid var(--border);'}
                >
                  {r.kindBadge}
                </span>
                <span class="font-semibold truncate">{r.label}</span>
                {#if r.sub}
                  <span class="text-[11px] truncate hidden sm:inline" style="color: var(--muted)">
                    {r.sub}{r.unitRate ? ` · ${r.unitRate}` : ''}
                  </span>
                {/if}
              </div>

              <div class="flex items-center gap-2 font-mono tabular shrink-0">
                {#if r.isBaseline}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-bold"
                    style="background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd);"
                  >
                    {r.baselineLabel || 'База Steam'}
                  </span>
                {:else if r.diffRub !== null && r.diffPct !== null && Math.abs(r.diffRub) > 1}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-bold"
                    style={r.diffRub < 0
                      ? 'background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);'
                      : 'background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);'}
                  >
                    {fmtDelta(r.diffRub)} ({r.diffPct > 0 ? '+' : ''}{r.diffPct}%)
                  </span>
                {/if}
                <span
                  class="font-extrabold text-sm"
                  style="color: {r.mood === 'ok' ? 'var(--ok)' : r.mood === 'bad' ? 'var(--rose)' : 'var(--accent-text)'}"
                >
                  {fmtMoney(r.priceRub)}
                </span>
                {#if r.url}
                  <a
                    href={r.url}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="ed-btn !py-0.5 !px-2 text-xs"
                    title="Открыть в магазине"
                    onclick={(e) => e.stopPropagation()}
                  >
                    ↗
                  </a>
                {/if}
              </div>
            </div>

            <!-- Dual-half segmented capsule bar with continuous Steam baseline marker after block #3 -->
            <div class="flex items-center gap-1.5" aria-hidden="true">
              {#each [0, 1, 2, 3, 4] as bIdx (bIdx)}
                <div class="flex-1 flex items-center gap-[2px]">
                  <div
                    class="h-2.5 flex-1 rounded-l-full"
                    style="background: {halfBg(r, bIdx * 2 + 1)}"
                  ></div>
                  <div
                    class="h-2.5 flex-1 rounded-r-full"
                    style="background: {halfBg(r, bIdx * 2 + 2)}"
                  ></div>
                </div>
                {#if bIdx === 2}
                  <div
                    class="w-[2px] h-4 -my-0.5 rounded-full shrink-0 mx-0.5"
                    style="background: var(--accent)"
                    title="Маркер Базы Steam (3 блока)"
                  ></div>
                {/if}
              {/each}
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </section>
{/if}
