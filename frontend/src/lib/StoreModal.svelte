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
  let templates = $state([]);
  let templateBusy = $state(false);
  let templateMsg = $state('');
  let templateImportInput = $state(null);

  let groupedTemplates = $derived.by(() => {
    const map = new Map();
    for (const tpl of templates) {
      const grp = tpl.group || 'Свои';
      if (!map.has(grp)) map.set(grp, []);
      map.get(grp).push(tpl);
    }
    return Array.from(map.entries()).map(([group, items]) => ({ group, items }));
  });

  async function loadTemplates() {
    try {
      const res = await api('/api/store-templates');
      templates = Array.isArray(res?.templates) ? res.templates : [];
    } catch {
      templates = [];
    }
  }

  $effect(() => {
    if (open) {
      modalSession += 1;
      form = initialStore ? { ...EMPTY_STORE, ...initialStore } : { ...EMPTY_STORE };
      analyzeUrl = initialStore?.url_template || '';
      selectedPresetId = '';
      templateMsg = '';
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
      loadTemplates();
    }
  });

  function applyPreset(presetId) {
    if (!presetId) return;
    const found = templates.find((p) => p.id === presetId);
    if (!found || !found.config) return;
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
    templateMsg = `Применён шаблон «${found.label}».`;
  }

  async function saveCurrentAsTemplate() {
    if (!form.name.trim() || !form.url_template.trim()) {
      errorMsg = 'Для сохранения шаблона заполните название магазина и URL-шаблон.';
      return;
    }
    templateBusy = true;
    errorMsg = '';
    templateMsg = '';
    try {
      const modeLbl = form.kind === 'custom_json' ? 'JSON API' : 'HTML';
      const payload = {
        id: '',
        group: 'Свои',
        label: `${form.name.trim()} (${form.default_currency || 'RUB'}, ${modeLbl})`,
        config: {
          kind: form.kind,
          name: form.name.trim(),
          url_template: form.url_template.trim(),
          default_currency: form.default_currency || 'RUB',
          card_selector: form.card_selector || '',
          title_selector: form.title_selector || '',
          price_selector: form.price_selector || '',
          link_selector: form.link_selector || '',
          desc_selector: form.desc_selector || '',
          items_path: form.items_path || '',
          title_field: form.title_field || '',
          price_field: form.price_field || '',
          url_field: form.url_field || '',
          desc_field: form.desc_field || '',
        },
      };
      const res = await api('/api/store-templates', { method: 'POST', body: payload });
      templates = res.templates || templates;
      if (res.template?.id) selectedPresetId = res.template.id;
      templateMsg = `Шаблон «${res.template?.label || form.name}» сохранён.`;
    } catch (e) {
      errorMsg = e.message;
    } finally {
      templateBusy = false;
    }
  }

  async function deleteSelectedTemplate() {
    if (!selectedPresetId) return;
    const found = templates.find((p) => p.id === selectedPresetId);
    templateBusy = true;
    errorMsg = '';
    templateMsg = '';
    try {
      const res = await api(`/api/store-templates/${encodeURIComponent(selectedPresetId)}`, {
        method: 'DELETE',
      });
      templates = res.templates || [];
      selectedPresetId = '';
      templateMsg = `Шаблон «${found?.label || selectedPresetId}» удалён из списка.`;
    } catch (e) {
      errorMsg = e.message;
    } finally {
      templateBusy = false;
    }
  }

  async function exportTemplatesJson() {
    templateBusy = true;
    errorMsg = '';
    try {
      const resp = await fetch('/api/store-templates/export', { headers: { 'X-SDH-Client': '1' } });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      const text = await resp.text();
      const blob = new Blob([text], { type: 'application/json;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = 'store-templates.json';
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(url);
      templateMsg = `Экспортировано шаблонов: ${templates.length}.`;
    } catch (e) {
      errorMsg = e.message;
    } finally {
      templateBusy = false;
    }
  }

  async function handleImportTemplatesFile(event) {
    const file = event.currentTarget?.files?.[0];
    if (!file) return;
    templateBusy = true;
    errorMsg = '';
    templateMsg = '';
    try {
      const text = await file.text();
      const parsed = JSON.parse(text);
      const res = await api('/api/store-templates/import', { method: 'POST', body: parsed });
      templates = res.templates || templates;
      templateMsg = `Импортировано шаблонов: ${res.imported}.`;
    } catch (e) {
      errorMsg = `Ошибка импорта JSON: ${e.message}`;
    } finally {
      if (event.currentTarget) event.currentTarget.value = '';
      templateBusy = false;
    }
  }

  async function syncTemplatesFromGithub() {
    templateBusy = true;
    errorMsg = '';
    templateMsg = '';
    try {
      const res = await api('/api/store-templates/sync-github', { method: 'POST' });
      templates = res.templates || templates;
      templateMsg = `Обновлено с GitHub: ${res.imported} шаблонов.`;
    } catch (e) {
      errorMsg = e.message;
    } finally {
      templateBusy = false;
    }
  }

  async function resetDefaultTemplates() {
    templateBusy = true;
    errorMsg = '';
    templateMsg = '';
    try {
      const res = await api('/api/store-templates/reset', { method: 'POST' });
      templates = res.templates || templates;
      templateMsg = `Восстановлено стандартных шаблонов: ${res.restored}.`;
    } catch (e) {
      errorMsg = e.message;
    } finally {
      templateBusy = false;
    }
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

        <div class="flex flex-col gap-2 p-2.5 rounded-lg" style="background: var(--surface-2)">
          <div class="flex flex-col sm:flex-row sm:items-center gap-2">
            <label for="store-preset-select" class="text-xs font-semibold shrink-0" style="color: var(--muted)">
              Готовый шаблон:
            </label>
            <select
              id="store-preset-select"
              class="ed-input flex-1 text-xs !py-1.5"
              bind:value={selectedPresetId}
              disabled={templateBusy}
              onchange={(e) => applyPreset(e.currentTarget.value)}
            >
              <option value="">— Выберите площадку ({templates.length}) —</option>
              {#each groupedTemplates as grp (grp.group)}
                <optgroup label={grp.group}>
                  {#each grp.items as preset (preset.id)}
                    <option value={preset.id}>{preset.label}</option>
                  {/each}
                </optgroup>
              {/each}
            </select>
            {#if selectedPresetId}
              <button
                type="button"
                class="ed-btn !py-1.5 !px-2.5 text-xs shrink-0"
                style="color: var(--rose)"
                disabled={templateBusy}
                onclick={deleteSelectedTemplate}
                title="Удалить выбранный шаблон из выпадающего списка"
              >
                Удалить
              </button>
            {/if}
          </div>

          <div class="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              class="ed-btn !py-1 !px-2 text-[11px]"
              disabled={templateBusy}
              onclick={saveCurrentAsTemplate}
              title="Сохранить текущие поля формы в библиотеку шаблонов"
            >
              + В шаблоны
            </button>
            <button
              type="button"
              class="ed-btn !py-1 !px-2 text-[11px]"
              disabled={templateBusy}
              onclick={() => templateImportInput?.click()}
              title="Импортировать шаблоны площадок из JSON-файла"
            >
              Импорт JSON
            </button>
            <input
              bind:this={templateImportInput}
              type="file"
              accept=".json,application/json"
              class="hidden"
              onchange={handleImportTemplatesFile}
            />
            <button
              type="button"
              class="ed-btn !py-1 !px-2 text-[11px]"
              disabled={templateBusy || templates.length === 0}
              onclick={exportTemplatesJson}
              title="Выгрузить все шаблоны в store-templates.json"
            >
              Экспорт JSON
            </button>
            <button
              type="button"
              class="ed-btn !py-1 !px-2 text-[11px]"
              disabled={templateBusy}
              onclick={syncTemplatesFromGithub}
              title="Загрузить актуальный templates/store-templates.json с GitHub без обновления программы"
            >
              Обновить с GitHub
            </button>
            <button
              type="button"
              class="ed-btn !py-1 !px-2 text-[11px]"
              style="color: var(--muted)"
              disabled={templateBusy}
              onclick={resetDefaultTemplates}
              title="Восстановить встроенные шаблоны площадок"
            >
              Сброс
            </button>
          </div>

          {#if templateMsg}
            <div class="text-[11px]" style="color: var(--ok)">{templateMsg}</div>
          {/if}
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
