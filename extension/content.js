/* Steam Store content script for Steam Deal Hunter Companion (Browser MV3 + Steam Desktop Client CEF).
 * Renders an isolated Shadow DOM card above the purchase area with zero innerHTML on external data.
 */
(function () {
  'use strict';

  const ext = globalThis.browser ?? globalThis.chrome;
  const shared = globalThis.SDHShared;
  if (!ext?.runtime?.sendMessage || !shared) return;

  if (globalThis.__SDH_CONTENT_BOOTED__) {
    if (typeof globalThis.__sdh_on_navigate === 'function') {
      globalThis.__sdh_on_navigate();
    }
    return;
  }
  globalThis.__SDH_CONTENT_BOOTED__ = true;

  const isSteamClient = Boolean(globalThis.__SDH_IS_STEAM_CLIENT__);

  const CARD_CSS = `
    :host {
      display: block;
      font-family: "Segoe UI Variable", "Segoe UI", Inter, -apple-system, BlinkMacSystemFont, system-ui, sans-serif;
      color: #e2eaf2;
      --bg: #141c26;
      --surface: #1a2431;
      --surface-hi: #222f40;
      --border: rgba(184, 210, 235, 0.14);
      --fg: #e2eaf2;
      --muted: #8b9db0;
      --accent: #38b2d0;
      --accent-soft: rgba(56, 178, 208, 0.14);
      --accent-bd: rgba(56, 178, 208, 0.36);
      --ok: #34e08a;
      --ok-soft: rgba(52, 224, 138, 0.12);
      --ok-bd: rgba(52, 224, 138, 0.34);
      --amber: #dfa64b;
      --rose: #dc6d7e;
      --rose-soft: rgba(220, 109, 126, 0.14);
      --rose-bd: rgba(220, 109, 126, 0.36);
    }
    * { box-sizing: border-box; }
    .card {
      background: var(--bg);
      border: 1px solid var(--border);
      border-radius: 8px;
      padding: 10px 12px;
      display: flex;
      flex-direction: column;
      gap: 10px;
      font-size: 13px;
      line-height: 1.4;
    }
    .bar {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
    }
    .left {
      display: flex;
      align-items: center;
      gap: 8px;
      min-width: 0;
      flex: 1 1 240px;
    }
    .badge {
      display: inline-flex;
      align-items: center;
      justify-content: center;
      padding: 2px 6px;
      border-radius: 5px;
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 10.5px;
      font-weight: 800;
      background: linear-gradient(145deg, #38b2d0, #2d9eba);
      color: #06171f;
      flex-shrink: 0;
    }
    .headline {
      display: flex;
      flex-wrap: wrap;
      align-items: baseline;
      gap: 6px;
      min-width: 0;
    }
    .price {
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-variant-numeric: tabular-nums;
      font-weight: 700;
      font-size: 14px;
      color: var(--fg);
    }
    .price.cheaper {
      color: var(--ok);
    }
    .price.pricier {
      color: var(--rose);
    }
    .price.steam {
      color: var(--accent);
    }
    .meta {
      font-size: 12px;
      color: var(--muted);
    }
    .savings {
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-variant-numeric: tabular-nums;
      font-size: 11px;
      font-weight: 700;
      padding: 1px 6px;
      border-radius: 999px;
      background: var(--ok-soft);
      color: var(--ok);
      border: 1px solid var(--ok-bd);
      white-space: nowrap;
    }
    .savings.pricier {
      background: var(--rose-soft);
      color: var(--rose);
      border-color: var(--rose-bd);
    }
    .savings.same {
      background: rgba(184, 210, 235, 0.08);
      color: var(--muted);
      border-color: var(--border);
    }
    .savings.steam {
      background: var(--accent-soft);
      color: var(--accent);
      border-color: var(--accent-bd);
    }
    .savings.compact {
      font-size: 10.5px;
      padding: 1px 5px;
    }
    .actions {
      display: flex;
      align-items: center;
      gap: 6px;
      flex-shrink: 0;
    }
    .btn {
      display: inline-flex;
      align-items: center;
      justify-content: center;
      gap: 4px;
      padding: 5px 10px;
      border-radius: 6px;
      font-size: 12px;
      font-weight: 600;
      border: 1px solid var(--border);
      background: var(--surface);
      color: var(--fg);
      cursor: pointer;
      text-decoration: none;
      white-space: nowrap;
      transition: background 120ms ease, border-color 120ms ease;
    }
    .btn:hover:not(:disabled) {
      background: var(--surface-hi);
      border-color: var(--accent-bd);
    }
    .btn:disabled {
      opacity: 0.55;
      cursor: not-allowed;
    }
    .btn-primary {
      background: var(--accent);
      border-color: var(--accent);
      color: #06171f;
      font-weight: 700;
    }
    .btn-primary:hover:not(:disabled) {
      background: #2d9eba;
      border-color: #2d9eba;
    }
    .btn-ok {
      background: var(--ok-soft);
      border-color: var(--ok-bd);
      color: var(--ok);
    }
    .details {
      display: flex;
      flex-direction: column;
      gap: 8px;
      padding-top: 8px;
      border-top: 1px solid var(--border);
    }
    .offer-list {
      display: flex;
      flex-direction: column;
      gap: 5px;
    }
    .offer-row {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
      padding: 6px 8px;
      border-radius: 6px;
      background: var(--surface);
      border: 1px solid var(--border);
    }
    .offer-info {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 6px;
      min-width: 0;
    }
    .chip {
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 10.5px;
      padding: 1px 6px;
      border-radius: 4px;
      background: rgba(184, 210, 235, 0.08);
      color: var(--muted);
      border: 1px solid var(--border);
    }
    .regions {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 5px;
    }
    .reg-chip {
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-variant-numeric: tabular-nums;
      font-size: 11px;
      padding: 2px 7px;
      border-radius: 5px;
      background: var(--surface);
      border: 1px solid var(--border);
      color: var(--fg);
    }
    .reg-chip.cheaper {
      background: var(--ok-soft);
      border-color: var(--ok-bd);
      color: var(--ok);
    }
    .footer {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
      font-size: 11px;
      color: var(--muted);
    }
    .link {
      color: var(--accent);
      text-decoration: none;
      font-weight: 600;
    }
    .link:hover {
      text-decoration: underline;
    }
  `;

  function el(tag, attrs = {}, text = '') {
    const node = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (v === null || v === undefined || v === false) continue;
      if (k === 'class') node.className = v;
      else if (k === 'disabled') node.disabled = Boolean(v);
      else node.setAttribute(k, String(v));
    }
    if (text) node.textContent = text;
    return node;
  }

  function makeExternalLink(rawHref, className, label) {
    const safeHref = shared.safeHttpUrl(rawHref);
    if (!safeHref) return null;
    const link = el(
      'a',
      {
        href: safeHref,
        target: '_blank',
        rel: 'noopener noreferrer',
        class: className,
      },
      label
    );
    if (isSteamClient) {
      link.addEventListener('click', (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        ext.runtime.sendMessage({ type: 'SDH_OPEN_EXTERNAL', url: safeHref });
      });
    }
    return link;
  }

  function mountCardInstance(host, anchor, appId, gameTitle) {
    host.id = 'sdh-steam-root';
    host.setAttribute('data-sdh-appid', String(appId));
    host.style.marginBottom = '12px';
    anchor.parentNode.insertBefore(host, anchor);

    const shadow = host.attachShadow({ mode: 'open' });
    const style = document.createElement('style');
    style.textContent = CARD_CSS;
    shadow.appendChild(style);

    const container = document.createElement('div');
    shadow.appendChild(container);

    const state = {
      loading: true,
      searching: false,
      addingWl: false,
      wlError: '',
      expanded: false,
      errorCode: null,
      errorMsg: '',
      hideWhenOffline: false,
      inWishlist: false,
      activeAccount: null,
      summary: null,
      wishlistItem: null,
      appUrl: `http://127.0.0.1:8765/?q=${encodeURIComponent(gameTitle)}`,
    };

    function isDetached() {
      return !host.isConnected;
    }

    function render() {
      if (isDetached()) return;
      container.textContent = '';

      if ((state.errorCode === 'OFFLINE' || state.errorCode === 'NO_TOKEN') && state.hideWhenOffline) {
        host.style.display = 'none';
        return;
      }
      host.style.display = 'block';

      const card = el('div', { class: 'card' });
      const bar = el('div', { class: 'bar' });
      const left = el('div', { class: 'left' });
      left.appendChild(el('span', { class: 'badge' }, isSteamClient ? 'SDH · STEAM' : 'SDH'));

      const headline = el('div', { class: 'headline' });
      const actions = el('div', { class: 'actions' });

      const accLabel = state.activeAccount
        ? `${state.activeAccount.name} (${state.activeAccount.region})`
        : '';

      if (state.loading) {
        headline.appendChild(el('span', { class: 'meta' }, 'Проверяем кэш Steam Deal Hunter…'));
      } else if (state.errorCode) {
        const msg =
          state.errorCode === 'NO_TOKEN'
            ? 'Укажите токен сопряжения в настройках расширения SDH'
            : state.errorCode === 'DISABLED'
              ? 'Интеграция с расширением выключена в настройках SDH'
              : state.errorCode === 'BAD_TOKEN'
                ? 'Неверный токен SDH — обновите его в настройках расширения'
                : state.errorMsg || 'Локальный SDH не запущен';
        headline.appendChild(el('span', { class: 'meta' }, msg));
        const retryBtn = el('button', { type: 'button', class: 'btn' }, '↻');
        retryBtn.title = 'Повторить подключение';
        retryBtn.addEventListener('click', () => runLookup());
        actions.appendChild(retryBtn);
      } else if (state.searching) {
        headline.appendChild(
          el('span', { class: 'meta' }, `Ищем лучшие цены для «${gameTitle}»…`)
        );
      } else if (state.summary && state.summary.best_offer) {
        const best = state.summary.best_offer;
        const bestTone = shared.classifyOfferPrice(best, state.summary.steam_baseline);
        headline.appendChild(
          el('span', { class: `price ${bestTone.tone}` }, shared.formatRub(best.price_rub))
        );
        if (bestTone.label) {
          headline.appendChild(
            el('span', { class: `savings ${bestTone.tone}` }, bestTone.label)
          );
        }
        const deliv = shared.DELIVERY_LABELS[best.delivery_type] || best.delivery_type;
        const reg = shared.REGION_LABELS[best.region_tag] || best.region_tag;
        headline.appendChild(
          el('span', { class: 'meta' }, `${best.source_name} · ${deliv} · ${reg}`)
        );

        const openBestLink = makeExternalLink(best.url, 'btn btn-primary', 'Открыть ↗');
        if (openBestLink) {
          actions.appendChild(openBestLink);
        }
        const toggleBtn = el(
          'button',
          { type: 'button', class: 'btn' },
          state.expanded ? 'Скрыть ▴' : 'Подробнее ▾'
        );
        toggleBtn.addEventListener('click', () => {
          state.expanded = !state.expanded;
          render();
        });
        actions.appendChild(toggleBtn);

        const refreshBtn = el('button', { type: 'button', class: 'btn', disabled: state.searching }, '↻');
        refreshBtn.title = 'Обновить поиск цен';
        refreshBtn.addEventListener('click', () => runSearch(false));
        actions.appendChild(refreshBtn);

        appendWishlistButton(actions);
      } else {
        const promptText = state.summary
          ? `Совместимых предложений дешевле не найдено (${accLabel || 'аккаунт'})`
          : `Проверить цены${accLabel ? ` под «${accLabel}»` : ''}`;
        headline.appendChild(el('span', { class: 'meta' }, promptText));

        const searchBtn = el(
          'button',
          { type: 'button', class: 'btn btn-primary', disabled: state.searching },
          'Найти цены'
        );
        searchBtn.addEventListener('click', () => runSearch(false));
        actions.appendChild(searchBtn);

        if (state.summary && state.summary.steam_regional?.length) {
          const regBtn = el(
            'button',
            { type: 'button', class: 'btn' },
            state.expanded ? 'Скрыть ▴' : 'Регионы ▾'
          );
          regBtn.addEventListener('click', () => {
            state.expanded = !state.expanded;
            render();
          });
          actions.appendChild(regBtn);
        }

        appendWishlistButton(actions);
      }

      left.appendChild(headline);
      bar.appendChild(left);
      bar.appendChild(actions);
      card.appendChild(bar);

      if (state.expanded && state.summary) {
        const details = el('div', { class: 'details' });

        if (state.summary.top_offers?.length) {
          const list = el('div', { class: 'offer-list' });
          for (const off of state.summary.top_offers) {
            const row = el('div', { class: 'offer-row' });
            const info = el('div', { class: 'offer-info' });
            info.appendChild(el('strong', {}, off.source_name || off.source));
            info.appendChild(
              el('span', { class: 'chip' }, shared.DELIVERY_LABELS[off.delivery_type] || off.delivery_type)
            );
            info.appendChild(
              el('span', { class: 'chip' }, shared.REGION_LABELS[off.region_tag] || off.region_tag)
            );
            row.appendChild(info);

            const right = el('div', { class: 'actions' });
            const offTone = shared.classifyOfferPrice(off, state.summary.steam_baseline);
            if (offTone.shortLabel) {
              right.appendChild(
                el('span', { class: `savings compact ${offTone.tone}` }, offTone.shortLabel)
              );
            }
            right.appendChild(
              el('span', { class: `price ${offTone.tone}` }, shared.formatRub(off.price_rub))
            );
            const offLink = makeExternalLink(off.url, 'btn', '↗');
            if (offLink) {
              right.appendChild(offLink);
            }
            row.appendChild(right);
            list.appendChild(row);
          }
          details.appendChild(list);
        }

        if (state.summary.steam_regional?.length) {
          const regRow = el('div', { class: 'regions' });
          const accBase = state.summary.steam_baseline?.price_rub;
          for (const r of state.summary.steam_regional) {
            const cheaper = typeof accBase === 'number' && typeof r.price_rub === 'number' && r.price_rub < accBase - 1;
            regRow.appendChild(
              el(
                'span',
                { class: cheaper ? 'reg-chip cheaper' : 'reg-chip' },
                `${r.region}: ${shared.formatRub(r.price_rub)}`
              )
            );
          }
          details.appendChild(regRow);
        }

        const footer = el('div', { class: 'footer' });
        footer.appendChild(
          el(
            'span',
            {},
            accLabel ? `Аккаунт: ${accLabel}` : 'Локальный Steam Deal Hunter'
          )
        );
        const fullAppLink = makeExternalLink(
          state.appUrl,
          'link',
          'Открыть полный разбор в SDH ↗'
        );
        if (fullAppLink) {
          footer.appendChild(fullAppLink);
        }
        details.appendChild(footer);
        card.appendChild(details);
      }

      container.appendChild(card);
    }

    function appendWishlistButton(actions) {
      const wlBtn = el(
        'button',
        {
          type: 'button',
          class: state.inWishlist ? 'btn btn-ok' : 'btn',
          disabled: state.addingWl || state.inWishlist,
          title: state.wlError || '',
        },
        state.inWishlist ? '★ В вишлисте' : state.addingWl ? '…' : state.wlError ? '⚠ Повторить' : '+ Вишлист'
      );
      if (!state.inWishlist) {
        wlBtn.addEventListener('click', () => addWishlist());
      }
      actions.appendChild(wlBtn);
    }

    async function sendRuntimeMessage(payload) {
      try {
        return await ext.runtime.sendMessage(payload);
      } catch (err) {
        return {
          ok: false,
          code: 'DISCONNECTED',
          error:
            (err && err.message) ||
            'Связь с расширением или локальным SDH прервана. Повторите попытку.',
        };
      }
    }

    async function runLookup() {
      state.loading = true;
      state.errorCode = null;
      state.errorMsg = '';
      state.wlError = '';
      render();

      const res = await sendRuntimeMessage({
        type: 'SDH_LOOKUP',
        appId,
        query: gameTitle,
      });
      if (isDetached()) return;
      state.loading = false;
      if (!res || !res.ok) {
        state.errorCode = res?.code || 'OFFLINE';
        state.errorMsg = res?.error || 'Локальный SDH не запущен.';
        state.hideWhenOffline = Boolean(res?.hideWhenOffline);
        if (res?.appUrl) state.appUrl = res.appUrl;
        render();
        return;
      }

      state.hideWhenOffline = Boolean(res.hideWhenOffline);
      state.inWishlist = Boolean(res.in_wishlist);
      state.wishlistItem = res.wishlist_item || null;
      state.activeAccount = res.active_account || null;
      state.summary = res.summary || null;
      if (res.appUrl) state.appUrl = res.appUrl;
      render();

      if (!state.summary && res.autoSearchFast) {
        runSearch(true);
      }
    }

    async function runSearch(fastDeterministic) {
      state.searching = true;
      state.errorCode = null;
      render();

      const res = await sendRuntimeMessage({
        type: 'SDH_SEARCH',
        query: gameTitle,
        fastDeterministic: Boolean(fastDeterministic),
      });
      if (isDetached()) return;
      state.searching = false;
      if (!res || !res.ok) {
        state.errorCode = res?.code || 'ERROR';
        state.errorMsg = res?.error || 'Ошибка поиска цен.';
        render();
        return;
      }
      state.summary = res.summary || null;
      state.activeAccount = res.active_account || state.activeAccount;
      if (res.appUrl) state.appUrl = res.appUrl;
      state.expanded = Boolean(state.summary?.top_offers?.length || state.summary?.steam_regional?.length);
      render();
    }

    async function addWishlist() {
      state.addingWl = true;
      state.wlError = '';
      render();
      const res = await sendRuntimeMessage({
        type: 'SDH_ADD_WISHLIST',
        query: gameTitle,
        appId,
      });
      if (isDetached()) return;
      state.addingWl = false;
      if (res && res.ok) {
        state.inWishlist = true;
        state.wlError = '';
      } else {
        state.wlError = res?.error || 'Не удалось добавить в вишлист.';
      }
      render();
    }

    runLookup();
  }

  function domMatchesAppId(appId) {
    const target = String(appId);
    const canon = document.querySelector('link[rel="canonical"]');
    if (canon) {
      const canonId = shared.parseSteamAppId(canon.getAttribute('href') || '');
      if (canonId && String(canonId) !== target) return false;
    }
    const purchaseInput = document.querySelector('#game_area_purchase input[name="appid"]');
    if (purchaseInput && purchaseInput.value && /^\d+$/.test(purchaseInput.value.trim())) {
      if (purchaseInput.value.trim() !== target) return false;
    }
    const purchaseBlock = document.querySelector('#game_area_purchase [data-appid]');
    if (purchaseBlock) {
      const attr = String(purchaseBlock.getAttribute('data-appid') || '').trim();
      if (/^\d+$/.test(attr) && attr !== target) return false;
    }
    return true;
  }

  function tryMountForCurrentPage() {
    const hostName = String(window.location.hostname || '');
    if (hostName && !/^(?:store\.steampowered\.com|localhost|127\.0\.0\.1)$/i.test(hostName)) {
      return true;
    }

    const appId = shared.parseSteamAppId(window.location.href);
    const existing = document.getElementById('sdh-steam-root');
    if (!appId) {
      if (existing) existing.remove();
      return true;
    }

    if (existing) {
      if (existing.getAttribute('data-sdh-appid') === String(appId) && existing.isConnected) {
        return true;
      }
      existing.remove();
    }

    if (!domMatchesAppId(appId)) {
      return false;
    }

    const anchor =
      document.querySelector('#game_area_purchase .game_area_purchase_game_wrapper') ||
      document.querySelector('#game_area_purchase .game_area_purchase_game') ||
      document.querySelector('#game_area_purchase');
    if (!anchor || !anchor.parentNode) return false;

    const titleEl = document.querySelector('#appHubAppName');
    const gameTitle = shared.cleanSteamTitle(titleEl ? titleEl.textContent : document.title);
    if (!gameTitle) return false;

    const host = document.createElement('div');
    mountCardInstance(host, anchor, appId, gameTitle);
    // Guard against late SPA DOM replacement in Steam Client CEF detaching our freshly mounted card.
    setTimeout(() => {
      if (!host.isConnected && shared.parseSteamAppId(window.location.href) === appId) {
        scheduleMount();
      }
    }, 600);
    return true;
  }

  let activeObserver = null;
  let activeObserverTimer = null;

  function stopObserver() {
    if (activeObserver) {
      activeObserver.disconnect();
      activeObserver = null;
    }
    if (activeObserverTimer) {
      clearTimeout(activeObserverTimer);
      activeObserverTimer = null;
    }
  }

  function scheduleMount() {
    stopObserver();
    if (tryMountForCurrentPage()) return;

    const rootTarget = document.documentElement || document.body;
    if (!rootTarget || typeof MutationObserver === 'undefined') return;

    let rafPending = false;
    activeObserver = new MutationObserver(() => {
      if (rafPending) return;
      rafPending = true;
      requestAnimationFrame(() => {
        rafPending = false;
        if (tryMountForCurrentPage()) {
          stopObserver();
        }
      });
    });
    activeObserver.observe(rootTarget, { childList: true, subtree: true });
    activeObserverTimer = setTimeout(stopObserver, 15000);
  }

  globalThis.__sdh_on_navigate = scheduleMount;
  window.addEventListener('popstate', scheduleMount);

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', scheduleMount, { once: true });
  } else {
    scheduleMount();
  }
})();
