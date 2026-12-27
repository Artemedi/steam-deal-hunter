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

  $effect(() => {
    if (open) {
      modalSession += 1;
      form = initialStore ? { ...EMPTY_STORE, ...initialStore } : { ...EMPTY_STORE };
      analyzeUrl = initialStore?.url_template || '';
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

  const VERIFIED_STORE_PRESETS = [
    {
      id: 'steampay',
      label: 'Steampay',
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
      label: 'GabeStore',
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
      label: 'Zaka-Zaka',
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
      label: 'Playo',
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
      id: 'steam_account',
      label: 'Steam-Account',
      config: {
        kind: 'custom_html',
        name: 'Steam-Account',
        url_template: 'https://steam-account.ru/search?q={query}',
        default_currency: 'RUB',
        card_selector: '.game-item',
        title_selector: '.game-name',
        price_selector: '.price-span',
        link_selector: 'a',
        desc_selector: '.key-type',
      },
    },
    {
      id: 'keysforgamers',
      label: 'Keysforgamers',
      config: {
        kind: 'custom_html',
        name: 'Keysforgamers',
        url_template: 'https://keysforgamers.com/ru/buy-game-keys/steam-games?name={query}',
        default_currency: 'RUB',
        card_selector: 'div.catalog-card__item',
        title_selector: 'a.catalog-card__item-title',
        price_selector: 'div.catalog-card__price',
        link_selector: 'a.catalog-card__img-link',
        desc_selector: 'div.catalog-card__platform-container',
      },
    },
  ];

  function applyPreset(preset) {
    const verified = VERIFIED_STORE_PRESETS.find((p) => p.id === preset);
    if (verified) {
      form = {
        ...form,
        items_path: '',
        title_field: '',
        price_field: '',
        url_field: '',
        desc_field: '',
        ...verified.config,
      };
    } else if (preset === 'auto_html') {
      form = {
        ...form,
        kind: 'custom_html',
        name: form.name || 'Свой магазин (Авто HTML)',
        url_template: form.url_template || 'https://example.com/search?q={query}',
        card_selector: '',
        title_selector: '',
        price_selector: '',
        link_selector: '',
        desc_selector: '',
      };
    } else if (preset === 'json_api') {
      form = {
        ...form,
        kind: 'custom_json',
        name: form.name || 'Свой JSON API',
        url_template: 'https://api.digiseller.com/api/cataloguer/front/products?productName={query}&currency=RUR&count=10',
        default_currency: 'RUB',
        items_path: 'content.items',
        title_field: 'name',
        price_field: 'price',
        url_field: 'id',
        desc_field: 'info',
      };
    }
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

        <div class="flex flex-wrap items-center gap-1.5 p-2.5 rounded-lg" style="background: var(--surface-2)">
          <span class="text-xs font-semibold mr-1" style="color: var(--muted)">Проверенные шаблоны:</span>
          {#each VERIFIED_STORE_PRESETS as preset (preset.id)}
            <button type="button" class="ed-btn !py-1 !px-2.5 text-xs" onclick={() => applyPreset(preset.id)}>
              {preset.label}
            </button>
          {/each}
          <span class="text-xs mx-0.5" style="color: var(--muted)">|</span>
          <button type="button" class="ed-btn !py-1 !px-2.5 text-xs" onclick={() => applyPreset('auto_html')}>
            Авто HTML
          </button>
          <button type="button" class="ed-btn !py-1 !px-2.5 text-xs" onclick={() => applyPreset('json_api')}>
            JSON API
          </button>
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
