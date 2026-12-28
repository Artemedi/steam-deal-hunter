<script>
  import { displayCurrency, fmtMoney, fmtDelta, formatDisplayRate } from './money.svelte.js';
  import {
    fmtNative,
    fmtRating,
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
    showDebug = false,
    steamHistoricalLow = null,
    steamBaseline = null,
  } = $props();

  let regionalFxSummary = $derived.by(() => {
    const seen = new Set();
    const list = [];
    for (const sr of steamRegional || []) {
      const c = (sr.currency || '').toUpperCase();
      if (sr.available && c && c !== displayCurrency.code && !seen.has(c)) {
        seen.add(c);
        const label = formatDisplayRate(c, fxRates, false, sr.native_price, sr.price_rub);
        if (label) list.push({ code: c, label });
      }
    }
    return list;
  });

  function formatShortDate(iso) {
    if (!iso) return '';
    try {
      const d = new Date(iso);
      return d.toLocaleDateString('ru-RU', { day: '2-digit', month: '2-digit', year: 'numeric' });
    } catch {
      return '';
    }
  }

  let baselinePriceRub = $derived(
    steamBaseline?.account_region_price?.available && steamBaseline?.account_region_price?.price_rub != null
      ? Number(steamBaseline.account_region_price.price_rub)
      : null
  );

  function formatDeltaPill(diffRub, diffPct) {
    if (Math.abs(Number(diffRub)) <= 1) return '= цене Steam';
    const dPct = Math.round(Number(diffPct));
    return `${fmtDelta(diffRub)} (${dPct > 0 ? '+' : ''}${dPct}%)`;
  }

  function deltaBadgeStyle(diffRub) {
    const d = Number(diffRub);
    if (Math.abs(d) <= 1) {
      return 'background: var(--surface-3); color: var(--muted); border: 1px solid var(--border);';
    }
    return d < -1
      ? 'background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);'
      : 'background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);';
  }

  function priceColorStyle(row) {
    if (mode === 'rejected') return 'color: var(--muted)';
    if (row.offer?.source === 'steam_official') return 'color: var(--accent-text)';
    if (row.vs_steam_rub !== null && row.vs_steam_rub !== undefined) {
      if (row.vs_steam_rub < -1) return 'color: var(--ok)';
      if (row.vs_steam_rub > 1) return 'color: var(--rose)';
    }
    return 'color: var(--fg)';
  }

  function histLowBadgeStyle(code) {
    if (code === 'at_low') return 'background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);';
    if (code === 'base_price_increased') return 'background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd);';
    return 'background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);';
  }

  // Precompute display rows with all derived fields (zero {@const} tags in template)
  let displayRows = $derived.by(() => {
    const out = (items || []).map((row) => ({
      kind: 'offer',
      key: row.offer.offer_id,
      row,
      isSteamRow: row.offer?.source === 'steam_official',
      isExpanded: row.verdict?.edition_tier === 'expanded',
      isDlc: row.verdict?.edition_tier === 'dlc',
      regCompat: Boolean(row.verdict?.is_compatible_with_account),
      hasVsSteam:
        row.vs_steam_rub !== null &&
        row.vs_steam_rub !== undefined &&
        row.vs_steam_pct !== null &&
        row.vs_steam_pct !== undefined,
    }));

    if (mode === 'account' && steamHistoricalLow && steamHistoricalLow.price_rub != null) {
      const lowP = Number(steamHistoricalLow.price_rub);
      const isTie = baselinePriceRub !== null && Math.abs(lowP - baselinePriceRub) <= 2.0;
      const hDiff = baselinePriceRub !== null ? (lowP - baselinePriceRub) : null;
      const hPct =
        baselinePriceRub !== null && baselinePriceRub > 0
          ? Math.round(((lowP - baselinePriceRub) / baselinePriceRub) * 100)
          : null;
      const lowEntry = {
        kind: 'historical_low',
        key: '__steam_historical_low__',
        low: steamHistoricalLow,
        isTie,
        hDiff,
        hPct,
      };
      const steamIdx = out.findIndex((x) => x.kind === 'offer' && x.isSteamRow);
      if (steamIdx >= 0 && Math.abs(lowP - Number(out[steamIdx].row.offer?.price_rub ?? -1)) <= 2.0) {
        out.splice(steamIdx + 1, 0, lowEntry);
        return out;
      }
      const insertAt = out.findIndex((x) => Number(x.row?.offer?.price_rub ?? 1e12) > lowP);
      if (insertAt === -1) out.push(lowEntry);
      else out.splice(insertAt, 0, lowEntry);
    }
    return out;
  });
</script>

