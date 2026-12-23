<script>
  import {
    fmtRub,
    fmtNative,
    fmtRating,
    formatFxUnitRate,
    safeExternalUrl,
    REGION_LABELS,
    DELIVERY_LABELS,
    EDITION_LABELS,
  } from './api.js';

  let {
    mode = 'account',
    items = [],
    steamRegional = [],
    accountRegion = 'RU',
    fxRates = {},
    fxSource = 'cbr',
  } = $props();

  // Distinct non-RUB currencies shown in the Steam regional cards
  let regionalFxSummary = $derived.by(() => {
    const seen = new Set();
    const list = [];
    for (const sr of steamRegional || []) {
      const c = (sr.currency || '').toUpperCase();
      if (sr.available && c && c !== 'RUB' && c !== 'RUR' && !seen.has(c)) {
        seen.add(c);
        const label = formatFxUnitRate(c, fxRates, false, sr.native_price, sr.price_rub);
        if (label) list.push({ code: c, label });
      }
    }
    return list;
  });
</script>

{#if mode === 'steam'}
  {#if !steamRegional.length}
    <div class="text-xs py-8 text-center" style="color: var(--muted)">
      Официальная витрина Steam не вернула региональные карточки по этому запросу.
    </div>
  {:else}
    <div class="flex flex-col gap-3">
      <!-- Explicit Regional Currency Exchange Rate Ribbon -->
      {#if regionalFxSummary.length > 0}
        <div
          class="px-3 py-2 rounded-lg flex flex-wrap items-center gap-x-4 gap-y-1 text-xs"
          style="background: var(--surface-2); border: 1px solid var(--border)"
        >
          <span class="font-semibold" style="color: var(--muted)">
            Курсы пересчёта ({fxSource === 'cbr' ? 'ЦБ РФ' : 'резервный курс'}):
          </span>
          {#each regionalFxSummary as fxItem (fxItem.code)}
            <span class="font-mono tabular text-[11.5px]">
              <strong style="color: var(--accent-text)">{fxItem.code}:</strong>
              {fxItem.label}
            </span>
          {/each}
        </div>
      {/if}

      <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
        {#each steamRegional as sr (sr.region)}
          <div
            class="p-3.5 rounded-xl flex flex-col justify-between gap-2.5"
            style="background: var(--surface-2); border: 1px solid {sr.region === accountRegion ? 'var(--accent-bd)' : 'var(--border)'}"
          >
            <div class="flex items-center justify-between gap-2">
              <span class="font-mono text-xs font-bold px-2 py-0.5 rounded" style="background: var(--surface-3); color: var(--accent-text)">
                STEAM // {sr.region}
              </span>
              {#if sr.region === accountRegion}
                <span class="text-[10px] font-bold uppercase px-1.5 py-0.5 rounded" style="background: var(--accent); color: var(--accent-ink)">
                  Ваш регион
                </span>
              {:else}
                <span class="text-[11px]" style="color: var(--muted)">
                  {REGION_LABELS[sr.region] || sr.region}
                </span>
              {/if}
            </div>

            {#if sr.available && sr.price_rub !== null && sr.price_rub !== undefined}
              <div class="flex flex-col gap-1">
                <div class="text-xl font-extrabold font-mono tabular">{fmtRub(sr.price_rub)}</div>
                <div class="text-xs font-mono tabular flex flex-wrap items-center gap-2" style="color: var(--fg)">
                  <span>{fmtNative(sr.native_price, sr.currency)}</span>
                  {#if sr.discount_percent}
                    <span class="px-1.5 py-0.5 rounded font-bold text-[11px]" style="background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd)">
                      −{Math.abs(sr.discount_percent)}%
                    </span>
                  {/if}
                </div>
                {#if sr.currency && sr.currency !== 'RUB' && sr.currency !== 'RUR'}
                  <div
                    class="text-[11px] font-mono tabular px-2 py-1 rounded mt-0.5"
                    style="background: var(--surface-3); color: var(--muted)"
                  >
                    {formatFxUnitRate(sr.currency, fxRates, false, sr.native_price, sr.price_rub)}
                  </div>
                {/if}
              </div>
              <div class="text-xs truncate" style="color: var(--muted)" title={sr.title}>{sr.title}</div>
              {#if safeExternalUrl(sr.url)}
                <a
                  href={safeExternalUrl(sr.url)}
                  target="_blank"
                  rel="noopener noreferrer"
                  class="ed-btn !py-1.5 text-xs w-full"
                >
                  Открыть в Steam ↗
                </a>
              {/if}
            {:else}
              <div class="text-xs py-2" style="color: var(--rose)">
                Недоступно в регионе {sr.region}
                {#if sr.note}
                  <div class="text-[11px] mt-0.5" style="color: var(--muted)">{sr.note}</div>
                {/if}
              </div>
            {/if}
          </div>
        {/each}
      </div>
    </div>
  {/if}
{:else if !items.length}
  <div class="text-xs py-8 text-center" style="color: var(--muted)">
    {#if mode === 'account'}
      Подходящих ключей или гифтов для выбранного аккаунта не найдено. Проверьте вкладку «Другие регионы» или «Steam по регионам».
    {:else if mode === 'other'}
      Лотов для других регионов не найдено.
    {:else}
      В этом поиске не было отсеянного мусора.
    {/if}
  </div>
{:else}
  <div class="overflow-x-auto">
    <table class="w-full text-left border-collapse text-xs">
      <thead>
        <tr style="border-bottom: 1px solid var(--border); color: var(--muted)" class="uppercase font-mono text-[10.5px] tracking-wider">
          <th class="py-2.5 pr-3">Площадка</th>
          <th class="py-2.5 pr-3">Предложение</th>
          <th class="py-2.5 pr-3">Тип / Регион</th>
          {#if mode !== 'rejected'}
            <th class="py-2.5 pr-3 text-right">vs Steam</th>
          {:else}
            <th class="py-2.5 pr-3">Причина отсева</th>
          {/if}
          <th class="py-2.5 pr-3 text-right">Цена</th>
          <th class="py-2.5 text-right">Ссылка</th>
        </tr>
      </thead>
      <tbody>
        {#each items as row (row.offer.offer_id)}
          <tr class="transition-colors" style="border-bottom: 1px solid var(--border)">
            <td class="py-2.5 pr-3 align-top whitespace-nowrap">
              <div class="font-semibold">{row.offer.source_name || row.offer.source}</div>
              {#if row.offer.seller}
                <div class="text-[11px] truncate max-w-[155px]" style="color: var(--muted)">
                  {row.offer.seller}{row.offer.seller_rating ? ` ★${fmtRating(row.offer.seller_rating)}` : ''}
                </div>
              {/if}
            </td>

            <td class="py-2.5 pr-3 align-top max-w-md">
              <div class="font-medium leading-snug">{row.offer.title}</div>
              <div class="flex flex-wrap items-center gap-1.5 mt-1">
                <span class="px-1.5 py-0.5 rounded text-[10px] font-mono" style="background: var(--surface-2); color: var(--muted)">
                  {EDITION_LABELS[row.verdict.edition_tier] || row.verdict.edition_tier}
                </span>
                <span class="px-1.5 py-0.5 rounded text-[10px] font-mono" style="background: var(--accent-soft); color: var(--accent-text)">
                  {row.verdict.filter_stage}
                </span>
                {#if row.price_anomaly}
                  <span
                    class="px-1.5 py-0.5 rounded text-[10px] font-bold"
                    style="background: var(--amber-soft); color: var(--amber); border: 1px solid var(--amber-bd, rgba(245,158,11,0.35))"
                    title="Одиночное предложение более чем на 80% дешевле Steam — исключено из автовыбора «Лучшей цены», проверьте название вручную"
                  >
                    ⚠ Аномальная цена
                  </span>
                {/if}
                {#if row.verdict.reason && mode !== 'rejected'}
                  <span class="text-[11px] truncate max-w-xs" style="color: var(--muted)" title={row.verdict.reason}>
                    {row.verdict.reason}
                  </span>
                {/if}
              </div>
            </td>

            <td class="py-2.5 pr-3 align-top whitespace-nowrap">
              <div class="flex flex-col gap-1 items-start">
                <span class="px-2 py-0.5 rounded text-[11px] font-semibold" style="background: var(--surface-2)">
                  {DELIVERY_LABELS[row.verdict.delivery_type] || row.verdict.delivery_type}
                </span>
                <span class="text-[11px] font-mono" style="color: var(--muted)">
                  {REGION_LABELS[row.verdict.region_tag] || row.verdict.region_tag}
                </span>
              </div>
            </td>

            {#if mode !== 'rejected'}
              <td class="py-2.5 pr-3 align-top text-right font-mono tabular whitespace-nowrap">
                {#if row.vs_steam_pct !== null && row.vs_steam_pct !== undefined}
                  <span
                    class="px-2 py-0.5 rounded font-bold text-[11px]"
                    style="background: {row.vs_steam_pct <= 0 ? 'var(--ok-soft)' : 'var(--rose-soft)'}; color: {row.vs_steam_pct <= 0 ? 'var(--ok)' : 'var(--rose)'}"
                  >
                    {row.vs_steam_pct > 0 ? `+${Math.round(row.vs_steam_pct)}%` : `${Math.round(row.vs_steam_pct)}%`}
                  </span>
                {:else}
                  <span style="color: var(--muted)">—</span>
                {/if}
              </td>
            {:else}
              <td class="py-2.5 pr-3 align-top text-[11px]" style="color: var(--rose)">
                {row.verdict.reason || 'Отфильтровано правилами'}
              </td>
            {/if}

            <td class="py-2.5 pr-3 align-top text-right font-mono tabular whitespace-nowrap">
              <div class="text-sm font-extrabold" style="color: {mode === 'rejected' ? 'var(--muted)' : 'var(--fg)'}">
                {fmtRub(row.offer.price_rub)}
              </div>
              {#if row.offer.native_currency && row.offer.native_currency !== 'RUB'}
                <div class="text-[11px]" style="color: var(--muted)">
                  {fmtNative(row.offer.native_price, row.offer.native_currency)}
                </div>
                <div class="text-[10px]" style="color: var(--muted)">
                  {formatFxUnitRate(row.offer.native_currency, fxRates, true, row.offer.native_price, row.offer.price_rub)}
                </div>
              {/if}
            </td>

            <td class="py-2.5 align-top text-right whitespace-nowrap">
              {#if safeExternalUrl(row.offer.url)}
                <a
                  href={safeExternalUrl(row.offer.url)}
                  target="_blank"
                  rel="noopener noreferrer"
                  class="ed-btn !py-1 !px-2.5 text-xs"
                >
                  Открыть ↗
                </a>
              {:else}
                <span style="color: var(--muted)">—</span>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}
