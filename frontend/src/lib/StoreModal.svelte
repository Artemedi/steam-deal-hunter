<script>
  import { displayCurrency, fmtMoney } from './money.svelte.js';
  import { api, fmtNative, CURR_SYM, SUPPORTED_CURRENCIES } from './api.js';

  let {
    open = false,
    initialStore = null,
    onClose = () => {},
    onSaved = () => {},
    onDeleted = () => {},
  } = $props();

  const EMPTY_STORE = {
    id: '',
    name: '',
    kind: 'custom_html',
    enabled: true,
    is_builtin: false,
    url_template: '',
    default_currency: 'RUB',
    limit: 12,
    card_selector: '',
    title_selector: '',
    price_selector: '',
    link_selector: '',
    desc_selector: '',
    items_path: '',
    title_field: '',
    price_field: '',
    url_field: '',
    desc_field: '',
    notes: '',
  };

  let form = $state({ ...EMPTY_STORE });
  let testQuery = $state('Terraria');
  let testing = $state(false);
  let saving = $state(false);
  let deleting = $state(false);
  let testResult = $state(null);
  let errorMsg = $state('');

  // LLM Auto-Discovery & Page Reader Layer state (opt-in external relay for privacy)
  let analyzeUrl = $state('');
  let useReaderFallback = $state(false);
  let showManualPaste = $state(false);
  let pastedHtmlOrJson = $state('');
  let analyzing = $state(false);
  let analyzeReport = $state(null);
  let modalSession = 0;

  let selectedPresetId = $state('');

  $effect(() => {
    if (open) {
      modalSession += 1;
      form = initialStore ? { ...EMPTY_STORE, ...initialStore } : { ...EMPTY_STORE };
      analyzeUrl = initialStore?.url_template || '';
      selectedPresetId = '';
      useReaderFallback = false;
      pastedHtmlOrJson = '';
      showManualPaste = false;
      analyzing = false;
      testing = false;
      saving = false;
      deleting = false;
      analyzeReport = null;
      testResult = null;
      errorMsg = '';
    }
  });

  const STORE_PRESET_GROUPS = [
    {
      group: 'РФ / СНГ (RUB)',
      items: [
        {
          id: 'steampay',
          label: 'Steampay (RUB, HTML)',
          config: {
            kind: 'custom_html',
            name: 'Steampay',
            url_template: 'https://steampay.com/search?q={query}',
            default_currency: 'RUB',
            card_selector: 'a.catalog-item',
            title_selector: '.catalog-item__name',
            price_selector: '.catalog-item__price',
            link_selector: '',
            desc_selector: '.catalog-item__info',
          },
        },
        {
          id: 'gabestore',
          label: 'GabeStore (RUB, HTML)',
          config: {
            kind: 'custom_html',
            name: 'GabeStore',
            url_template: 'https://gabestore.ru/catalog?ProductFilter%5Bsearch%5D={query}',
            default_currency: 'RUB',
            card_selector: 'div.shop-item',
            title_selector: 'a.shop-item__name',
            price_selector: '.shop-item__price-current',
            link_selector: 'a.shop-item__name',
            desc_selector: '',
          },
        },
        {
          id: 'zaka_zaka',
          label: 'Zaka-Zaka (RUB, HTML)',
          config: {
            kind: 'custom_html',
            name: 'Zaka-Zaka',
            url_template: 'https://zaka-zaka.com/search/ask/{query}',
            default_currency: 'RUB',
            card_selector: 'a.game-block',
            title_selector: '.tile__title',
            price_selector: '.tile__price-now',
            link_selector: '',
            desc_selector: '.tile__meta',
          },
        },
        {
          id: 'playo',
          label: 'Playo (RUB, HTML)',
          config: {
            kind: 'custom_html',
            name: 'Playo',
            url_template: 'https://playo.ru/search/{query}/',
            default_currency: 'RUB',
            card_selector: 'a.link_preview',
            title_selector: '.inf',
            price_selector: '.price',
            link_selector: '',
            desc_selector: '',
          },
        },
        {
          id: 'keysforgamers',
          label: 'Keysforgamers Steam (RUB, HTML)',
          config: {
            kind: 'custom_html',
            name: 'Keysforgamers',
            url_template: 'https://keysforgamers.com/ru/buy-game-keys/steam-games?name={query}',
            default_currency: 'RUB',
            card_selector: 'div.catalog-card__item',
            title_selector: '.catalog-card__item-title',
            price_selector: 'div.catalog-card__price',
            link_selector: 'a.catalog-card__img-link',
            desc_selector: 'div.catalog-card__platform-container',
          },
        },
      ],
    },
    {
      group: 'Казахстан / СНГ / Украина',
      items: [
        {
          id: 'plati_kz_usd',
          label: 'Plati.Market KZ (USD, JSON API)',
          config: {
            kind: 'custom_json',
            name: 'Plati KZ (USD)',
            url_template: 'https://plati.io/api/search.ashx?query={query}+KZ&pagesize=12&response=json&currency=USD',
            default_currency: 'USD',
            items_path: 'items',
            title_field: 'name',
            price_field: 'price_usd',
            url_field: 'url',
            desc_field: '',
          },
        },
        {
          id: 'plati_cis_uah',
          label: 'Plati.Market СНГ / UA (UAH, JSON API)',
          config: {
            kind: 'custom_json',
            name: 'Plati UA (UAH)',
            url_template: 'https://plati.io/api/search.ashx?query={query}&pagesize=12&response=json&currency=UAH',
            default_currency: 'UAH',
            items_path: 'items',
            title_field: 'name',
            price_field: 'price_uah',
            url_field: 'url',
            desc_field: '',
          },
        },
      ],
    },
    {
      group: 'Международные (Global)',
      items: [
        {
          id: 'gamesplanet_us',
          label: 'Gamesplanet US (USD, HTML)',
          config: {
            kind: 'custom_html',
            name: 'Gamesplanet US',
            url_template: 'https://us.gamesplanet.com/search?query={query}',
            default_currency: 'USD',
            card_selector: 'div.col-8.pl-2',
            title_selector: 'h4 a',
            price_selector: '.price_current',
            link_selector: 'h4 a',
            desc_selector: 'p.text-muted',
          },
        },
        {
          id: 'gamesplanet_eu',
          label: 'Gamesplanet EU (EUR, HTML)',
          config: {
            kind: 'custom_html',
            name: 'Gamesplanet EU',
            url_template: 'https://de.gamesplanet.com/search?query={query}',
            default_currency: 'EUR',
            card_selector: 'div.col-8.pl-2',
            title_selector: 'h4 a',
            price_selector: '.price_current',
            link_selector: 'h4 a',
            desc_selector: 'p.text-muted',
          },
        },
        {
          id: 'gamesplanet_uk',
          label: 'Gamesplanet UK (GBP, HTML)',
          config: {
            kind: 'custom_html',
            name: 'Gamesplanet UK',
            url_template: 'https://uk.gamesplanet.com/search?query={query}',
            default_currency: 'GBP',
            card_selector: 'div.col-8.pl-2',
            title_selector: 'h4 a',
            price_selector: '.price_current',
            link_selector: 'h4 a',
            desc_selector: 'p.text-muted',
          },
        },
        {
          id: 'wingamestore',
          label: 'WinGameStore (USD, HTML)',
          config: {
            kind: 'custom_html',
            name: 'WinGameStore',
            url_template: 'https://www.wingamestore.com/search/?SearchWord={query}',
            default_currency: 'USD',
            card_selector: 'li.prodband',
            title_selector: 'a.click-box',
            price_selector: 'span.price',
            link_selector: 'a.click-box',
            desc_selector: '',
          },
        },
        {
          id: 'gamebillet',
          label: 'GameBillet (EUR, HTML)',
          config: {
            kind: 'custom_html',
            name: 'GameBillet',
            url_template: 'https://www.gamebillet.com/search?q={query}',
            default_currency: 'EUR',
            card_selector: '.product-card-content',
            title_selector: 'h3 a',
            price_selector: '.current-price',
            link_selector: 'h3 a',
            desc_selector: '',
          },
        },
        {
          id: 'yuplay_global',
          label: 'Yuplay Global (EUR, HTML)',
          config: {
            kind: 'custom_html',
            name: 'Yuplay Global',
            url_template: 'https://www.yuplay.com/products/?search={query}',
            default_currency: 'EUR',
            card_selector: '.catalog-data-container',
            title_selector: '.catalog-item-name a',
            price_selector: '.catalog-item-sale-price',
            link_selector: '.catalog-item-name a',
            desc_selector: '',
          },
        },
        {
          id: 'gamersgate',
          label: 'GamersGate (EUR, HTML)',
          config: {
            kind: 'custom_html',
            name: 'GamersGate',
            url_template: 'https://www.gamersgate.com/games/?query={query}',
            default_currency: 'EUR',
            card_selector: '.catalog-item--description',
            title_selector: '.catalog-item--title a',
            price_selector: '.catalog-item--price > span',
            link_selector: '.catalog-item--title a',
            desc_selector: '',
          },
        },
      ],
    },
    {
      group: 'Универсальные',
      items: [
        {
          id: 'auto_html',
          label: 'Авто HTML (без CSS-селекторов)',
          config: {
            kind: 'custom_html',
            name: 'Свой магазин (Авто HTML)',
            url_template: 'https://example.com/search?q={query}',
            default_currency: 'RUB',
            card_selector: '',
            title_selector: '',
            price_selector: '',
            link_selector: '',
            desc_selector: '',
          },
        },
        {
          id: 'json_api',
          label: 'Свой JSON REST API',
          config: {
            kind: 'custom_json',
            name: 'Свой JSON API',
            url_template: 'https://plati.io/api/search.ashx?query={query}&pagesize=10&response=json',
            default_currency: 'RUB',
            items_path: 'items',
            title_field: 'name',
            price_field: 'price_rur',
            url_field: 'url',
            desc_field: '',
          },
        },
      ],
    },
  ];

  function applyPreset(presetId) {
    if (!presetId) return;
    let found = null;
    for (const grp of STORE_PRESET_GROUPS) {
      const hit = grp.items.find((p) => p.id === presetId);
      if (hit) {
        found = hit;
        break;
      }
    }
    if (!found) return;
    form = {
      ...form,
      card_selector: '',
      title_selector: '',
      price_selector: '',
      link_selector: '',
      desc_selector: '',
      items_path: '',
      title_field: '',
      price_field: '',
      url_field: '',
      desc_field: '',
      ...found.config,
    };
    analyzeUrl = form.url_template;
  }

  async function runLlmAutoAnalyze() {
    const targetUrl = (analyzeUrl || form.url_template || '').trim();
    if (!targetUrl && !pastedHtmlOrJson.trim()) {
      errorMsg = 'Введите ссылку на страницу поиска магазина или вставьте HTML/JSON-код.';
      return;
    }
    const seq = modalSession;
    analyzing = true;
    errorMsg = '';
    analyzeReport = null;
    try {
      const res = await api('/api/stores/analyze', {
        method: 'POST',
        body: {
          url: targetUrl,
          query: testQuery || 'Terraria',
          raw_content: pastedHtmlOrJson.trim() || null,
          use_reader_fallback: useReaderFallback,
        },
      });
      if (seq !== modalSession || !open) return;
      analyzeReport = res;
      if (res.ok && res.suggested_store) {
        const s = res.suggested_store;
        form = {
          ...form,
          name: form.name.trim() ? form.name : s.name,
          kind: s.kind,
          url_template: res.url_template || s.url_template || form.url_template,
          default_currency: s.default_currency || form.default_currency,
          card_selector: s.card_selector || '',
          title_selector: s.title_selector || '',
          price_selector: s.price_selector || '',
          link_selector: s.link_selector || '',
          desc_selector: s.desc_selector || '',
          items_path: s.items_path || '',
          title_field: s.title_field || '',
          price_field: s.price_field || '',
          url_field: s.url_field || '',
          desc_field: s.desc_field || '',
          notes: form.notes || s.notes || '',
        };
        analyzeUrl = form.url_template;
      } else if (!res.ok) {
        errorMsg = res.error || 'Не удалось распознать структуру страницы.';
        if (res.antibot_marker) {
          showManualPaste = true;
        }
      }
    } catch (err) {
      if (seq === modalSession && open) errorMsg = err.message;
    } finally {
      if (seq === modalSession) analyzing = false;
    }
  }

  async function runTest() {
    const seq = modalSession;
    testing = true;
    errorMsg = '';
    testResult = null;
    try {
      const clampedLimit = Math.max(1, Math.min(30, Number(form.limit) || 12));
      form.limit = clampedLimit;
      const payload = { ...form, id: form.id || 'preview_store', limit: clampedLimit };
      const res = await api('/api/stores/test', {
        method: 'POST',
        body: { store: payload, query: testQuery || 'Terraria' },
      });
      if (seq === modalSession && open) testResult = res;
    } catch (err) {
      if (seq === modalSession && open) errorMsg = err.message;
    } finally {
      if (seq === modalSession) testing = false;
    }
  }

  async function saveStore() {
    const seq = modalSession;
    saving = true;
    errorMsg = '';
    try {
      const clampedLimit = Math.max(1, Math.min(30, Number(form.limit) || 12));
      const payload = { ...form, limit: clampedLimit };
      let saved;
      if (initialStore?.id) {
        saved = await api(`/api/stores/${encodeURIComponent(initialStore.id)}`, {
          method: 'PUT',
          body: payload,
        });
      } else {
        saved = await api('/api/stores', {
          method: 'POST',
          body: payload,
        });
      }
      if (seq === modalSession && open) {
        await onSaved(saved);
        onClose();
      }
    } catch (err) {
      if (seq === modalSession && open) errorMsg = err.message;
    } finally {
      if (seq === modalSession) saving = false;
    }
  }

  async function deleteCurrentStore() {
    if (!initialStore?.id || initialStore.id === 'steam_official') return;
    const msg = initialStore.is_builtin
      ? `Удалить встроенную площадку «${initialStore.name}»? Её можно будет вернуть кнопкой «Восстановить встроенные».`
      : `Удалить площадку «${initialStore.name}»?`;
    if (!window.confirm(msg)) return;
    const seq = modalSession;
    deleting = true;
    errorMsg = '';
    try {
      await api(`/api/stores/${encodeURIComponent(initialStore.id)}`, {
        method: 'DELETE',
      });
      if (seq === modalSession && open) {
        onDeleted(initialStore);
        onClose();
      }
    } catch (err) {
      if (seq === modalSession && open) errorMsg = err.message;
    } finally {
      if (seq === modalSession) deleting = false;
    }
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (open && e.key === 'Escape') {
      e.preventDefault();
      onClose();
    }
  }}