{#if mode === 'steam'}
  {#if !steamRegional.length}
    <div class="text-xs py-8 text-center" style="color: var(--muted)">
      Официальная витрина Steam не вернула региональные карточки по этому запросу.
    </div>
  {:else}
    <div class="flex flex-col gap-3">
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
              <span class="font-mono text-xs font-bold px-2 py-0.5 rounded-full" style="background: var(--surface-3); color: var(--accent-text); border: 1px solid var(--accent-bd)">
                STEAM // {sr.region}
              </span>
              {#if sr.region === accountRegion}
                <span class="text-[10px] font-bold uppercase px-2 py-0.5 rounded-full" style="background: var(--accent); color: var(--accent-ink)">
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
                <div class="text-xl font-extrabold font-mono tabular" style={sr.region === accountRegion ? 'color: var(--accent-text)' : ''}>
                  {fmtMoney(sr.price_rub)}
                </div>
                <div class="text-xs font-mono tabular flex flex-wrap items-center gap-2" style="color: var(--fg)">
                  <span>{fmtNative(sr.native_price, sr.currency)}</span>
                  {#if sr.discount_percent}
                    <span class="px-2 py-0.5 rounded-full font-bold text-[11px]" style="background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd)">
                      −{Math.abs(sr.discount_percent)}%
                    </span>
                  {/if}
                </div>
                {#if sr.currency && sr.currency !== displayCurrency.code}
                  <div
                    class="text-[11px] font-mono tabular px-2 py-1 rounded mt-0.5"
                    style="background: var(--surface-3); color: var(--muted)"
                  >
                    {formatDisplayRate(sr.currency, fxRates, false, sr.native_price, sr.price_rub)}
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
              <div class="flex flex-col gap-2">
                {#if sr.note && sr.note.includes('Ещё не выш')}
                  <div class="text-xs font-semibold py-1" style="color: var(--amber)">
                    {sr.note}
                  </div>
                {:else if sr.note && sr.note.includes('Бесплатн')}
                  <div class="text-xs font-semibold py-1" style="color: var(--ok)">
                    {sr.note}
                  </div>
                {:else}
                  <div class="text-xs py-1" style="color: var(--rose)">
                    Недоступно в регионе {sr.region}
                    {#if sr.note}
                      <div class="text-[11px] mt-0.5" style="color: var(--muted)">{sr.note}</div>
                    {/if}
                  </div>
                {/if}
                {#if sr.title}
                  <div class="text-xs truncate" style="color: var(--muted)" title={sr.title}>{sr.title}</div>
                {/if}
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
              </div>
            {/if}
          </div>
        {/each}
      </div>
    </div>
  {/if}
{:else if !displayRows.length}
  <div class="text-xs py-8 text-center" style="color: var(--muted)">
    {#if mode === 'account'}
      Подходящих ключей или гифтов для выбранного аккаунта не найдено. Проверьте вкладку «Другие регионы» или «Steam по регионам».
    {:else if mode === 'other'}
      Лотов для других регионов не найдено.
    {:else if mode === 'dlc'}
      Дополнений (DLC) по этому запросу не найдено.
    {:else}
      В этом поиске не было отсеянного мусора.
    {/if}
  </div>
{:else}
  <div class="overflow-x-auto">
    <table class="w-full text-left border-collapse text-xs">
      <thead>
        <tr style="border-bottom: 1px solid var(--border); color: var(--muted)" class="uppercase font-mono text-[10.5px] tracking-wider">
          <th class="py-2.5 pr-2.5">Площадка</th>
          <th class="py-2.5 px-2.5">Предложение</th>
          <th class="py-2.5 px-2.5 text-right whitespace-nowrap">Цена</th>
          {#if mode !== 'rejected' && mode !== 'dlc'}
            <th class="py-2.5 px-2.5 text-left whitespace-nowrap">vs Steam</th>
          {:else if mode === 'rejected'}
            <th class="py-2.5 px-2.5">Причина отсева</th>
          {/if}
          <th class="py-2.5 px-2.5 whitespace-nowrap">Тип / Регион</th>
          <th class="py-2.5 pl-2 text-right whitespace-nowrap">Лот</th>
        </tr>
      </thead>
      <tbody>
        {#each displayRows as entry (entry.key)}
          {#if entry.kind === 'historical_low'}
            <tr
              style="border-bottom: 1px dashed var(--border-hi); background: color-mix(in srgb, var(--surface-2) 68%, transparent);"
            >
              <td class="py-2.5 pr-2.5 align-middle whitespace-nowrap">
                <div class="font-semibold" style="color: var(--fg)">Мин. цена Steam</div>
                <div class="text-[11px] font-mono tabular" style="color: var(--muted)">
                  {formatShortDate(entry.low.recorded_at)}{entry.low.discount_percent ? ` · −${Math.abs(entry.low.discount_percent)}%` : ''}
                </div>
              </td>

              <td class="py-2.5 px-2.5 align-middle">
                <div class="text-[12px]" style="color: var(--fg)">
                  Исторический минимум (Augmented Steam)
                </div>
                <div class="flex flex-wrap items-center gap-1.5 mt-1">
                  <span
                    class="px-2 py-0.5 rounded-full text-[10.5px] font-semibold"
                    style={histLowBadgeStyle(entry.low.hint_code)}
                  >
                    {entry.low.hint_label}
                  </span>
                </div>
              </td>

              <td class="py-2.5 px-2.5 align-middle text-right font-mono tabular whitespace-nowrap">
                <div class="text-sm font-bold" style="color: var(--fg)">
                  {fmtMoney(entry.low.price_rub)}
                </div>
                {#if entry.low.native_currency && entry.low.native_currency !== displayCurrency.code && entry.low.native_price != null}
                  <div class="text-[10.5px]" style="color: var(--muted)">
                    {fmtNative(entry.low.native_price, entry.low.native_currency)}
                  </div>
                {/if}
              </td>

              <td class="py-2.5 px-2.5 align-middle font-mono tabular whitespace-nowrap">
                {#if baselinePriceRub !== null}
                  {#if entry.isTie}
                    <span
                      class="px-2.5 py-0.5 rounded-full text-[11px] font-semibold"
                      style="background: var(--surface-3); color: var(--muted); border: 1px solid var(--border);"
                    >
                      {fmtMoney(0)} (совпадает)
                    </span>
                  {:else}
                    <span
                      class="px-2.5 py-0.5 rounded-full text-[11px] font-bold"
                      style={deltaBadgeStyle(entry.hDiff)}
                    >
                      {formatDeltaPill(entry.hDiff, entry.hPct)}
                    </span>
                  {/if}
                {:else}
                  <span style="color: var(--muted)">—</span>
                {/if}
              </td>

              <td class="py-2.5 px-2.5 align-middle whitespace-nowrap">
                <span
                  class="px-2.5 py-0.5 rounded-full text-[10.5px] font-mono"
                  style="background: var(--surface-2); color: var(--muted); border: 1px solid var(--border);"
                >
                  История Steam
                </span>
              </td>

              <td class="py-2.5 pl-2 align-middle text-right whitespace-nowrap">
                {#if safeExternalUrl(entry.low.steamdb_url)}
                  <a
                    href={safeExternalUrl(entry.low.steamdb_url)}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="ed-btn !py-1 !px-2 text-[11px]"
                    title="Открыть график цен на SteamDB"
                  >
                    SteamDB ↗
                  </a>
                {/if}
              </td>
            </tr>
          {:else}
            <tr
              class="transition-colors"
              style="border-bottom: 1px solid var(--border); {entry.isSteamRow ? 'background: var(--surface-2);' : ''}"
            >
              <!-- 1. Store + Seller -->
              <td class="py-2.5 pr-2.5 align-middle whitespace-nowrap">
                <div class="font-semibold" style={entry.isSteamRow ? 'color: var(--accent-text)' : ''}>
                  {entry.row.offer.source_name || entry.row.offer.source}
                </div>
                {#if entry.row.offer.seller}
                  <div class="text-[11px] truncate max-w-[150px]" style="color: var(--muted)">
                    {entry.row.offer.seller}{entry.row.offer.seller_rating ? ` ★${fmtRating(entry.row.offer.seller_rating)}` : ''}
                  </div>
                {/if}
              </td>

              <!-- 2. Offer Title + Edition pill (Debug tags hidden unless showDebug is enabled) -->
              <td class="py-2.5 px-2.5 align-middle max-w-md">
                <div class="font-medium leading-snug">{entry.row.offer.title}</div>
                <div class="flex flex-wrap items-center gap-1.5 mt-1">
                  <span
                    class="px-2 py-0.5 rounded-full text-[10.5px] font-mono"
                    style={entry.isExpanded || entry.isDlc
                      ? 'background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd); font-weight: 700;'
                      : 'background: var(--surface-2); color: var(--muted); border: 1px solid var(--border);'}
                  >
                    {EDITION_LABELS[entry.row.verdict.edition_tier] || entry.row.verdict.edition_tier}
                  </span>
                  {#if entry.row.price_anomaly}
                    <span
                      class="px-2 py-0.5 rounded-full text-[10.5px] font-bold"
                      style="background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);"
                      title="Одиночное предложение более чем на 80% дешевле Steam — исключено из автовыбора «Лучшей цены», проверьте название вручную"
                    >
                      ⚠ Аномальная цена
                    </span>
                  {/if}
                  {#if showDebug}
                    <span class="px-2 py-0.5 rounded-full text-[10px] font-mono" style="background: var(--accent-soft); color: var(--accent-text)">
                      {entry.row.verdict.filter_stage}
                    </span>
                    {#if entry.row.verdict.reason && mode !== 'rejected'}
                      <span class="text-[10.5px] font-mono truncate max-w-xs" style="color: var(--muted)" title={entry.row.verdict.reason}>
                        {entry.row.verdict.reason}
                      </span>
                    {/if}
                  {/if}
                </div>
              </td>

              <!-- 3. CENTER AXIS: Price -->
              <td class="py-2.5 px-2.5 align-middle text-right font-mono tabular whitespace-nowrap">
                <div class="text-sm font-extrabold" style={priceColorStyle(entry.row)}>
                  {fmtMoney(entry.row.offer.price_rub)}
                </div>
                {#if entry.row.offer.native_currency && entry.row.offer.native_currency !== displayCurrency.code}
                  <div class="text-[10.5px]" style="color: var(--muted)">
                    {fmtNative(entry.row.offer.native_price, entry.row.offer.native_currency)}
                  </div>
                {/if}
              </td>

              <!-- 4. CENTER AXIS: vs Steam (display currency and %) / База Steam -->
              {#if mode !== 'rejected' && mode !== 'dlc'}
                <td class="py-2.5 px-2.5 align-middle font-mono tabular whitespace-nowrap">
                  {#if entry.isSteamRow}
                    <span
                      class="px-2.5 py-0.5 rounded-full text-[11px] font-bold inline-block"
                      style="background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd);"
                    >
                      База Steam
                    </span>
                  {:else if entry.hasVsSteam}
                    <span
                      class="px-2.5 py-0.5 rounded-full font-bold text-[11px] inline-block"
                      style={deltaBadgeStyle(entry.row.vs_steam_rub)}
                    >
                      {formatDeltaPill(entry.row.vs_steam_rub, entry.row.vs_steam_pct)}
                    </span>
                  {:else}
                    <span style="color: var(--muted)">—</span>
                  {/if}
                </td>
              {:else if mode === 'rejected'}
                <td class="py-2.5 px-2.5 align-middle text-[11px]" style="color: var(--rose)">
                  {entry.row.verdict.reason || 'Отфильтровано правилами'}
                </td>
              {/if}

              <!-- 5. PERIPHERY: Delivery icon (Key vs Gift) + Color-coded Region Pill -->
              <td class="py-2.5 px-2.5 align-middle whitespace-nowrap">
                <div class="inline-flex items-center gap-1.5">
                  <span
                    class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px] font-medium"
                    style="background: var(--surface-2); border: 1px solid var(--border); color: var(--fg);"
                    title={DELIVERY_LABELS[entry.row.verdict.delivery_type] || entry.row.verdict.delivery_type}
                  >
                    {#if entry.row.verdict.delivery_type === 'key'}
                      <svg class="w-3.5 h-3.5 shrink-0" style="color: var(--accent-text)" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                        <circle cx="7.5" cy="15.5" r="4.2" />
                        <path d="m10.5 12.5 9-9" />
                        <path d="m16 7 3 3" />
                      </svg>
                      <span>Ключ</span>
                    {:else if entry.row.verdict.delivery_type === 'gift'}
                      <svg class="w-3.5 h-3.5 shrink-0" style="color: var(--amber)" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                        <rect x="3" y="8" width="18" height="4" rx="1" />
                        <path d="M12 8v13" />
                        <path d="M19 12v7a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-7" />
                        <path d="M7.5 8a2.5 2.5 0 0 1 0-5C10 3 12 8 12 8s2-5 4.5-5a2.5 2.5 0 0 1 0 5" />
                      </svg>
                      <span>Гифт</span>
                    {:else}
                      <span>{DELIVERY_LABELS[entry.row.verdict.delivery_type] || entry.row.verdict.delivery_type}</span>
                    {/if}
                  </span>

                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-mono font-semibold"
                    style={mode === 'rejected'
                      ? 'background: var(--surface-2); color: var(--muted); border: 1px solid var(--border);'
                      : entry.regCompat
                        ? 'background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);'
                        : 'background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);'}
                  >
                    {REGION_LABELS[entry.row.verdict.region_tag] || entry.row.verdict.region_tag}
                  </span>
                </div>
              </td>

              <!-- 6. External Link -->
              <td class="py-2.5 pl-2 align-middle text-right whitespace-nowrap">
                {#if safeExternalUrl(entry.row.offer.url)}
                  <a
                    href={safeExternalUrl(entry.row.offer.url)}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="ed-btn !py-1 !px-2.5 text-xs"
                    title="Открыть в магазине"
                  >
                    ↗
                  </a>
                {:else}
                  <span style="color: var(--muted)">—</span>
                {/if}
              </td>
            </tr>
          {/if}
        {/each}
      </tbody>
    </table>
  </div>
{/if}