/>

{#if open}
  <!-- svelte-ignore a11y_no_static_element_interactions, a11y_click_events_have_key_events -->
  <div
    class="fixed inset-0 z-50 flex items-center justify-center p-4 overflow-y-auto"
    style="background: rgba(6, 10, 15, 0.76); backdrop-filter: blur(6px)"
    onclick={(e) => e.target === e.currentTarget && onClose()}
  >
    <div
      class="ed-card w-full max-w-2xl max-h-[92vh] overflow-y-auto p-5 flex flex-col gap-4 shadow-2xl"
      style="background: var(--surface); border-color: var(--border-hi)"
      role="dialog"
      aria-modal="true"
      aria-label="Конструктор торговой площадки"
    >
      <div class="flex items-center justify-between gap-3">
        <div>
          <div class="ed-kicker">КОНСТРУКТОР ПЛОЩАДКИ</div>
          <h2 class="text-lg font-bold">
            {initialStore ? `Настройка площадки: ${initialStore.name}` : 'Добавить новую торговую площадку'}
          </h2>
        </div>
        <button type="button" class="ed-btn !py-1.5 !px-3 text-xs" onclick={onClose}>✕ Закрыть</button>
      </div>

      {#if !form.is_builtin}
        <div class="ed-card-cyan p-3.5 rounded-xl flex flex-col gap-2.5">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="text-xs font-bold flex items-center gap-1.5">
              <span style="color: var(--accent-text)">✨ Автонастройка полей через ИИ + прослойка чтения страниц</span>
            </div>
            <button
              type="button"
              class="text-[11px] underline cursor-pointer"
              style="color: var(--muted)"
              onclick={() => (showManualPaste = !showManualPaste)}
            >
              {showManualPaste ? 'Скрыть ручную вставку кода' : 'Вставить HTML/JSON вручную'}
            </button>
          </div>

          <p class="text-xs leading-snug" style="color: var(--muted)">
            Вставьте ссылку на страницу поиска магазина (например с запросом <code>Terraria</code> или с <code>{'{query}'}</code>). Сервис прочитает страницу, очистит DOM и автоматически соберёт CSS-селекторы или JSON-поля.
          </p>

          <div class="flex flex-col sm:flex-row items-stretch sm:items-center gap-2">
            <input
              class="ed-input flex-1 font-mono text-xs"
              bind:value={analyzeUrl}
              placeholder={'https://steampay.com/search?q=Terraria или ...?q={query}'}
            />
            <button
              type="button"
              class="ed-btn ed-btn-primary text-xs"
              disabled={analyzing}
              onclick={runLlmAutoAnalyze}
            >
              {analyzing ? '⏳ Читаем и анализируем...' : '✨ Распознать через ИИ'}
            </button>
          </div>

          <div class="flex flex-wrap items-center justify-between gap-2 text-xs">
            <label class="inline-flex items-center gap-1.5 cursor-pointer" style="color: var(--muted)">
              <input type="checkbox" bind:checked={useReaderFallback} />
              <span>При пустой SPA-оболочке использовать внешнюю Reader-прослойку (<code>r.jina.ai</code>)</span>
            </label>
          </div>

          {#if showManualPaste}
            <label class="flex flex-col gap-1 text-xs pt-1">
              <span style="color: var(--muted)">
                HTML или JSON код страницы (если площадка требует сессию вашего браузера):
              </span>
              <textarea
                rows="4"
                class="ed-input font-mono text-xs"
                bind:value={pastedHtmlOrJson}
                placeholder="Вставьте сюда outerHTML списка товаров из DevTools или JSON-ответ..."
              ></textarea>
            </label>
          {/if}

          {#if analyzeReport && !analyzeReport.ok}
            <div
              class="p-2.5 rounded-lg text-xs flex flex-col gap-1.5"
              style="background: var(--rose-soft); border: 1px solid var(--rose-bd); color: var(--fg)"
            >
              <div class="flex flex-wrap items-center gap-2 font-mono text-[11px]">
                <span class="px-2 py-0.5 rounded font-bold" style="background: var(--surface); color: var(--rose)">
                  ✕ Не удалось разобрать страницу
                </span>
                {#if analyzeReport.antibot_marker}
                  <span class="px-2 py-0.5 rounded" style="background: var(--surface); color: var(--amber)">
                    Антибот: {analyzeReport.antibot_marker}
                  </span>
                {/if}
                {#if analyzeReport.status_code}
                  <span style="color: var(--muted)">HTTP {analyzeReport.status_code}</span>
                {/if}
              </div>
              <div style="color: var(--rose)">{analyzeReport.error || 'Страница заблокирована или не содержит карточек товаров.'}</div>
              {#if analyzeReport.notes?.length}
                <div class="text-[11px]" style="color: var(--muted)">{analyzeReport.notes.join(' · ')}</div>
              {/if}
              {#if analyzeReport.antibot_marker}
                <div class="text-[11px]" style="color: var(--muted)">
                  Если сайт закрыт антиботом на уровне HTTP, автоматический поиск по селекторам не заработает. Проверьте, нет ли открытого JSON API в DevTools → Network → Fetch/XHR, либо вставьте HTML/JSON вручную выше.
                </div>
              {/if}
            </div>
          {/if}

          {#if analyzeReport?.ok}
            <div class="p-2.5 rounded-lg text-xs flex flex-col gap-1.5" style="background: var(--surface); border: 1px solid {analyzeReport.offers_extracted > 0 ? 'var(--border)' : 'var(--amber-bd)'}">
              <div class="flex flex-wrap items-center gap-2 font-mono text-[11px]">
                <span
                  class="px-2 py-0.5 rounded font-bold"
                  style={analyzeReport.offers_extracted > 0
                    ? 'background: var(--ok-soft); color: var(--ok)'
                    : 'background: var(--amber-soft); color: var(--amber)'}
                >
                  {analyzeReport.offers_extracted > 0 ? `✓ Найдено карточек: ${analyzeReport.offers_extracted}` : '⚠ Карточек не найдено (0)'}
                </span>
                <span class="px-2 py-0.5 rounded" style="background: var(--surface-2); color: var(--accent-text)">
                  Движок: {analyzeReport.source_engine}{analyzeReport.model_used ? ` (${analyzeReport.model_used})` : ''}
                </span>
                <span class="px-2 py-0.5 rounded" style="background: var(--surface-2); color: var(--muted)">
                  Чтение: {analyzeReport.layer_used}
                </span>
              </div>
              <div style="color: var(--fg)">{analyzeReport.explanation}</div>
              {#if analyzeReport.offers_extracted === 0 && !useReaderFallback}
                <div class="text-[11px]" style="color: var(--amber)">
                  Похоже на SPA/JS-витрину: включите опцию reader fallback выше или найдите открытый JSON-эндпоинт поиска в DevTools → Network → Fetch/XHR.
                </div>
              {/if}
              {#if analyzeReport.notes?.length}
                <div class="text-[11px]" style="color: var(--muted)">
                  {analyzeReport.notes.join(' · ')}
                </div>
              {/if}
              {#if analyzeReport.sample_offers?.length}
                <div class="max-h-28 overflow-y-auto flex flex-col gap-1 pt-1">
                  {#each analyzeReport.sample_offers.slice(0, 4) as ao (ao.offer_id)}
                    <div class="flex items-center justify-between gap-2 px-2 py-1 rounded" style="background: var(--surface-2)">
                      <span class="truncate">{ao.title}</span>
                      <span class="font-mono tabular font-semibold shrink-0" style="color: var(--ok)">
                        {fmtMoney(ao.price_rub)}
                      </span>
                    </div>
                  {/each}
                </div>
              {/if}
            </div>
          {/if}
        </div>

        <div class="flex flex-col sm:flex-row sm:items-center gap-2 p-2.5 rounded-lg" style="background: var(--surface-2)">
          <label for="store-preset-select" class="text-xs font-semibold shrink-0" style="color: var(--muted)">
            Готовый шаблон:
          </label>
          <select
            id="store-preset-select"
            class="ed-input flex-1 text-xs !py-1.5"
            bind:value={selectedPresetId}
            onchange={(e) => applyPreset(e.currentTarget.value)}
          >
            <option value="">— Выберите проверенную площадку (РФ / КЗ / Global) —</option>
            {#each STORE_PRESET_GROUPS as grp (grp.group)}
              <optgroup label={grp.group}>
                {#each grp.items as preset (preset.id)}
                  <option value={preset.id}>{preset.label}</option>
                {/each}
              </optgroup>
            {/each}
          </select>
        </div>
      {/if}

      <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <label class="flex flex-col gap-1 text-xs">
          <span style="color: var(--muted)">Название магазина</span>
          <input class="ed-input" bind:value={form.name} disabled={form.kind === 'builtin_steam'} placeholder="Например: Steampay" />
        </label>

        <label class="flex flex-col gap-1 text-xs">
          <span style="color: var(--muted)">Тип коннектора</span>
          <select class="ed-input" bind:value={form.kind} disabled={form.is_builtin}>
            {#if form.is_builtin}
              <option value={form.kind}>Встроенный ({form.kind})</option>
            {:else}
              <option value="custom_html">HTML-страница (Авто / CSS-селекторы)</option>
              <option value="custom_json">JSON REST API (Пути полей)</option>
            {/if}
          </select>
        </label>

        {#if !form.is_builtin}
          <label class="flex flex-col gap-1 text-xs sm:col-span-2">
            <span style="color: var(--muted)">URL-шаблон поиска (с <code>{'{query}'}</code>)</span>
            <input
              class="ed-input font-mono text-xs"
              bind:value={form.url_template}
              placeholder={'https://example.com/search?q={query}'}
            />
          </label>
        {/if}

        <label class="flex flex-col gap-1 text-xs">
          <span style="color: var(--muted)">Валюта цен по умолчанию</span>
          <select class="ed-input" bind:value={form.default_currency} disabled={form.is_builtin}>
            {#each SUPPORTED_CURRENCIES as code (code)}
              <option value={code}>{code}{CURR_SYM[code] && CURR_SYM[code] !== code ? ` (${CURR_SYM[code]})` : ''}</option>
            {/each}
          </select>
        </label>

        <label class="flex flex-col gap-1 text-xs">
          <span style="color: var(--muted)">Лимит карточек на запрос (1–30)</span>
          <input
            type="number"
            min="1"
            max="30"
            class="ed-input tabular"
            bind:value={form.limit}
            disabled={form.kind === 'builtin_steam'}
          />
        </label>
      </div>

      {#if form.kind === 'custom_html'}
        <div class="p-3 rounded-lg flex flex-col gap-2.5" style="background: var(--surface-2)">
          <span class="text-xs font-semibold" style="color: var(--accent-text)">
            CSS-селекторы карточек (оставьте пустыми для авто-эвристики)
          </span>
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
            <input class="ed-input text-xs font-mono" bind:value={form.card_selector} placeholder="Карточка: a.catalog-item" />
            <input class="ed-input text-xs font-mono" bind:value={form.title_selector} placeholder="Заголовок: .catalog-item__name" />
            <input class="ed-input text-xs font-mono" bind:value={form.price_selector} placeholder="Цена: .catalog-item__price" />
            <input class="ed-input text-xs font-mono" bind:value={form.link_selector} placeholder="Ссылка: a.item-link" />
            <input class="ed-input text-xs font-mono sm:col-span-2" bind:value={form.desc_selector} placeholder="Описание / платформа: .catalog-item__info" />
          </div>
        </div>
      {:else if form.kind === 'custom_json'}
        <div class="p-3 rounded-lg flex flex-col gap-2.5" style="background: var(--surface-2)">
          <span class="text-xs font-semibold" style="color: var(--accent-text)">
            JSON dot-пути до массива и полей лота
          </span>
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
            <input class="ed-input text-xs font-mono sm:col-span-2" bind:value={form.items_path} placeholder="Путь к списку: data.items" />
            <input class="ed-input text-xs font-mono" bind:value={form.title_field} placeholder="Поле названия: title" />
            <input class="ed-input text-xs font-mono" bind:value={form.price_field} placeholder="Поле цены: price" />
            <input class="ed-input text-xs font-mono" bind:value={form.url_field} placeholder="Поле URL: url" />
            <input class="ed-input text-xs font-mono" bind:value={form.desc_field} placeholder="Поле описания: description" />
          </div>
        </div>
      {/if}

      <label class="flex flex-col gap-1 text-xs">
        <span style="color: var(--muted)">Заметка</span>
        <input class="ed-input" bind:value={form.notes} placeholder="Комментарий к магазину..." />
      </label>

      <div class="p-3 rounded-lg flex flex-col gap-2.5" style="background: var(--surface-2); border: 1px solid var(--border)">
        <div class="flex flex-wrap items-center gap-2">
          <input
            class="ed-input flex-1 min-w-[160px]"
            bind:value={testQuery}
            placeholder="Тестовый запрос (Terraria)"
          />
          <button type="button" class="ed-btn ed-btn-soft" disabled={testing} onclick={runTest}>
            {testing ? '⏳ Проверка...' : '⚡ Проверить парсинг'}
          </button>
        </div>

        {#if testResult}
          <div class="text-xs flex flex-col gap-2 pt-1">
            <div class="flex flex-wrap items-center gap-2 font-mono">
              <span
                class="px-2 py-0.5 rounded font-bold"
                style="background: {testResult.meta?.status === 'ok' ? 'var(--ok-soft)' : 'var(--rose-soft)'}; color: {testResult.meta?.status === 'ok' ? 'var(--ok)' : 'var(--rose)'}"
              >
                {testResult.meta?.status}
              </span>
              <span>Найдено: {testResult.meta?.offers_count ?? 0}</span>
              <span style="color: var(--muted)">· {Math.round(testResult.meta?.latency_ms || 0)} мс</span>
              {#if testResult.meta?.error_detail}
                <span style="color: var(--rose)">· {testResult.meta.error_detail}</span>
              {/if}
            </div>
            {#if testResult.sample_offers?.length}
              <div class="max-h-32 overflow-y-auto flex flex-col gap-1">
                {#each testResult.sample_offers.slice(0, 5) as so (so.offer_id)}
                  <div class="flex items-center justify-between gap-2 px-2 py-1 rounded" style="background: var(--surface)">
                    <span class="truncate">{so.title}</span>
                    <span class="font-mono tabular font-semibold shrink-0" style="color: var(--ok)">
                      {fmtMoney(so.price_rub)}
                      {#if so.native_currency && so.native_currency !== displayCurrency.code}
                        ({fmtNative(so.native_price, so.native_currency)})
                      {/if}
                    </span>
                  </div>
                {/each}
              </div>
            {/if}
          </div>
        {/if}
      </div>

      {#if errorMsg}
        <div class="text-xs px-3 py-2 rounded-lg" style="background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd)">
          {errorMsg}
        </div>
      {/if}

      <div class="flex items-center justify-between gap-2 pt-1">
        {#if initialStore?.id && initialStore.id !== 'steam_official'}
          <button
            type="button"
            class="ed-btn ed-btn-rose"
            disabled={deleting || saving}
            onclick={deleteCurrentStore}
          >
            {deleting ? 'Удаление...' : 'Удалить площадку'}
          </button>
        {:else}
          <div></div>
        {/if}
        <div class="flex items-center gap-2">
          <button type="button" class="ed-btn" onclick={onClose}>Отмена</button>
          <button type="button" class="ed-btn ed-btn-primary" disabled={saving || deleting} onclick={saveStore}>
            {saving ? 'Сохранение...' : 'Сохранить площадку'}
          </button>
        </div>
      </div>
    </div>
  </div>
{/if}
