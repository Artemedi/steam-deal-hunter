<script>
  import { displayCurrency, DISPLAY_CURRENCIES, displaySymbol, hasCurrencyRate, fmtMoney, fmtDelta, toDisplayMoney, toStoredMoney, formatDisplayRate } from './lib/money.svelte.js';
  import { onMount, flushSync } from 'svelte';
  import {
    api,
    fmtNative,
    fmtDate,
    isLocalProvider,
    safeExternalUrl,
    PROVIDER_PRESETS,
    REGION_LABELS,
    REGION_TO_CURRENCY,
    CUSTOM_REGION_TAGS,
    QUICK_GAMES,
  } from './lib/api.js';
  import {
    DEFAULT_PALETTES,
    loadSavedPalette,
    applyPaletteToDocument,
  } from './lib/palette.js';
  import PriceRadar from './lib/PriceRadar.svelte';
  import OffersTable from './lib/OffersTable.svelte';
  import CommandPalette from './lib/CommandPalette.svelte';
  import StoreModal from './lib/StoreModal.svelte';
  import PaletteCustomizer from './lib/PaletteCustomizer.svelte';
  import FxWidget from './lib/FxWidget.svelte';

  // ---------- Global Reactive State (Svelte 5 Runes) ----------
  let loadingBoot = $state(true);
  let bootError = $state('');
  let activeView = $state('search'); // 'search' | 'wishlist' | 'accounts' | 'stores' | 'settings'
  let theme = $state(
    (() => {
      try {
        return localStorage.getItem('sdh_theme') === 'light' ? 'light' : 'dark';
      } catch {
        return 'dark';
      }
    })()
  );
  let customPalettes = $state({
    dark: loadSavedPalette('dark'),
    light: loadSavedPalette('light'),
  });
  let cmdOpen = $state(false);
  let toast = $state(null);
  let toastTimer = null;

  // Bootstrap Data
  let appVersion = $state('0.5.0');
  let updateStatus = $state(null);
  let extSettings = $state({ enabled: false, token: '', has_token: false });
  let extBusy = $state(false);
  let extShowToken = $state(false);
  let steamClient = $state({
    enabled: false,
    cdp_port: 28765,
    auto_search_fast: false,
    cef_flag: {
      steam_detected: false,
      cef_flag_present: false,
      steam_dirs: [],
      flag_paths: [],
      launcher_configured: false,
      launcher_port: null,
      launcher_path: null,
    },
    runtime: {
      cdp_reachable: false,
      port_conflict: false,
      steam_launched_port: null,
      browser_version: null,
      attached_tabs: 0,
      last_injected_app: null,
      last_error: null,
    },
  });
  let steamPortDraft = $state(28765);
  let steamBusy = $state(false);
  let steamRestartBusy = $state(false);
  let settings = $state({
    has_api_key: false,
    api_key_masked: '',
    api_provider: 'openrouter',
    api_base_url: 'https://openrouter.ai/api/v1',
    has_steam_api_key: false,
    steam_api_key_masked: '',
    model: 'nvidia/nemotron-3.5-super-vl:free',
    fallback_models: [],
    free_only: true,
    edition_delta_pct: 15,
    default_matcher_mode: 'hybrid_all',
    default_search_mode: 'account_only',
    show_debug_info: false,
    show_price_scale: true,
    history_limit: 50,
    wishlist_concurrency: 3,
  });
  let accounts = $state([]);
  let stores = $state([]);
  let wishlist = $state([]);
  let history = $state([]);
  let llmProfiles = $state([]);
  let fxRates = $state({});
  let fxSource = $state('fallback');

  // Search State
  let searchQuery = $state('');
  let searchInputEl = $state(null);
  let activeAccountId = $state(null);
  let searchMode = $state('account_only');
  let matcherMode = $state('hybrid_all');
  let customRegions = $state(['RU_CIS', 'CIS_NO_RU', 'KZ_ONLY', 'GLOBAL']);
  let showTuning = $state(false);
  let searching = $state(false);
  let searchError = $state('');
  let searchResult = $state(null);
  let resultTab = $state('account');
  let searchSeq = 0;
  let searchAbort = null;

  // Quick Onboarding Banner
  let quickKey = $state('');
  let quickSaving = $state(false);
  let bannerDismissed = $state(false);

  // Wishlist State
  let wlAccountFilter = $state('all');
  let wlTextFilter = $state('');
  let wlSort = $state('added_desc');
  let wlShowHistory = $state(false);
  let wlHideOwned = $state(false);
  let wlNewQuery = $state('');
  let wlNewTarget = $state('');
  let wlBatchRunning = $state(false);
  let wlBatchDone = $state(0);
  let wlBatchTotal = $state(0);
  let wlStopRequested = $state(false);
  let wlImporting = $state(false);
  let checkingWlIds = $state([]);
  let wlAbortController = null;

  // Account Form State
  const EMPTY_ACC = {
    id: null,
    name: '',
    region: 'RU',
    currency: 'RUB',
    allow_gifts: true,
    allow_keys: true,
    steam_profile_url: '',
    steam_id64: '',
    notes: '',
    is_default: false,
    is_friend: false,
    profile_country: '',
  };
  let accForm = $state({ ...EMPTY_ACC });
  let accBusyId = $state(null);
  let savingAccount = $state(false);
  let probingProfiles = $state(false);
  let accNameError = $state('');

  // Store Modal State
  const BUILTIN_STORE_IDS = ['steam_official', 'plati', 'igrovoy_rt', 'iwillplay', 'ggsel', 'keysforgamers'];
  let storeModalOpen = $state(false);
  let editingStore = $state(null);
  let restoringBuiltins = $state(false);

  // Settings Form State
  let setProvider = $state('openrouter');
  let setBaseUrl = $state('https://openrouter.ai/api/v1');
  let setApiKey = $state('');
  let setModel = $state('nvidia/nemotron-3.5-super-vl:free');
  let setFreeOnly = $state(true);
  let setDeltaPct = $state(15);
  let setDefMatcher = $state('hybrid_all');
  let setDefSearch = $state('account_only');
  let setShowDebugInfo = $state(false);
  let setShowPriceScale = $state(true);
  let setHistoryLimit = $state(50);
  let setWishlistConcurrency = $state(3);
  let setSteamKey = $state('');
  let newProfileName = $state('');
  let savingProfile = $state(false);
  let loadedModels = $state([]);
  let loadingModels = $state(false);
  let testingLlm = $state(false);
  let llmTestReport = $state(null);
  let exportingConfig = $state(false);
  let importingConfig = $state(false);
  let configFileInput = $state(null);
  let savingSettings = $state(false);

  // ---------- Derived State ----------
  let ownAccounts = $derived(accounts.filter((a) => !a.is_friend));
  let friendAccounts = $derived(accounts.filter((a) => a.is_friend));
  let activeAccount = $derived(
    accounts.find((a) => a.id === activeAccountId) ||
      accounts.find((a) => !a.is_friend && a.is_default) ||
      ownAccounts[0] ||
      accounts.find((a) => a.is_default) ||
      accounts[0] ||
      null
  );

  let llmReady = $derived(
    Boolean(settings.has_api_key) || isLocalProvider(settings.api_provider, settings.api_base_url)
  );

  let enabledStoresCount = $derived(stores.filter((s) => s.enabled).length);
  let missingBuiltinsCount = $derived(
    BUILTIN_STORE_IDS.filter((id) => !stores.some((s) => s.id === id)).length
  );
  let activePalette = $derived(customPalettes[theme] || DEFAULT_PALETTES[theme]);
  let updateReleaseUrl = $derived(
    updateStatus?.update_available ? safeExternalUrl(updateStatus.release_url) : null
  );
  let effectiveSearchFx = $derived(
    searchResult?.fx_rates && Object.keys(searchResult.fx_rates).length
      ? searchResult.fx_rates
      : fxRates
  );

  $effect(() => {
    displayCurrency.rates = { ...fxRates, ...(activeView === 'search' ? effectiveSearchFx : {}) };
  });

  $effect(() => {
    try { localStorage.setItem('sdh_display_currency', displayCurrency.code); } catch { /* Storage may be unavailable. */ }
  });

  function changeDisplayCurrency(code) {
    if (!hasCurrencyRate(code)) return;
    const targetRub = toStoredMoney(wlNewTarget);
    displayCurrency.code = code;
    if (wlNewTarget !== '' && wlNewTarget != null) {
      wlNewTarget = targetRub === null ? '' : Number(toDisplayMoney(targetRub).toFixed(2));
    }
  }

  let heroBest = $derived.by(() => {
    const bs = searchResult?.best_standard;
    const price = bs?.offer?.price_rub;
    if (!bs || price == null) return null;
    const isSteamOfficial = bs.offer?.source === 'steam_official';
    const sb = searchResult?.steam_baseline;
    const accPrice =
      sb?.account_region_price?.available && sb?.account_region_price?.price_rub != null
        ? Number(sb.account_region_price.price_rub)
        : null;
    const regPrice = sb?.regular_price_rub != null ? Number(sb.regular_price_rub) : null;
    if (isSteamOfficial) {
      return {
        tone: 'steam',
        topLabel: 'Офиц. Steam',
        vsRegularPct: null,
      };
    }
    if (accPrice == null || accPrice <= 0) {
      return {
        tone: 'neutral',
        topLabel: '',
        vsRegularPct: null,
      };
    }
    const diffVsSteam = price - accPrice;
    const pctVsSteam = Math.round((diffVsSteam / accPrice) * 100);
    if (diffVsSteam < -1) {
      const vsReg =
        regPrice && regPrice > accPrice + 1
          ? Math.round((1 - price / regPrice) * 1000) / 10
          : null;
      return {
        tone: 'cheaper',
        topLabel: `${fmtDelta(diffVsSteam)} (${pctVsSteam}% к Steam)`,
        vsRegularPct: vsReg && vsReg > 0 ? vsReg : null,
      };
    }
    if (diffVsSteam > 1) {
      return {
        tone: 'pricier',
        topLabel: `${fmtDelta(diffVsSteam)} (+${Math.abs(pctVsSteam)}% к Steam)`,
        vsRegularPct: null,
      };
    }
    return {
      tone: 'same',
      topLabel: '= цене Steam',
      vsRegularPct: null,
    };
  });

  let heroDeluxe = $derived(searchResult?.best_expanded ? deluxeDeltaInfo(searchResult) : null);
  let dlcOffers = $derived((searchResult?.rejected_offers || []).filter((e) => e.verdict?.edition_tier === 'dlc'));
  let trashOffers = $derived((searchResult?.rejected_offers || []).filter((e) => e.verdict?.edition_tier !== 'dlc'));
  let unpricedSteamNote = $derived.by(() => {
    const sb = searchResult?.steam_baseline;
    if (!sb || sb.available_in_account_region) return '';
    const rows = searchResult?.steam_regional || [];
    const accRow = rows.find((r) => (r.region || '').toUpperCase() === (sb.region || '').toUpperCase());
    const candidate = accRow?.note || rows.find((r) => /Ещё не выш|Бесплатн/.test(r.note || ''))?.note || '';
    return candidate;
  });

  // Sidebar collapsible "Ящик стола" (collapsed by default)
  let sidebarDrawerOpen = $state(localStorage.getItem('sdh_sidebar_drawer') === '1');
  function toggleSidebarDrawer() {
    sidebarDrawerOpen = !sidebarDrawerOpen;
    localStorage.setItem('sdh_sidebar_drawer', sidebarDrawerOpen ? '1' : '0');
  }

  // Dynamic count of non-empty hero verdict cards so there are NEVER empty dead boxes in the center
  let verdictGridColsClass = $derived.by(() => {
    if (!searchResult) return 'md:grid-cols-2';
    let count = 1; // Card 1: Best offer for active account
    if (searchResult.steam_baseline) count += 1; // Card 2: Official Steam Baseline
    if (searchResult.best_expanded) count += 1; // Card 3: Deluxe/GOTY (only if present!)
    if (searchResult.search_mode !== 'account_only' && searchResult.best_other_region) count += 1; // Card 4
    if (count >= 4) return 'sm:grid-cols-2 xl:grid-cols-4';
    if (count === 3) return 'md:grid-cols-3';
    return 'md:grid-cols-2';
  });

  let filteredWishlist = $derived.by(() => {
    let list = [...wishlist];
    if (wlAccountFilter !== 'all') {
      const aid = Number(wlAccountFilter);
      const selectedAcc = accounts.find((a) => a.id === aid);
      list = list.filter((w) =>
        selectedAcc?.is_friend ? w.account_id === aid : w.account_id === aid || w.account_id === null
      );
    }
    if (wlHideOwned) {
      list = list.filter((w) => !(w.owned_on_accounts && w.owned_on_accounts.length > 0));
    }
    const q = wlTextFilter.trim().toLowerCase();
    if (q) {
      list = list.filter((w) => w.query.toLowerCase().includes(q));
    }
    list.sort((a, b) => {
      if (wlSort === 'name_asc') return a.query.localeCompare(b.query, 'ru');
      if (wlSort === 'best_asc') return (a.last_best_price_rub ?? 999999) - (b.last_best_price_rub ?? 999999);
      if (wlSort === 'steam_asc') return (a.last_steam_price_rub ?? 999999) - (b.last_steam_price_rub ?? 999999);
      if (wlSort === 'checked_desc') return String(b.last_checked_at || '').localeCompare(String(a.last_checked_at || ''));
      if (wlSort === 'savings_pct_desc') {
        const pa = a.last_steam_price_rub > 0 && a.last_best_price_rub != null
          ? ((a.last_steam_price_rub - a.last_best_price_rub) / a.last_steam_price_rub) * 100
          : -999999;
        const pb = b.last_steam_price_rub > 0 && b.last_best_price_rub != null
          ? ((b.last_steam_price_rub - b.last_best_price_rub) / b.last_steam_price_rub) * 100
          : -999999;
        if (Math.abs(pb - pa) > 0.01) return pb - pa;
        const sa =
          a.last_steam_price_rub > 0 && a.last_best_price_rub != null
            ? a.last_steam_price_rub - a.last_best_price_rub
            : -999999;
        const sb =
          b.last_steam_price_rub > 0 && b.last_best_price_rub != null
            ? b.last_steam_price_rub - b.last_best_price_rub
            : -999999;
        return sb - sa;
      }
      if (wlSort === 'savings_desc') {
        const sa =
          a.last_steam_price_rub > 0 && a.last_best_price_rub != null
            ? a.last_steam_price_rub - a.last_best_price_rub
            : -999999;
        const sb =
          b.last_steam_price_rub > 0 && b.last_best_price_rub != null
            ? b.last_steam_price_rub - b.last_best_price_rub
            : -999999;
        return sb - sa;
      }
      return (b.id || 0) - (a.id || 0);
    });
    return list.map((it) => ({
      ...it,
      _sav: wishlistSavings(it),
      _regOk: isWlRegionCompat(it),
      _delta: wishlistDelta(it),
    }));
  });

  function wishlistAccountName(accId) {
    if (!accId) return '';
    return accounts.find((a) => a.id === accId)?.name || '';
  }

  function wishlistSavings(item) {
    if (!item?.last_steam_price_rub || item.last_steam_price_rub <= 0 || item.last_best_price_rub == null) {
      return null;
    }
    const diffRub = item.last_best_price_rub - item.last_steam_price_rub;
    const diffPct = Math.round(((item.last_best_price_rub - item.last_steam_price_rub) / item.last_steam_price_rub) * 100);
    return { diffRub, diffPct };
  }

  function wishlistDelta(item) {
    if (item?.prev_best_price_rub == null || item?.last_best_price_rub == null) return null;
    return item.last_best_price_rub - item.prev_best_price_rub;
  }

  function wishlistMetaParts(item) {
    const parts = [];
    if (wlAccountFilter === 'all') {
      const an = wishlistAccountName(item.account_id);
      if (an) parts.push(an);
    }
    if (item.target_price_rub) parts.push(`Цель ≤ ${fmtMoney(item.target_price_rub)}`);
    if (item.last_checked_at) parts.push(fmtDate(item.last_checked_at));
    return parts.join(' · ');
  }

  function toggleWishlistSort(col) {
    if (col === 'name') wlSort = 'name_asc';
    else if (col === 'steam') wlSort = 'steam_asc';
    else if (col === 'best') wlSort = 'best_asc';
    else if (col === 'savings') wlSort = wlSort === 'savings_pct_desc' ? 'savings_desc' : 'savings_pct_desc';
  }

  function setTheme(next) {
    theme = next;
    document.documentElement.setAttribute('data-theme', next);
    localStorage.setItem('sdh_theme', next);
    applyPaletteToDocument(customPalettes[next] || DEFAULT_PALETTES[next], next);
  }

  function updateThemePalette(newColors) {
    customPalettes = { ...customPalettes, [theme]: newColors };
    localStorage.setItem(`sdh_palette_${theme}`, JSON.stringify(newColors));
    applyPaletteToDocument(newColors, theme);
  }

  function resetThemePalette() {
    const def = { ...DEFAULT_PALETTES[theme] };
    customPalettes = { ...customPalettes, [theme]: def };
    localStorage.removeItem(`sdh_palette_${theme}`);
    applyPaletteToDocument(def, theme);
  }

  $effect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    localStorage.setItem('sdh_theme', theme);
    applyPaletteToDocument(customPalettes[theme] || DEFAULT_PALETTES[theme], theme);
  });

  $effect(() => {
    if (activeView !== 'settings' || !steamClient.enabled) return;
    const timer = setInterval(() => {
      if (!steamBusy) loadSteamClientSettings();
    }, 4000);
    return () => clearInterval(timer);
  });

  function navigateTo(view) {
    if (document.startViewTransition && activeView !== view) {
      document.startViewTransition(() => {
        flushSync(() => {
          activeView = view;
        });
      });
    } else {
      activeView = view;
    }
  }

  function showToast(msg, tone = 'ok') {
    toast = { msg, tone };
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toast = null;
    }, tone === 'err' ? 5000 : 3600);
  }

  function getLlmFallbackToastMessage(sr) {
    if (!sr) return null;
    const eff = String(sr.effective_matcher || '');
    if (eff.includes('fallback')) {
      return 'Нет доступа к LLM — использован локальный фильтр';
    }
    if (sr.notice && sr.matcher_mode !== 'deterministic' && eff === 'deterministic') {
      return 'LLM не настроена — использован локальный фильтр';
    }
    if (sr.notice) {
      return 'Нет доступа к LLM — использован локальный фильтр';
    }
    return null;
  }

  function syncSettingsForm(s) {
    setProvider = s.api_provider || 'openrouter';
    setBaseUrl = s.api_base_url || 'https://openrouter.ai/api/v1';
    setModel = s.model || 'nvidia/nemotron-3.5-super-vl:free';
    setFreeOnly = Boolean(s.free_only);
    setDeltaPct = s.edition_delta_pct ?? 15;
    setDefMatcher = s.default_matcher_mode || 'hybrid_all';
    setDefSearch = s.default_search_mode || 'account_only';
    setShowDebugInfo = Boolean(s.show_debug_info);
    setShowPriceScale = s.show_price_scale !== false;
    setHistoryLimit = s.history_limit ?? 50;
    setWishlistConcurrency = s.wishlist_concurrency ?? 3;
    setApiKey = '';
    setSteamKey = '';
  }

  async function refreshUpdateStatus() {
    try {
      const data = await api('/api/update-status');
      if (data && typeof data === 'object') updateStatus = data;
    } catch {
      // Silent: never bother the user if update status check fails
    }
  }

  async function loadBootstrap() {
    loadingBoot = true;
    bootError = '';
    try {
      const data = await api('/api/bootstrap');
      if (data.version) appVersion = data.version;
      if (data.update_status) updateStatus = data.update_status;
      settings = data.settings;
      accounts = data.accounts || [];
      stores = data.stores || [];
      wishlist = data.wishlist || [];
      history = data.history || [];
      llmProfiles = data.llm_profiles || [];
      fxRates = data.fx_rates || {};
      fxSource = data.fx_source || 'fallback';

      const defAcc = accounts.find((a) => a.is_default) || accounts[0];
      if (defAcc && !activeAccountId) activeAccountId = defAcc.id;
      searchMode = settings.default_search_mode || 'account_only';
      matcherMode = settings.default_matcher_mode || 'hybrid_all';
      syncSettingsForm(settings);
      loadExtensionSettings();
      loadSteamClientSettings();
    } catch (err) {
      bootError = err.message || 'Не удалось связаться с локальным сервером.';
      showToast(`Ошибка загрузки: ${err.message}`, 'err');
    } finally {
      loadingBoot = false;
    }
  }

  async function loadExtensionSettings() {
    try {
      const res = await api('/api/settings/extension');
      if (res && typeof res === 'object') extSettings = res;
    } catch {
      // Ignore if running on older backend without extension API
    }
  }

  let steamClientSeq = 0;

  async function updateExtensionIntegration(payload, okMsg) {
    extBusy = true;
    try {
      extSettings = await api('/api/settings/extension', {
        method: 'POST',
        body: payload,
      });
      showToast(okMsg);
      return true;
    } catch (err) {
      showToast(err.message, 'err');
      return false;
    } finally {
      extBusy = false;
    }
  }

  async function copyExtensionToken() {
    if (!extSettings.token) return;
    try {
      await navigator.clipboard.writeText(extSettings.token);
      showToast('Токен расширения скопирован');
    } catch {
      extShowToken = true;
      showToast('Не удалось скопировать — выделите токен вручную', 'err');
    }
  }

  async function loadSteamClientSettings() {
    const seq = ++steamClientSeq;
    try {
      const res = await api('/api/settings/steam-client');
      if (seq !== steamClientSeq) return;
      if (res && typeof res === 'object') {
        const prevPort = steamClient?.cdp_port;
        steamClient = res;
        if (prevPort !== res.cdp_port || !steamPortDraft) {
          steamPortDraft = res.cdp_port || 28765;
        }
      }
    } catch {
      // Ignore if running on older backend
    }
  }

  async function updateSteamClientIntegration(payload, okMsg) {
    const seq = ++steamClientSeq;
    steamBusy = true;
    try {
      const res = await api('/api/settings/steam-client', {
        method: 'POST',
        body: payload,
      });
      if (seq === steamClientSeq && res && typeof res === 'object') {
        steamClient = res;
        steamPortDraft = res.cdp_port || 28765;
      }
      if (okMsg) showToast(okMsg);
      return true;
    } catch (err) {
      showToast(err.message, 'err');
      return false;
    } finally {
      steamBusy = false;
    }
  }

  async function toggleSteamClientMaster(nextEnabled, checkboxEl = null) {
    const needSetup =
      nextEnabled &&
      steamClient.cef_flag?.steam_detected &&
      (!steamClient.cef_flag?.cef_flag_present ||
        steamClient.cef_flag?.launcher_port !== steamClient.cdp_port);
    const payload = needSetup
      ? { enabled: true, configure_cef_flag: true }
      : { enabled: nextEnabled };
    const ok = await updateSteamClientIntegration(payload, null);
    if (!ok) {
      if (checkboxEl) checkboxEl.checked = Boolean(steamClient.enabled);
      return;
    }
    if (!nextEnabled) {
      showToast('Интеграция с клиентом Steam выключена');
    } else if (steamClient.runtime?.cdp_reachable) {
      showToast(`Интеграция с клиентом Steam подключена (порт ${steamClient.cdp_port})`);
    } else if (needSetup) {
      showToast(`Выбран свободный порт ${steamClient.cdp_port} — нажмите «Перезапустить Steam»`);
    } else {
      showToast('Интеграция включена — ожидание клиента Steam');
    }
  }

  async function restartSteamWithBridge() {
    steamRestartBusy = true;
    try {
      const res = await api('/api/settings/steam-client/restart-steam', {
        method: 'POST',
      });
      if (res && typeof res === 'object') {
        steamClient = res;
        steamPortDraft = res.cdp_port || 28765;
      }
      showToast(
        res?.message || `Клиент Steam перезапускается на свободном порту ${steamClient.cdp_port}`
      );
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      steamRestartBusy = false;
    }
  }

  onMount(() => {
    loadBootstrap().then(() => {
      try {
        const q = new URLSearchParams(window.location.search).get('q')?.trim();
        if (q) {
          searchQuery = q;
          runSearch(q);
          window.history.replaceState({}, '', window.location.pathname);
        }
      } catch {
        // Ignore malformed URL params
      }
    });
    // Backend checks GitHub on startup; re-read local cached status once after 4s and hourly thereafter.
    const initialUpdateTimer = setTimeout(refreshUpdateStatus, 4000);
    const hourlyUpdateTimer = setInterval(refreshUpdateStatus, 60 * 60 * 1000);

    const onKey = (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        if (storeModalOpen) return;
        e.preventDefault();
        cmdOpen = !cmdOpen;
        return;
      }
      const tag = document.activeElement?.tagName?.toLowerCase();
      const inInput = tag === 'input' || tag === 'textarea' || tag === 'select';
      if (inInput || cmdOpen || storeModalOpen || e.ctrlKey || e.metaKey || e.altKey) return;

      if (e.key === '/') {
        e.preventDefault();
        navigateTo('search');
        queueMicrotask(() => searchInputEl?.focus());
      } else if (e.key === '1') navigateTo('search');
      else if (e.key === '2') navigateTo('wishlist');
      else if (e.key === '3') navigateTo('accounts');
      else if (e.key === '4') navigateTo('stores');
      else if (e.key === '5') navigateTo('settings');
    };

    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('keydown', onKey);
      clearTimeout(initialUpdateTimer);
      clearInterval(hourlyUpdateTimer);
    };
  });

  // ---------- Search Actions ----------
  async function runSearch(overrideQuery = null) {
    const q = (overrideQuery !== null ? overrideQuery : searchQuery).trim();
    if (!q) {
      showToast('Введите название игры для поиска', 'err');
      return;
    }
    if (searchAbort) searchAbort.abort();
    const ctrl = new AbortController();
    searchAbort = ctrl;
    const seq = ++searchSeq;

    searchQuery = q;
    activeView = 'search';
    searching = true;
    searchError = '';
    try {
      const res = await api('/api/search', {
        method: 'POST',
        signal: ctrl.signal,
        body: {
          query: q,
          account_id: activeAccount?.id ?? null,
          search_mode: searchMode,
          custom_regions: searchMode === 'custom_regions' ? customRegions : [],
          matcher_mode: matcherMode,
          save_history: true,
        },
      });
      if (seq !== searchSeq) return;
      searchResult = res;
      const llmErr = getLlmFallbackToastMessage(res);
      if (llmErr) {
        showToast(llmErr, 'err');
      }
      if (res.account_offers?.length) resultTab = 'account';
      else if (res.other_region_offers?.length) resultTab = 'other';
      else if (res.steam_regional?.length) resultTab = 'steam';
      else resultTab = 'account';
      try {
        history = await api('/api/history');
      } catch {
        // Non-fatal history refresh
      }
    } catch (err) {
      if (err?.name === 'AbortError' || seq !== searchSeq) return;
      searchError = err.message;
    } finally {
      if (seq === searchSeq) {
        searching = false;
        searchAbort = null;
      }
    }
  }

  async function openHistoryEntry(id) {
    if (searchAbort) {
      searchAbort.abort();
      searchAbort = null;
    }
    const seq = ++searchSeq;
    searching = false;
    searchError = '';
    try {
      const res = await api(`/api/history/${id}`);
      if (seq !== searchSeq) return;
      searchResult = res;
      searchQuery = res.query;
      activeView = 'search';
      resultTab = res.account_offers?.length ? 'account' : 'steam';
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  function isWlRegionCompat(item) {
    const r = (item?.last_best_region || '').toUpperCase();
    if (!r) return null;
    const acc = item?.account_id ? accounts.find((a) => a.id === item.account_id) : activeAccount;
    const accReg = (acc?.region || 'RU').toUpperCase();
    if (accReg === 'GLOBAL' || r === 'GLOBAL' || r === accReg) return true;
    if (
      r === 'OTHER' &&
      ['EU', 'US', 'AR', 'CH'].includes(accReg) &&
      String(item?.last_best_store || '').toLowerCase().includes('steam')
    ) {
      return true;
    }
    const map = {
      RU: ['RU_CIS', 'RU_ONLY', 'GLOBAL'],
      KZ: ['RU_CIS', 'CIS_NO_RU', 'KZ_ONLY', 'GLOBAL'],
      UA: ['RU_CIS', 'CIS_NO_RU', 'UA_ONLY', 'GLOBAL'],
      CIS: ['RU_CIS', 'CIS_NO_RU', 'KZ_ONLY', 'GLOBAL'],
      TR: ['TR_ONLY', 'GLOBAL'],
      EU: ['EU', 'GLOBAL'],
      US: ['US', 'GLOBAL'],
      AR: ['AR', 'GLOBAL'],
      CH: ['CH', 'GLOBAL'],
      UNKNOWN: ['GLOBAL'],
    };
    return (map[accReg] || ['GLOBAL']).includes(r);
  }

  function wishlistPriceColor(item) {
    if (!item?._sav) return 'color: var(--fg)';
    if (item._sav.diffRub < -1) return 'color: var(--ok)';
    if (item._sav.diffRub > 1) return 'color: var(--rose)';
    return 'color: var(--accent-text)';
  }

  function deriveNameFromSteamUrl(url, region) {
    const s = (url || '').trim();
    if (!s) return '';
    const mId = s.match(/steamcommunity\.com\/id\/([^/?#]+)/i);
    if (mId && mId[1]) return `${mId[1]} (${region || 'RU'})`;
    const mProf = s.match(/steamcommunity\.com\/profiles\/(\d+)/i);
    if (mProf && mProf[1]) return `Steam ${mProf[1].slice(-4)} (${region || 'RU'})`;
    if (/^\d{17}$/.test(s)) return `Steam ${s.slice(-4)} (${region || 'RU'})`;
    return '';
  }

  function deluxeDeltaInfo(sr) {
    if (!sr?.best_expanded?.offer?.price_rub || !sr?.best_standard?.offer?.price_rub) return null;
    const dRub = sr.best_expanded.offer.price_rub - sr.best_standard.offer.price_rub;
    const dPct = Math.round(((sr.best_expanded.offer.price_rub - sr.best_standard.offer.price_rub) / sr.best_standard.offer.price_rub) * 100);
    const isGood = sr.recommended_edition?.verdict?.edition_tier === 'expanded' || dPct <= (sr.edition_delta_pct ?? 15);
    return { dRub, dPct, isGood };
  }

  async function addCurrentSearchToWishlist() {
    if (!searchResult?.query) return;
    const cands = [searchResult.best_standard, searchResult.best_expanded].filter(
      (x) => x?.offer?.price_rub !== null && x?.offer?.price_rub !== undefined
    );
    cands.sort((a, b) => a.offer.price_rub - b.offer.price_rub);
    const best = cands[0] || searchResult.recommended_edition || null;
    const accSteam = searchResult.steam_baseline?.account_region_price;
    const targetAccId = searchResult.account?.id ?? activeAccount?.id ?? null;
    try {
      await api('/api/wishlist', {
        method: 'POST',
        body: {
          query: searchResult.query,
          account_id: targetAccId,
          steam_app_id: searchResult.steam_app_id ?? null,
          source: 'manual',
          last_best_price_rub: best?.offer?.price_rub ?? null,
          last_best_store: best?.offer?.source_name || '',
          last_best_seller: best?.offer?.seller || '',
          last_best_delivery: best?.verdict?.delivery_type || '',
          last_best_url: best?.offer?.url || '',
          last_best_region: best?.verdict?.region_tag || '',
          last_steam_price_rub: accSteam?.price_rub ?? null,
          last_steam_discount_pct: accSteam?.discount_percent ?? null,
          last_checked_at: best ? new Date().toISOString() : null,
          last_check_fallback: Boolean(getLlmFallbackToastMessage(searchResult)),
        },
      });
      wishlist = await api('/api/wishlist');
      showToast(`«${searchResult.query}» добавлена в вишлист`);
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  async function saveQuickApiKey() {
    if (!quickKey.trim()) return;
    quickSaving = true;
    try {
      settings = await api('/api/settings', {
        method: 'PUT',
        body: { api_key: quickKey.trim() },
      });
      syncSettingsForm(settings);
      quickKey = '';
      showToast('API-ключ сохранён');
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      quickSaving = false;
    }
  }

  // ---------- Wishlist Actions ----------
  async function addManualWishlist() {
    if (!wlNewQuery.trim()) return;
    try {
      const hasTarget = wlNewTarget !== '' && wlNewTarget != null;
      const targetVal = hasTarget ? toStoredMoney(wlNewTarget) : null;
      if (hasTarget && targetVal === null) throw new Error('Не удалось пересчитать целевую цену: нет курса валюты.');
      const accId = wlAccountFilter !== 'all' ? Number(wlAccountFilter) : activeAccount?.id ?? null;
      await api('/api/wishlist', {
        method: 'POST',
        body: {
          query: wlNewQuery.trim(),
          account_id: accId,
          target_price_rub: targetVal,
        },
      });
      wlNewQuery = '';
      wlNewTarget = '';
      wishlist = await api('/api/wishlist');
      showToast('Игра добавлена в вишлист');
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  async function removeWishlistItem(id) {
    try {
      await api(`/api/wishlist/${id}`, { method: 'DELETE' });
      wishlist = wishlist.filter((w) => w.id !== id);
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  async function clearWishlistItems() {
    if (wlBatchRunning) return;
    const scopeLabel = wlAccountFilter !== 'all' ? 'выбранного аккаунта' : 'всех аккаунтов';
    if (!window.confirm(`Очистить вишлист (${scopeLabel})?`)) return;
    const accParam = wlAccountFilter !== 'all' ? `?account_id=${encodeURIComponent(wlAccountFilter)}` : '';
    try {
      const res = await api(`/api/wishlist${accParam}`, { method: 'DELETE' });
      wishlist = await api('/api/wishlist');
      showToast(`Очищено позиций: ${res.deleted ?? 0}`);
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  async function checkSingleWishlist(item, mode = null, signal = undefined, opts = {}) {
    if (checkingWlIds.includes(item.id)) return null;
    checkingWlIds = [...checkingWlIds, item.id];
    try {
      const q = mode ? `?matcher_mode=${encodeURIComponent(mode)}` : '';
      const res = await api(`/api/wishlist/${item.id}/check${q}`, { method: 'POST', signal });
      if (res.item) {
        wishlist = wishlist.map((w) => (w.id === item.id ? res.item : w));
      }
      if (!opts.silentLlmToast && res?.search) {
        const llmErr = getLlmFallbackToastMessage(res.search);
        if (llmErr) showToast(llmErr, 'err');
      }
      return res;
    } catch (err) {
      if (err?.name === 'AbortError') return null;
      if (!opts.silentErrorToast) {
        showToast(`${item.query}: ${err.message}`, 'err');
      }
      return null;
    } finally {
      checkingWlIds = checkingWlIds.filter((id) => id !== item.id);
    }
  }

  function stopBatchWishlistCheck() {
    wlStopRequested = true;
    if (wlAbortController) {
      wlAbortController.abort();
      wlAbortController = null;
    }
  }

  const WISHLIST_FRESH_HOURS = 6;
  const WISHLIST_FRESH_MS = WISHLIST_FRESH_HOURS * 60 * 60 * 1000;

  function isWishlistItemFresh(item) {
    if (!item?.last_checked_at || item.last_best_price_rub == null || item.last_check_fallback) return false;
    const ts = Date.parse(item.last_checked_at);
    if (Number.isNaN(ts)) return false;
    return Date.now() - ts < WISHLIST_FRESH_MS;
  }

  let wlBatchUsesLlm = $state(false);

  async function runBatchWishlistCheck(fastDeterministic = false, force = false) {
    const allVisible = [...filteredWishlist];
    if (!allVisible.length || wlBatchRunning) return;
    const targets = force ? allVisible : allVisible.filter((item) => !isWishlistItemFresh(item));
    const skippedFresh = allVisible.length - targets.length;
    if (!targets.length) {
      showToast(
        `Все игры (${allVisible.length}) уже проверены менее ${WISHLIST_FRESH_HOURS} ч назад. Нажмите «↻ Заново», чтобы перепроверить.`
      );
      return;
    }
    wlBatchRunning = true;
    wlStopRequested = false;
    wlBatchDone = 0;
    wlBatchTotal = targets.length;
    const ctrl = new AbortController();
    wlAbortController = ctrl;
    const mode = fastDeterministic ? 'deterministic' : settings.default_matcher_mode;
    const concurrency = Math.max(1, Math.min(8, Number(settings.wishlist_concurrency) || 1));
    let checkedOk = 0;
    let failedCount = 0;
    let llmErrMsg = null;
    let nextIdx = 0;

    const useLlmBatch = !fastDeterministic && mode !== 'deterministic';
    wlBatchUsesLlm = useLlmBatch;

    async function runMultiGameBatch() {
      const BATCH_SIZE = 4;
      for (let i = 0; i < targets.length; i += BATCH_SIZE) {
        if (wlStopRequested || ctrl.signal.aborted) break;
        const slice = targets
          .slice(i, i + BATCH_SIZE)
          .filter((it) => wishlist.some((w) => w.id === it.id) && !checkingWlIds.includes(it.id));
        if (slice.length === 0) continue;
        const sliceIds = slice.map((it) => it.id);
        checkingWlIds = [...checkingWlIds, ...sliceIds];
        try {
          const resp = await api('/api/wishlist/check-batch', {
            method: 'POST',
            signal: ctrl.signal,
            body: {
              item_ids: sliceIds,
              matcher_mode: mode,
            },
          });
          if (wlStopRequested || ctrl.signal.aborted) break;
          const results = resp?.results || [];
          const byId = new Map(results.map((r) => [r.item_id, r]));
          for (const it of slice) {
            wlBatchDone += 1;
            const entry = byId.get(it.id);
            if (entry?.item) {
              wishlist = wishlist.map((w) => (w.id === it.id ? entry.item : w));
              checkedOk += 1;
              if (!llmErrMsg && entry.search) {
                const errMsg = getLlmFallbackToastMessage(entry.search);
                if (errMsg) {
                  llmErrMsg = errMsg;
                  showToast(errMsg, 'err');
                }
              }
            } else {
              failedCount += 1;
            }
          }
        } catch (e) {
          if (ctrl.signal.aborted || wlStopRequested) break;
          wlBatchDone += slice.length;
          failedCount += slice.length;
        } finally {
          checkingWlIds = checkingWlIds.filter((id) => !sliceIds.includes(id));
        }
      }
    }

    async function worker() {
      while (true) {
        if (wlStopRequested || ctrl.signal.aborted) break;
        const idx = nextIdx++;
        if (idx >= targets.length) break;
        const item = targets[idx];
        if (!wishlist.some((w) => w.id === item.id) || checkingWlIds.includes(item.id)) {
          wlBatchTotal = Math.max(wlBatchDone, wlBatchTotal - 1);
          continue;
        }
        const res = await checkSingleWishlist(item, mode, ctrl.signal, {
          silentLlmToast: true,
          silentErrorToast: true,
        });
        if (wlStopRequested || ctrl.signal.aborted) break;
        wlBatchDone += 1;
        if (res) {
          checkedOk += 1;
          if (!fastDeterministic && !llmErrMsg && res.search) {
            const errMsg = getLlmFallbackToastMessage(res.search);
            if (errMsg) {
              llmErrMsg = errMsg;
              showToast(errMsg, 'err');
            }
          }
        } else {
          failedCount += 1;
        }
      }
    }

    try {
      if (useLlmBatch) {
        await runMultiGameBatch();
      } else {
        const workerCount = Math.min(concurrency, targets.length);
        await Promise.all(Array.from({ length: workerCount }, () => worker()));
      }
      try {
        history = await api('/api/history');
      } catch {
        // Ignore non-fatal history refresh error
      }
      const extras = [];
      if (skippedFresh > 0) extras.push(`пропущено свежих: ${skippedFresh}`);
      if (failedCount > 0) extras.push(`ошибок: ${failedCount}`);
      const extraText = extras.length ? ` (${extras.join(', ')})` : '';
      const summaryPrefix = wlStopRequested
        ? `Остановлено (проверено: ${checkedOk}${extraText})`
        : `Проверено игр: ${checkedOk}${extraText}`;
      if (llmErrMsg) {
        showToast(`${summaryPrefix} · ${llmErrMsg}`, 'err');
      } else if (failedCount > 0) {
        showToast(summaryPrefix, 'err');
      } else {
        showToast(summaryPrefix);
      }
    } finally {
      wlBatchRunning = false;
      wlAbortController = null;
    }
  }

  async function importWishlistForAccount(accId) {
    if (!accId) return;
    wlImporting = true;
    try {
      const res = await api(`/api/accounts/${accId}/import-wishlist`, { method: 'POST' });
      wishlist = await api('/api/wishlist');
      accounts = await api('/api/accounts');
      showToast(`Импорт Steam: +${res.added ?? 0} новых, обновлено ${res.updated ?? 0}`);
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      wlImporting = false;
    }
  }

  // ---------- Account Actions ----------
  function editAccount(acc) {
    accNameError = '';
    accForm = { ...EMPTY_ACC, ...acc };
  }

  function resetAccForm() {
    accNameError = '';
    accForm = { ...EMPTY_ACC };
  }

  async function saveAccount() {
    if (savingAccount) return;
    accNameError = '';
    if (!accForm.name.trim()) {
      const autoName = deriveNameFromSteamUrl(accForm.steam_profile_url, accForm.region);
      if (autoName) {
        accForm.name = autoName;
      } else {
        accNameError = 'Укажите название профиля (или вставьте ссылку на Steam для автозаполнения).';
        return;
      }
    }
    savingAccount = true;
    try {
      if (accForm.id) {
        await api(`/api/accounts/${accForm.id}`, { method: 'PUT', body: accForm });
        showToast('Аккаунт обновлён');
      } else {
        const created = await api('/api/accounts', { method: 'POST', body: accForm });
        if (!created.is_friend) {
          activeAccountId = created.id;
        }
        showToast(created.is_friend ? 'Профиль друга добавлен' : 'Аккаунт создан');
      }
      accounts = await api('/api/accounts');
      resetAccForm();
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      savingAccount = false;
    }
  }

  async function removeAccount(acc) {
    if (accounts.length <= 1) {
      showToast('Нельзя удалить последний аккаунт', 'err');
      return;
    }
    try {
      await api(`/api/accounts/${acc.id}`, { method: 'DELETE' });
      accounts = await api('/api/accounts');
      wishlist = await api('/api/wishlist');
      if (activeAccountId === acc.id) {
        activeAccountId = accounts[0]?.id ?? null;
      }
      if (wlAccountFilter === String(acc.id)) {
        wlAccountFilter = 'all';
      }
      if (accForm.id === acc.id) {
        resetAccForm();
      }
      showToast('Аккаунт удалён');
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  async function syncAccountLibrary(acc) {
    accBusyId = acc.id;
    try {
      const res = await api(`/api/accounts/${acc.id}/sync-library`, { method: 'POST' });
      accounts = await api('/api/accounts');
      wishlist = await api('/api/wishlist');
      showToast(`Библиотека синхронизирована: ${res.owned_games_count} игр`);
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      accBusyId = null;
    }
  }

  async function probeProfiles() {
    if (probingProfiles) return;
    probingProfiles = true;
    try {
      const res = await api('/api/accounts/probe-profiles', { method: 'POST' });
      if (Array.isArray(res.accounts)) accounts = res.accounts;
      if (!res.has_steam_api_key) {
        showToast(`ID64 проверены (${res.checked ?? 0}), но для чтения страны профиля укажите Steam Web API Key в «5. Настройки».`);
      } else {
        showToast(`Проверено профилей: ${res.checked ?? 0} · указана страна у ${res.countries_found ?? 0}`);
      }
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      probingProfiles = false;
    }
  }

  // ---------- Store Actions ----------
  async function toggleStoreEnabled(st, checkboxEl = null) {
    try {
      const updated = await api(`/api/stores/${encodeURIComponent(st.id)}`, {
        method: 'PUT',
        body: { ...st, enabled: !st.enabled },
      });
      stores = stores.map((s) => (s.id === st.id ? updated : s));
    } catch (err) {
      if (checkboxEl) checkboxEl.checked = Boolean(st.enabled);
      showToast(err.message, 'err');
    }
  }

  async function removeStore(st) {
    if (!st || st.id === 'steam_official') return;
    const msg = st.is_builtin
      ? `Удалить встроенную площадку «${st.name}»? Её можно будет вернуть кнопкой «Восстановить встроенные».`
      : `Удалить площадку «${st.name}»?`;
    if (!window.confirm(msg)) return;
    try {
      await api(`/api/stores/${encodeURIComponent(st.id)}`, { method: 'DELETE' });
      stores = stores.filter((s) => s.id !== st.id);
      showToast(`Площадка «${st.name}» удалена`);
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  async function restoreBuiltinStores() {
    restoringBuiltins = true;
    try {
      const res = await api('/api/stores/restore-builtins', { method: 'POST' });
      stores = res.stores || stores;
      showToast(
        res.restored > 0
          ? `Восстановлено встроенных площадок: ${res.restored}`
          : 'Все встроенные площадки уже на месте'
      );
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      restoringBuiltins = false;
    }
  }

  // ---------- Settings & LLM Actions ----------
  function getUrlOrigin(raw) {
    try {
      const u = new URL((raw || '').trim());
      return `${u.protocol}//${u.host}`.toLowerCase();
    } catch {
      return '';
    }
  }

  let sameKeyOrigin = $derived(
    Boolean(setBaseUrl.trim()) && getUrlOrigin(setBaseUrl) === getUrlOrigin(settings.api_base_url)
  );

  function handleProviderChange(newId) {
    setProvider = newId;
    loadedModels = [];
    const preset = PROVIDER_PRESETS.find((p) => p.id === newId);
    if (preset) {
      if (preset.baseUrl) setBaseUrl = preset.baseUrl;
      if (preset.defaultModel) setModel = preset.defaultModel;
      setFreeOnly = newId === 'openrouter';
    }
  }

  async function fetchModelsCatalog() {
    loadingModels = true;
    try {
      const res = await api('/api/llm/models', {
        method: 'POST',
        body: {
          api_key: setApiKey.trim() || null,
          api_base_url: setBaseUrl.trim(),
          free_only: setProvider === 'openrouter' ? setFreeOnly : false,
        },
      });
      loadedModels = res.models || [];
      if (loadedModels.length && !loadedModels.some((m) => m.id === setModel)) {
        setModel = loadedModels[0].id;
      }
      showToast(`Загружено моделей: ${res.count}`);
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      loadingModels = false;
    }
  }

  async function testLlmConnection() {
    testingLlm = true;
    llmTestReport = null;
    try {
      llmTestReport = await api('/api/openrouter/test', {
        method: 'POST',
        body: {
          api_key: setApiKey.trim() || null,
          api_base_url: setBaseUrl.trim(),
          model: setModel.trim(),
          free_only: setProvider === 'openrouter' ? setFreeOnly : false,
        },
      });
    } catch (err) {
      llmTestReport = { ok: false, error: err.message };
    } finally {
      testingLlm = false;
    }
  }

  async function clearSavedKeyOnly(clearSteam = false) {
    savingSettings = true;
    try {
      const body = clearSteam ? { clear_steam_api_key: true } : { clear_api_key: true };
      settings = await api('/api/settings', { method: 'PUT', body });
      if (clearSteam) setSteamKey = '';
      else setApiKey = '';
      showToast(clearSteam ? 'Ключ Steam Web API удалён' : 'API-ключ LLM удалён');
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      savingSettings = false;
    }
  }

  async function saveAllSettings(clearLlmKey = false, clearSteam = false) {
    savingSettings = true;
    try {
      const body = {
        api_provider: setProvider,
        api_base_url: setBaseUrl.trim(),
        model: setModel.trim(),
        free_only: setProvider === 'openrouter' ? Boolean(setFreeOnly) : false,
        fallback_models: [],
        edition_delta_pct: Number(setDeltaPct),
        default_matcher_mode: setDefMatcher,
        default_search_mode: setDefSearch,
        show_debug_info: Boolean(setShowDebugInfo),
        show_price_scale: Boolean(setShowPriceScale),
        history_limit: Math.max(10, Math.min(500, Math.round(Number(setHistoryLimit) || 50))),
        wishlist_concurrency: Math.max(1, Math.min(8, Math.round(Number(setWishlistConcurrency) || 3))),
        clear_api_key: clearLlmKey,
        clear_steam_api_key: clearSteam,
      };
      if (setApiKey.trim() && !clearLlmKey) body.api_key = setApiKey.trim();
      if (setSteamKey.trim() && !clearSteam) body.steam_api_key = setSteamKey.trim();

      settings = await api('/api/settings', { method: 'PUT', body });
      searchMode = settings.default_search_mode;
      matcherMode = settings.default_matcher_mode;
      syncSettingsForm(settings);
      try {
        history = await api('/api/history');
      } catch {
        // Non-fatal history refresh
      }
      showToast('Настройки ИИ и Steam API сохранены');
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      savingSettings = false;
    }
  }

  function isLlmProfileActive(p) {
    return (
      p &&
      p.api_provider === settings.api_provider &&
      p.api_base_url === settings.api_base_url &&
      p.model === settings.model
    );
  }

  async function saveCurrentAsProfile() {
    const name = newProfileName.trim();
    if (!name) {
      showToast('Введите название профиля LLM', 'err');
      return;
    }
    savingProfile = true;
    try {
      const saved = await api('/api/llm/profiles', {
        method: 'POST',
        body: {
          name,
          api_provider: setProvider,
          api_base_url: setBaseUrl.trim(),
          api_key: setApiKey.trim() || null,
          use_current_key: true,
          model: setModel.trim(),
          fallback_models: [],
          free_only: setProvider === 'openrouter' ? Boolean(setFreeOnly) : false,
        },
      });
      llmProfiles = await api('/api/llm/profiles');
      newProfileName = '';
      setApiKey = '';
      if (!saved.has_api_key && !isLocalProvider(saved.api_provider, saved.api_base_url)) {
        showToast(`Профиль «${saved.name}» сохранён без API-ключа — введите ключ для этого провайдера`, 'err');
      } else {
        showToast(`Профиль LLM «${saved.name}» сохранён`);
      }
    } catch (err) {
      showToast(err.message, 'err');
    } finally {
      savingProfile = false;
    }
  }

  async function activateLlmProfile(p) {
    try {
      settings = await api(`/api/llm/profiles/${p.id}/activate`, { method: 'POST' });
      loadedModels = [];
      syncSettingsForm(settings);
      llmTestReport = null;
      showToast(`Активирован профиль LLM: «${p.name}»`);
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  async function deleteLlmProfile(p) {
    try {
      await api(`/api/llm/profiles/${p.id}`, { method: 'DELETE' });
      llmProfiles = llmProfiles.filter((x) => x.id !== p.id);
      showToast(`Профиль «${p.name}» удалён`);
    } catch (err) {
      showToast(err.message, 'err');
    }
  }

  async function exportConfigFile(includeKeys = false) {
    exportingConfig = true;
    try {
      const data = await api(`/api/settings/export?include_keys=${includeKeys ? 'true' : 'false'}`);
      const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = includeKeys ? 'steam-deal-hunter-config-with-keys.json' : 'steam-deal-hunter-config.json';
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(url);
      showToast(includeKeys ? 'Настройки экспортированы (с API-ключами)' : 'Настройки экспортированы (без ключей)');
    } catch (err) {
      showToast(`Ошибка экспорта: ${err.message}`, 'err');
    } finally {
      exportingConfig = false;
    }
  }

  async function handleImportConfigFile(event) {
    const file = event.currentTarget?.files?.[0];
    if (!file) return;
    importingConfig = true;
    try {
      const text = await file.text();
      const parsed = JSON.parse(text);
      const res = await api('/api/settings/import', {
        method: 'POST',
        body: { config: parsed, import_keys: true },
      });
      if (res.settings) {
        settings = res.settings;
        searchMode = settings.default_search_mode;
        matcherMode = settings.default_matcher_mode;
        syncSettingsForm(settings);
      }
      if (Array.isArray(res.accounts)) accounts = res.accounts;
      if (Array.isArray(res.stores)) stores = res.stores;
      if (Array.isArray(res.llm_profiles)) llmProfiles = res.llm_profiles;
      try {
        history = await api('/api/history');
      } catch {
        // Non-fatal history refresh
      }
      showToast(
        `Импорт завершён: площадок ${res.stores_imported}, аккаунтов ${res.accounts_imported}` +
          (res.keys_imported ? ', ключи загружены' : ', без ключей'),
      );
    } catch (err) {
      showToast(`Ошибка импорта: ${err.message}`, 'err');
    } finally {
      importingConfig = false;
      if (event.currentTarget) event.currentTarget.value = '';
    }
  }

  function toggleCustomRegion(reg) {
    if (customRegions.includes(reg)) {
      customRegions = customRegions.filter((r) => r !== reg);
    } else {
      customRegions = [...customRegions, reg];
    }
  }
</script>

<div class="editorial-shell">
  <!-- LEFT EDITORIAL NAVIGATION RAIL -->
  <aside class="editorial-sidebar">
    <div class="flex flex-col gap-4">
      <!-- Brand Header -->
      <div
        class="flex items-center justify-between gap-3 pb-3.5 relative"
        style="border-bottom: 1px solid var(--border)"
      >
        <div class="flex items-center gap-2.5 min-w-0">
          <button
            type="button"
            class="w-9 h-9 rounded-lg flex items-center justify-center font-mono font-extrabold text-xs shrink-0 cursor-pointer"
            style="background: linear-gradient(145deg, var(--accent), var(--accent-hover)); color: var(--accent-ink)"
            onclick={() => navigateTo('search')}
            aria-label="Перейти к поиску цен"
          >
            SDH
          </button>
          <div class="min-w-0">
            <button
              type="button"
              class="block text-sm font-bold tracking-tight leading-tight text-left cursor-pointer"
              onclick={() => navigateTo('search')}
            >
              Steam Deal Hunter
            </button>
            <div class="flex items-center gap-1.5 font-mono tabular text-[10px] tracking-wider mt-0.5" style="color: var(--muted)">
              <span>PRICE TERMINAL // v{appVersion}</span>
              {#if updateReleaseUrl}
                <a
                  href={updateReleaseUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  class="update-dot-link"
                  aria-label={`Вышла новая сборка${updateStatus?.latest_version ? ` v${updateStatus.latest_version}` : ''}. Открыть релиз на GitHub`}
                >
                  <span class="update-dot" aria-hidden="true"></span>
                  <span class="update-tooltip" role="tooltip">
                    <span class="update-tooltip-title">
                      Вышла новая сборка{updateStatus?.latest_version ? ` v${updateStatus.latest_version}` : ''}
                    </span>
                    <span class="update-tooltip-sub">Открыть релиз на GitHub ↗</span>
                  </span>
                </a>
              {:else}
                <span class="update-dot-idle" title="Установлена актуальная сборка" aria-hidden="true"></span>
              {/if}
            </div>
          </div>
        </div>

        <div class="flex items-center gap-1.5 lg:hidden shrink-0">
          <button
            type="button"
            class="ed-btn !py-1 !px-2 text-xs"
            onclick={toggleSidebarDrawer}
            title="Палитра, курсы ЦБ и командная палитра"
            aria-label="Открыть палитру и курсы ЦБ"
          >
            ⚙
          </button>
          <button
            type="button"
            class="ed-btn !py-1 !px-2 text-xs"
            onclick={() => setTheme(theme === 'dark' ? 'light' : 'dark')}
            title="Переключить тему"
            aria-label="Переключить тему"
          >
            {theme === 'dark' ? '☀' : '☾'}
          </button>
        </div>
      </div>

      <!-- Vertical Navigation Tabs -->
      <nav class="flex flex-row lg:flex-col flex-wrap gap-1" aria-label="Разделы">
        {#each [
          { id: 'search', key: '1', label: 'Поиск цен' },
          { id: 'wishlist', key: '2', label: 'Вишлист и история', badge: wishlist.length },
          { id: 'accounts', key: '3', label: 'Аккаунты Steam', badge: accounts.length },
          { id: 'stores', key: '4', label: 'Площадки', badge: `${enabledStoresCount}/${stores.length}` },
          { id: 'settings', key: '5', label: 'ИИ и Steam API' },
        ] as tab (tab.id)}
          <button
            type="button"
            class="nav-item flex-1 lg:flex-none {activeView === tab.id ? 'active' : ''}"
            onclick={() => navigateTo(tab.id)}
          >
            <span class="flex items-center gap-2 min-w-0">
              <span
                class="font-mono text-[10px] px-1.5 py-0.5 rounded hidden sm:inline"
                style="border: 1px solid var(--border); color: {activeView === tab.id ? 'var(--accent-text)' : 'var(--muted)'}"
              >
                {tab.key}
              </span>
              <span class="truncate">{tab.label}</span>
            </span>

            {#if tab.badge !== undefined}
              <span
                class="font-mono tabular text-[11px] px-1.5 py-0.2 rounded-full shrink-0"
                style="background: var(--surface-2); color: {activeView === tab.id ? 'var(--accent-text)' : 'var(--muted)'}"
              >
                {tab.badge}
              </span>
            {/if}
          </button>
        {/each}
      </nav>
    </div>

    <!-- Sidebar Bottom: Clean Collapsed Drawer ("Ящик стола") + Theme Toggle -->
    <div class="{sidebarDrawerOpen ? 'flex' : 'hidden lg:flex'} flex-col gap-2 pt-3" style="border-top: 1px solid var(--border)">
      {#if sidebarDrawerOpen}
        <div class="flex flex-col gap-2.5 pb-1">
          <PaletteCustomizer
            {theme}
            palette={activePalette}
            onChange={updateThemePalette}
            onReset={resetThemePalette}
          />

          <button
            type="button"
            class="ed-btn w-full !justify-between text-xs"
            onclick={() => (cmdOpen = true)}
          >
            <span>Командная палитра</span>
            <span class="font-mono text-[11px]" style="color: var(--accent-text)">Ctrl+K</span>
          </button>

          <div class="p-2.5 rounded-lg flex flex-col gap-1.5 text-xs" style="background: var(--surface); border: 1px solid var(--border)">
            <div class="flex items-center justify-between gap-2">
              <span style="color: var(--muted)">ИИ-фильтр:</span>
              <button
                type="button"
                class="font-mono text-[11px] flex items-center gap-1.5 cursor-pointer max-w-[130px]"
                onclick={() => navigateTo('settings')}
              >
                <span
                  class="w-2 h-2 rounded-full shrink-0"
                  style="background: {llmReady ? 'var(--ok)' : 'var(--amber)'}"
                ></span>
                <span class="truncate">{settings.api_provider}</span>
              </button>
            </div>

            {#if activeAccount}
              <div class="flex items-center justify-between gap-2 text-[11px]">
                <span style="color: var(--muted)">Профиль:</span>
                <span class="font-semibold truncate max-w-[130px]" style="color: var(--accent-text)">
                  {activeAccount.name} ({activeAccount.region})
                </span>
              </div>
            {/if}

            <FxWidget
              fxRates={effectiveSearchFx}
              fxSource={searchResult?.fx_rates_source || fxSource}
              {activeAccount}
              {searchResult}
              {loadingBoot}
              onChangeDisplayCurrency={changeDisplayCurrency}
            />
          </div>
        </div>
      {/if}

      <div class="hidden lg:flex items-center justify-between gap-1.5">
        <button
          type="button"
          class="ed-btn !py-1.5 !px-2.5 text-[11.5px] flex-1 !justify-between"
          onclick={toggleSidebarDrawer}
          title="Открыть или свернуть палитру, курсы ЦБ и командную палитру"
        >
          <span class="truncate">⚙ Палитра и курсы</span>
          <span class="font-mono text-[10px]">{sidebarDrawerOpen ? '▴' : '▾'}</span>
        </button>
        <button
          type="button"
          class="ed-btn !py-1.5 !px-2.5 text-xs shrink-0"
          onclick={() => setTheme(theme === 'dark' ? 'light' : 'dark')}
          title="Переключить тему"
          aria-label="Переключить тему"
        >
          {theme === 'dark' ? '☀' : '☾'}
        </button>
      </div>
    </div>
  </aside>

  <!-- Toast Notification -->
  {#if toast}
    <div
      class="fixed bottom-5 right-5 z-50 max-w-sm px-4 py-2.5 rounded-xl shadow-xl text-xs font-semibold flex items-center gap-2.5"
      style={toast.tone === 'err'
        ? 'background: color-mix(in srgb, var(--rose) 16%, var(--surface)); border: 1px solid var(--rose); color: var(--rose)'
        : 'background: var(--surface); border: 1px solid var(--accent); color: var(--fg)'}
      role={toast.tone === 'err' ? 'alert' : 'status'}
    >
      <span
        class="w-2 h-2 rounded-full shrink-0"
        style="background: {toast.tone === 'err' ? 'var(--rose)' : 'var(--ok)'}"
      ></span>
      <span class="leading-snug">{toast.msg}</span>
    </div>
  {/if}

  <!-- MAIN EDITORIAL STAGE -->
  <main class="editorial-stage">
    <div class="stage-inner flex flex-col gap-5">
      <!-- Bootstrap Error Retry Banner -->
      {#if !loadingBoot && bootError}
        <div class="ed-card p-3.5 flex flex-wrap items-center justify-between gap-3" style="border-color: var(--rose-bd); background: var(--rose-soft);" role="alert">
          <div class="text-xs font-semibold" style="color: var(--rose)">
            Ошибка загрузки данных сервера: {bootError}
          </div>
          <button type="button" class="ed-btn text-xs" onclick={loadBootstrap}>
            ↻ Повторить
          </button>
        </div>
      {/if}
      <!-- Quick Onboarding LLM Key Banner -->
      {#if !loadingBoot && !bootError && !llmReady && !bannerDismissed}
        <div class="ed-card ed-card-amber p-3.5 flex flex-wrap items-center justify-between gap-3">
          <div class="flex flex-col gap-0.5 max-w-xl">
            <div class="text-xs font-bold flex items-center gap-2">
              <span style="color: var(--amber)">Быстрая настройка ИИ-фильтра</span>
              <span class="font-mono text-[11px]" style="color: var(--muted)">({settings.model})</span>
            </div>
            <p class="text-xs" style="color: var(--muted)">
              Укажите бесплатный ключ OpenRouter (или локальную Ollama без ключа в разделе «ИИ и Steam API»). Без ключа работает локальный детерминированный фильтр правил.
            </p>
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <input
              type="password"
              class="ed-input w-56 font-mono text-xs"
              bind:value={quickKey}
              placeholder="sk-or-v1-..."
            />
            <button type="button" class="ed-btn ed-btn-primary text-xs" disabled={quickSaving} onclick={saveQuickApiKey}>
              Сохранить ключ
            </button>
            <button type="button" class="ed-btn text-xs" onclick={() => navigateTo('settings')}>
              Провайдеры
            </button>
            <button type="button" class="ed-btn !px-2 text-xs" onclick={() => (bannerDismissed = true)}>
              ✕
            </button>
          </div>
        </div>
      {/if}

      <!-- ==================== PAGE 1: SEARCH & REGIONAL TERMINAL ==================== -->
      {#if activeView === 'search'}
        <header class="flex flex-wrap items-end justify-between gap-3">
          <div>
            <div class="ed-kicker">01 // ПОИСК И АРБИТРАЖ ЦЕН</div>
            <h1 class="text-xl sm:text-2xl font-bold tracking-tight mt-0.5">
              Сравнение ключей, гифтов и региональных витрин Steam
            </h1>
          </div>

          <div class="flex items-center gap-2">
            <span class="text-xs" style="color: var(--muted)">Аккаунт:</span>
            <select
              class="ed-input !py-1.5 font-semibold text-xs"
              bind:value={activeAccountId}
              aria-label="Активный аккаунт Steam"
            >
              {#if friendAccounts.length > 0}
                <optgroup label="Мои аккаунты">
                  {#each ownAccounts as acc (acc.id)}
                    <option value={acc.id}>
                      {acc.name} ({acc.region} · {acc.currency})
                    </option>
                  {/each}
                </optgroup>
                <optgroup label="Друзья (подарки)">
                  {#each friendAccounts as acc (acc.id)}
                    <option value={acc.id}>
                      🎁 {acc.name} ({acc.region === 'UNKNOWN' ? 'Global-only' : acc.region})
                    </option>
                  {/each}
                </optgroup>
              {:else}
                {#each accounts as acc (acc.id)}
                  <option value={acc.id}>
                    {acc.name} ({acc.region} · {acc.currency})
                  </option>
                {/each}
              {/if}
            </select>
          </div>
        </header>

        <!-- Search Hero Card -->
        <section class="ed-card p-4 sm:p-5 flex flex-col gap-3.5">
          <form
            class="flex flex-col sm:flex-row items-stretch sm:items-center gap-2.5"
            onsubmit={(e) => {
              e.preventDefault();
              runSearch();
            }}
          >
            <div class="relative flex-1 flex items-center">
              <svg
                class="w-4 h-4 absolute left-3.5 pointer-events-none"
                style="color: var(--muted)"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
              >
                <circle cx="11" cy="11" r="7" />
                <path d="m20 20-3.5-3.5" />
              </svg>
              <input
                bind:this={searchInputEl}
                bind:value={searchQuery}
                type="text"
                placeholder="Название игры или DLC (с дефисом или без, напр. Against the Storm - Keepers of the Stone)..."
                class="ed-input w-full !py-3 !pl-10 !pr-11 !text-sm font-medium"
              />
              <span
                class="absolute right-3 font-mono text-[11px] px-1.5 py-0.5 rounded pointer-events-none"
                style="background: var(--surface-3); color: var(--muted)"
              >
                /
              </span>
            </div>

            <button
              type="button"
              class="ed-btn !py-3 text-xs"
              onclick={() => (showTuning = !showTuning)}
            >
              Параметры {showTuning ? '▲' : '▼'}
            </button>

            <button type="submit" class="ed-btn ed-btn-primary !py-3 !px-5 !text-sm" disabled={searching}>
              {searching ? '⏳ Сканируем магазины...' : 'Найти лучшую цену'}
            </button>
          </form>

          <!-- Quick Launch Game Chips -->
          <div class="flex flex-wrap items-center gap-1.5">
            <span class="text-[11px] font-mono mr-1" style="color: var(--muted)">ПРИМЕРЫ:</span>
            {#each QUICK_GAMES as g (g)}
              <button
                type="button"
                class="px-2.5 py-1 rounded-full text-xs transition-colors cursor-pointer"
                style="background: var(--surface-2); border: 1px solid var(--border); color: var(--muted)"
                onclick={() => runSearch(g)}
              >
                {g}
              </button>
            {/each}
          </div>

          {#if showTuning}
            <div class="p-3.5 rounded-lg grid grid-cols-1 md:grid-cols-2 gap-3" style="background: var(--surface-2); border: 1px solid var(--border)">
              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">Региональный охват</span>
                <select class="ed-input" bind:value={searchMode}>
                  <option value="account_only">Строго только регион активного аккаунта</option>
                  <option value="compare_all">Регион аккаунта + сравнение с другими регионами</option>
                  <option value="custom_regions">Ручной набор регионов</option>
                </select>
              </label>

              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">Режим фильтрации предложений</span>
                <select class="ed-input" bind:value={matcherMode}>
                  <option value="hybrid_all">Гибрид: быстрый префильтр + ИИ на спорные лоты</option>
                  <option value="openrouter_full">Полный ИИ-анализ всех карточек</option>
                  <option value="deterministic">Мгновенный детерминированный (без LLM)</option>
                </select>
              </label>

              {#if searchMode === 'custom_regions'}
                <div class="md:col-span-2 flex flex-wrap items-center gap-2">
                  <span class="text-xs" style="color: var(--muted)">Регионы ключей/гифтов:</span>
                  {#each CUSTOM_REGION_TAGS as reg (reg)}
                    <button
                      type="button"
                      class="px-2.5 py-1 rounded-md text-xs font-mono cursor-pointer"
                      style="background: {customRegions.includes(reg) ? 'var(--accent)' : 'var(--surface-3)'}; color: {customRegions.includes(reg) ? 'var(--accent-ink)' : 'var(--fg)'}"
                      onclick={() => toggleCustomRegion(reg)}
                    >
                      {REGION_LABELS[reg] || reg}
                    </button>
                  {/each}
                </div>
              {/if}
            </div>
          {/if}
        </section>

        {#if searchError}
          <div class="ed-card p-4 text-xs" style="border-color: var(--rose-bd); background: var(--rose-soft); color: var(--rose)">
            Ошибка поиска: {searchError}
          </div>
        {/if}

        {#if searchResult}
          {#if searchResult.owned_on_accounts?.length}
            <div class="ed-card ed-card-cyan p-3.5 flex flex-wrap items-center justify-between gap-2 text-xs">
              <div class="font-semibold">
                ✓ Уже есть в библиотеке Steam:
                {#each searchResult.owned_on_accounts as oa, idx (oa.account_id)}
                  <span class="font-bold" style="color: var(--accent-text)">
                    {idx > 0 ? ', ' : ' '}{oa.account_name} ({oa.account_region})
                  </span>
                {/each}
              </div>
              {#if searchResult.steam_app_id}
                <span class="font-mono" style="color: var(--muted)">AppID #{searchResult.steam_app_id}</span>
              {/if}
            </div>
          {/if}

          {#if searchResult.account?.is_friend && searchResult.owned_on_friends?.some((o) => o.account_id === searchResult.account.id)}
            <div class="ed-card p-3.5 flex flex-wrap items-center justify-between gap-2 text-xs" style="border-color: var(--amber-bd); background: var(--amber-soft); color: var(--amber)">
              <div class="font-semibold">
                ⚠ У друга {searchResult.account.name} эта игра уже есть в библиотеке Steam — проверьте перед покупкой подарка!
              </div>
            </div>
          {/if}

          {#if searchResult.wishlisted_by_friends?.length}
            <div class="ed-card p-3.5 flex flex-wrap items-center justify-between gap-2 text-xs" style="border-color: var(--ok-bd); background: var(--ok-soft);">
              <div class="font-semibold flex flex-wrap items-center gap-1.5">
                <span style="color: var(--ok)">🎁 В вишлисте у друзей:</span>
                {#each searchResult.wishlisted_by_friends as fh, idx (fh.account_id)}
                  <span class="font-bold" style="color: var(--fg)">
                    {idx > 0 ? ', ' : ''}{fh.account_name} ({fh.account_region === 'UNKNOWN' ? 'Global' : fh.account_region}{#if fh.profile_country && fh.profile_country !== fh.account_region} · профиль {fh.profile_country}{/if}{#if fh.already_owned} · уже есть!{/if})
                  </span>
                {/each}
              </div>
            </div>
          {/if}

          <!-- ADAPTIVE FULL-WIDTH HERO VERDICT GRID (zero empty placeholder boxes, zero center void) -->
          <div class="grid grid-cols-1 {verdictGridColsClass} gap-3.5">
            <!-- Card 1: Best Offer for Active Account -->
            <div class="ed-card ed-card-cyan p-4 flex flex-col justify-between gap-3">
              <div class="flex items-center justify-between gap-2 flex-wrap">
                <span class="text-[10.5px] font-mono uppercase font-bold" style="color: var(--accent-text)">
                  ЛУЧШАЯ ЦЕНА ({searchResult.account?.region})
                </span>
                {#if heroBest?.tone === 'cheaper'}
                  <span
                    class="text-[10.5px] font-mono font-bold px-2 py-0.5 rounded-full"
                    style="background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);"
                  >
                    {heroBest.topLabel}
                  </span>
                {:else if heroBest?.tone === 'pricier'}
                  <span
                    class="text-[10.5px] font-mono font-bold px-2 py-0.5 rounded-full"
                    style="background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);"
                  >
                    {heroBest.topLabel}
                  </span>
                {:else if heroBest?.tone === 'same'}
                  <span
                    class="text-[10.5px] font-mono font-bold px-2 py-0.5 rounded-full"
                    style="background: var(--surface-3); color: var(--muted); border: 1px solid var(--border);"
                  >
                    = цене Steam
                  </span>
                {:else if heroBest?.tone === 'steam'}
                  <span
                    class="text-[10.5px] font-mono font-bold px-2 py-0.5 rounded-full"
                    style="background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd);"
                  >
                    Офиц. Steam
                  </span>
                {/if}
              </div>

              {#if searchResult.best_standard}
                <div class="flex flex-col gap-0.5">
                  <div class="flex flex-wrap items-baseline gap-2">
                    <div
                      class="text-2xl font-extrabold font-mono tabular"
                      style={heroBest?.tone === 'cheaper'
                        ? 'color: var(--ok)'
                        : heroBest?.tone === 'pricier'
                          ? 'color: var(--rose)'
                          : heroBest?.tone === 'steam'
                            ? 'color: var(--accent-text)'
                            : ''}
                    >
                      {fmtMoney(searchResult.best_standard.offer.price_rub)}
                    </div>
                    {#if heroBest?.vsRegularPct}
                      <span
                        class="text-xs font-mono font-bold px-2 py-0.5 rounded-full"
                        style="background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);"
                        title="Общая скидка относительно полной цены Steam без акции"
                      >
                        −{heroBest.vsRegularPct.toLocaleString('ru-RU', { maximumFractionDigits: 1 })}% к полной
                      </span>
                    {/if}
                  </div>
                  <div class="text-xs font-semibold truncate">{searchResult.best_standard.offer.source_name}</div>
                  <div class="text-[11px] truncate" style="color: var(--muted)" title={searchResult.best_standard.offer.title}>
                    {searchResult.best_standard.offer.title}
                  </div>
                </div>
                {#if safeExternalUrl(searchResult.best_standard.offer.url)}
                  <a
                    href={safeExternalUrl(searchResult.best_standard.offer.url)}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="ed-btn ed-btn-primary !py-1.5 text-xs w-full"
                  >
                    Перейти к лоту ↗
                  </a>
                {/if}
              {:else}
                <div class="text-xs py-2" style="color: var(--muted)">
                  Подходящих ключей/гифтов для региона {searchResult.account?.region} не найдено
                </div>
              {/if}
            </div>

            <!-- Card 2: Official Steam Baseline Card (Matching discount pill next to price!) -->
            {#if searchResult.steam_baseline}
              <div class="ed-card p-4 flex flex-col justify-between gap-3">
                <div class="flex items-center justify-between gap-2">
                  <span class="text-[10.5px] font-mono uppercase font-bold" style="color: var(--accent-text)">
                    БАЗА STEAM ({searchResult.steam_baseline.region})
                  </span>
                  {#if searchResult.steam_baseline.account_region_price?.discount_percent && searchResult.steam_baseline.regular_price_rub}
                    <span class="text-[11px] font-mono line-through" style="color: var(--muted)">
                      {fmtMoney(searchResult.steam_baseline.regular_price_rub)}
                    </span>
                  {/if}
                </div>

                {#if searchResult.steam_baseline.account_region_price?.available && searchResult.steam_baseline.account_region_price?.price_rub !== null}
                  <div class="flex flex-col gap-0.5">
                    <div class="flex flex-wrap items-baseline gap-2">
                      <div class="text-2xl font-extrabold font-mono tabular" style="color: var(--accent-text)">
                        {fmtMoney(searchResult.steam_baseline.account_region_price.price_rub)}
                      </div>
                      {#if searchResult.steam_baseline.account_region_price.discount_percent}
                        <span
                          class="text-xs font-mono font-bold px-2 py-0.5 rounded-full"
                          style="background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);"
                        >
                          −{Math.abs(searchResult.steam_baseline.account_region_price.discount_percent)}%
                        </span>
                      {/if}
                    </div>
                    {#if searchResult.steam_baseline.account_region_price.currency !== displayCurrency.code}
                      <div class="text-[11px] font-mono tabular" style="color: var(--muted)">
                        {fmtNative(searchResult.steam_baseline.account_region_price.native_price, searchResult.steam_baseline.account_region_price.currency)}
                        · {formatDisplayRate(
                          searchResult.steam_baseline.account_region_price.currency,
                          effectiveSearchFx,
                          true,
                          searchResult.steam_baseline.account_region_price.native_price,
                          searchResult.steam_baseline.account_region_price.price_rub
                        )}
                      </div>
                    {/if}
                    <div class="text-xs mt-0.5" style="color: var(--muted)">
                      Официальный магазин Steam
                    </div>
                  </div>
                {:else}
                  <div class="flex flex-col gap-1 text-xs">
                    {#if unpricedSteamNote.includes('Ещё не выш')}
                      <span class="font-semibold" style="color: var(--amber)">{unpricedSteamNote}</span>
                    {:else if unpricedSteamNote.includes('Бесплатн')}
                      <span class="font-semibold" style="color: var(--ok)">{unpricedSteamNote}</span>
                    {:else}
                      <span class="font-semibold" style="color: var(--rose)">Не продаётся напрямую в Steam {searchResult.steam_baseline.region}</span>
                    {/if}
                    {#if searchResult.steam_baseline.cheapest_steam_price}
                      <span class="text-[11px] font-mono" style="color: var(--muted)">
                        Мин. в Steam {searchResult.steam_baseline.cheapest_steam_price.region}: {fmtMoney(searchResult.steam_baseline.cheapest_steam_price.price_rub)}
                      </span>
                    {/if}
                  </div>
                {/if}

                <div class="flex items-center gap-2">
                  {#if safeExternalUrl(searchResult.steam_baseline.account_region_price?.url || searchResult.steam_regional?.find((r) => r.url)?.url)}
                    <a
                      href={safeExternalUrl(searchResult.steam_baseline.account_region_price?.url || searchResult.steam_regional?.find((r) => r.url)?.url)}
                      target="_blank"
                      rel="noopener noreferrer"
                      class="ed-btn !py-1.5 text-xs flex-1"
                    >
                      Steam ↗
                    </a>
                  {/if}
                  <button type="button" class="ed-btn !py-1.5 text-xs flex-1" onclick={addCurrentSearchToWishlist}>
                    ★ В вишлист
                  </button>
                </div>
              </div>
            {/if}

            <!-- Card 3: Deluxe / GOTY with color-coded diff vs best standard -->
            {#if searchResult.best_expanded}
              <div
                class="ed-card p-4 flex flex-col justify-between gap-3"
                style="border-color: {heroDeluxe ? (heroDeluxe.isGood ? 'var(--ok-bd)' : 'var(--rose-bd)') : 'var(--accent-bd)'}"
              >
                <div class="flex items-center justify-between gap-1 flex-wrap">
                  <span class="text-[10.5px] font-mono uppercase font-bold" style="color: var(--accent-text)">
                    DELUXE / GOTY
                  </span>
                  {#if heroDeluxe}
                    <span
                      class="text-[10.5px] font-mono font-bold px-2 py-0.5 rounded-full"
                      style={heroDeluxe.isGood
                        ? 'background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);'
                        : 'background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);'}
                    >
                      {fmtDelta(heroDeluxe.dRub)} ({heroDeluxe.dPct >= 0 ? '+' : ''}{heroDeluxe.dPct}%)
                    </span>
                  {/if}
                </div>
                <div class="flex flex-col gap-0.5">
                  <div
                    class="text-2xl font-extrabold font-mono tabular"
                    style="color: {heroDeluxe ? (heroDeluxe.isGood ? 'var(--ok)' : 'var(--rose)') : 'var(--accent-text)'}"
                  >
                    {fmtMoney(searchResult.best_expanded.offer.price_rub)}
                  </div>
                  <div class="text-xs font-semibold truncate">{searchResult.best_expanded.offer.source_name}</div>
                  <div class="text-[11px] truncate" style="color: var(--muted)" title={searchResult.best_expanded.offer.title}>
                    {searchResult.best_expanded.offer.title}
                  </div>
                </div>
                {#if safeExternalUrl(searchResult.best_expanded.offer.url)}
                  <a
                    href={safeExternalUrl(searchResult.best_expanded.offer.url)}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="ed-btn !py-1.5 text-xs w-full"
                  >
                    Открыть Deluxe ↗
                  </a>
                {/if}
              </div>
            {/if}

            <!-- Card 4: Best Other Region Arbitrage (hidden in account_only mode) -->
            {#if searchResult.search_mode !== 'account_only' && searchResult.best_other_region}
              <div class="ed-card ed-card-ok p-4 flex flex-col justify-between gap-3">
                <div class="flex items-center justify-between gap-1">
                  <span class="text-[10.5px] font-mono uppercase font-bold" style="color: var(--ok)">
                    МИНИМУМ В ДРУГОМ РЕГИОНЕ
                  </span>
                  {#if searchResult.other_region_savings_pct && searchResult.other_region_savings_pct > 0}
                    <span class="text-[10.5px] font-mono font-bold px-1.5 py-0.5 rounded" style="background: var(--ok-soft); color: var(--ok)">
                      −{Math.round(searchResult.other_region_savings_pct)}%
                    </span>
                  {/if}
                </div>
                <div class="flex flex-col gap-0.5">
                  <div class="text-2xl font-extrabold font-mono tabular">{fmtMoney(searchResult.best_other_region.offer.price_rub)}</div>
                  {#if searchResult.best_other_region.offer.native_currency && searchResult.best_other_region.offer.native_currency !== displayCurrency.code}
                    <div class="text-[11px] font-mono tabular" style="color: var(--muted)">
                      {fmtNative(searchResult.best_other_region.offer.native_price, searchResult.best_other_region.offer.native_currency)}
                      · {formatDisplayRate(
                        searchResult.best_other_region.offer.native_currency,
                        effectiveSearchFx,
                        true,
                        searchResult.best_other_region.offer.native_price,
                        searchResult.best_other_region.offer.price_rub
                      )}
                    </div>
                  {/if}
                  <div class="text-xs font-semibold truncate">
                    {searchResult.best_other_region.offer.source_name} · {REGION_LABELS[searchResult.best_other_region.verdict.region_tag] || searchResult.best_other_region.verdict.region_tag}
                  </div>
                </div>
                {#if safeExternalUrl(searchResult.best_other_region.offer.url)}
                  <a
                    href={safeExternalUrl(searchResult.best_other_region.offer.url)}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="ed-btn ed-btn-ok !py-1.5 text-xs w-full"
                  >
                    Смотреть лот ↗
                  </a>
                {/if}
              </div>
            {/if}
          </div>

          <!-- Store Run Telemetry Strip (Point 9: completely absent when show_debug_info is false) -->
          {#if settings.show_debug_info}
            <div class="flex flex-wrap items-center justify-between gap-2 text-[11px] font-mono">
              <div class="flex flex-wrap items-center gap-1.5">
                {#each searchResult.store_runs || [] as sr (sr.store_id)}
                  <span
                    class="px-2 py-1 rounded-md flex items-center gap-1.5"
                    style="background: var(--surface); border: 1px solid var(--border)"
                    title={sr.error_detail || sr.status}
                  >
                    <span
                      class="w-1.5 h-1.5 rounded-full"
                      style="background: {sr.status === 'ok' ? 'var(--ok)' : sr.status === 'empty' ? 'var(--muted)' : 'var(--rose)'}"
                    ></span>
                    <span>{sr.store_name}: {sr.offers_count}</span>
                    <span style="color: var(--muted)">({Math.round(sr.latency_ms)}мс)</span>
                  </span>
                {/each}
              </div>
              <span class="px-2 py-1" style="color: var(--muted)" title={searchResult.notice || ''}>
                Σ {Math.round(searchResult.latency_total_ms)} мс · {searchResult.effective_matcher}
              </span>
            </div>
          {/if}

          <!-- SINGLE-COLUMN DUAL-HALF SEGMENTED PRICE SCALE (toggleable in Settings) -->
          {#if settings.show_price_scale}
            <PriceRadar
              {searchResult}
              fxRates={effectiveSearchFx}
              onSelectTab={(t) => {
                resultTab = t;
              }}
            />
          {/if}

          <!-- EDITORIAL OFFERS TABLE SECTION -->
          <section class="ed-card p-4 sm:p-5 flex flex-col gap-3.5">
            <div class="flex flex-wrap items-center gap-1.5 pb-2.5" style="border-bottom: 1px solid var(--border)">
              {#each [
                { id: 'account', label: `Для аккаунта (${searchResult.account?.region})`, count: searchResult.account_offers?.length || 0 },
                { id: 'other', label: 'Другие регионы', count: searchResult.other_region_offers?.length || 0 },
                { id: 'dlc', label: 'DLC', count: dlcOffers.length },
                { id: 'steam', label: 'Steam по регионам', count: searchResult.steam_regional?.length || 0 },
                { id: 'rejected', label: 'Отсеянный мусор', count: trashOffers.length },
              ] as sub (sub.id)}
                <button
                  type="button"
                  class="px-3 py-1.5 rounded-lg text-xs font-semibold flex items-center gap-1.5 cursor-pointer transition-colors"
                  style="background: {resultTab === sub.id ? 'var(--accent-soft)' : 'transparent'}; color: {resultTab === sub.id ? 'var(--accent-text)' : 'var(--muted)'}; border: 1px solid {resultTab === sub.id ? 'var(--accent-bd)' : 'transparent'}"
                  onclick={() => (resultTab = sub.id)}
                >
                  <span>{sub.label}</span>
                  <span class="font-mono tabular text-[11px]">{sub.count}</span>
                </button>
              {/each}
            </div>

            <OffersTable
              mode={resultTab}
              items={resultTab === 'account'
                ? searchResult.account_offers
                : resultTab === 'other'
                  ? searchResult.other_region_offers
                  : resultTab === 'dlc'
                    ? dlcOffers
                    : trashOffers}
              steamRegional={searchResult.steam_regional}
              accountRegion={searchResult.account?.region || 'RU'}
              fxRates={effectiveSearchFx}
              fxSource={searchResult.fx_rates_source || fxSource}
              showDebug={Boolean(settings.show_debug_info)}
              steamHistoricalLow={searchResult.steam_historical_low}
              steamBaseline={searchResult.steam_baseline}
            />
          </section>
        {:else}
          <!-- Calm Editorial Empty State -->
          <div class="grid grid-cols-1 md:grid-cols-3 gap-4">
            <div class="ed-card p-4 flex flex-col gap-1.5">
              <span class="ed-kicker">УНИВЕРСАЛЬНЫЙ ПОИСК</span>
              <p class="text-xs leading-relaxed" style="color: var(--muted)">
                Запросы с дефисами, двоеточиями и подзаголовками DLC (например, «Against the Storm - Keepers of the Stone») нормализуются в единый канонический вид для всех магазинов.
              </p>
            </div>
            <div class="ed-card p-4 flex flex-col gap-1.5">
              <span class="ed-kicker">ЧИСТКА ВЫДАЧИ</span>
              <p class="text-xs leading-relaxed" style="color: var(--muted)">
                Отсекаем оффлайн-активации, аренду аккаунтов, сторонние лаунчеры и несовместимые региональные ограничения.
              </p>
            </div>
            <div class="ed-card p-4 flex flex-col gap-1.5">
              <span class="ed-kicker">ИИ-ПАРСЕР ПЛОЩАДОК</span>
              <p class="text-xs leading-relaxed" style="color: var(--muted)">
                В разделе «Площадки» достаточно вставить ссылку на поиск магазина — ИИ сам разберёт DOM-карточки и соберёт селекторы.
              </p>
            </div>
          </div>
        {/if}
      {/if}

      <!-- ==================== PAGE 2: WISHLIST & HISTORY ==================== -->
      {#if activeView === 'wishlist'}
        <header class="flex flex-wrap items-end justify-between gap-3">
          <div>
            <div class="ed-kicker">02 // МОНИТОРИНГ СКИДОК</div>
            <h1 class="text-xl sm:text-2xl font-bold tracking-tight mt-0.5">
              Вишлист и журнал проверок
            </h1>
          </div>

          <div class="flex flex-wrap items-center gap-2">
            <button
              type="button"
              class="ed-btn text-xs"
              onclick={() => (wlShowHistory = !wlShowHistory)}
              title={wlShowHistory ? 'Вернуться к таблице вишлиста' : 'Открыть журнал последних проверок'}
            >
              {#if wlShowHistory}
                <span class="font-mono" style="color: var(--accent-text)">←</span>
                <span>Вишлист ({filteredWishlist.length})</span>
              {:else}
                <span>Журнал ({history.length})</span>
                <span class="font-mono" style="color: var(--accent-text)">→</span>
              {/if}
            </button>
            {#if wlBatchRunning}
              <span class="font-mono text-xs px-2.5 py-1.5 rounded-lg" style="background: var(--surface-2); color: var(--accent-text)">
                Проверка: {wlBatchDone} / {wlBatchTotal}{#if !wlBatchUsesLlm && (settings.wishlist_concurrency ?? 1) > 1} · ×{settings.wishlist_concurrency}{/if}
              </span>
              <button type="button" class="ed-btn ed-btn-rose text-xs" onclick={stopBatchWishlistCheck}>
                ■ Остановить
              </button>
            {:else}
              <button
                type="button"
                class="ed-btn text-xs"
                disabled={!filteredWishlist.length || checkingWlIds.length > 0}
                onclick={() => runBatchWishlistCheck(true, false)}
              >
                ⚡ Быстро (без LLM)
              </button>
              <button
                type="button"
                class="ed-btn ed-btn-primary text-xs"
                disabled={!filteredWishlist.length || checkingWlIds.length > 0}
                onclick={() => runBatchWishlistCheck(false, false)}
                title="Проверяет игры, которые не обновлялись более 6 часов"
              >
                ↻ Проверить список
              </button>
              <button
                type="button"
                class="ed-btn text-xs"
                disabled={!filteredWishlist.length || checkingWlIds.length > 0}
                onclick={() => runBatchWishlistCheck(false, true)}
                title="Принудительно перепроверить весь список заново, игнорируя 6-часовой кэш"
              >
                ↻ Заново
              </button>
            {/if}
          </div>
        </header>

        <div class="ed-card overflow-hidden flex items-stretch">
          {#if wlShowHistory}
            <button
              type="button"
              class="wl-edge-handle"
              style="border-right: 1px solid var(--border)"
              title="Вернуться к таблице вишлиста"
              onclick={() => (wlShowHistory = false)}
            >
              <span class="font-mono text-sm" style="color: var(--accent-text)">‹</span>
              <span class="text-[10.5px] font-mono tracking-wider uppercase" style="writing-mode: vertical-rl; transform: rotate(180deg);">
                Вишлист ({filteredWishlist.length})
              </span>
            </button>
          {/if}

          <div class="wl-slide-stage">
            <div class="wl-slide-track {wlShowHistory ? 'show-history' : ''}">
              <!-- PANE 1: FULL-WIDTH WISHLIST TABLE -->
              <section class="wl-slide-pane wl-pane-wishlist p-4 sm:p-5 flex flex-col gap-4" inert={wlShowHistory}>
            <div class="p-3 rounded-lg flex flex-wrap items-center gap-2" style="background: var(--surface-2)">
              <input
                class="ed-input flex-1 min-w-[180px]"
                bind:value={wlNewQuery}
                placeholder="Добавить игру или DLC в вишлист..."
                onkeydown={(e) => e.key === 'Enter' && addManualWishlist()}
              />
              <input
                type="number"
                class="ed-input w-36 tabular"
                bind:value={wlNewTarget}
                placeholder={`Цель ${displaySymbol()} (опц.)`}
                aria-label={`Целевая цена в ${displayCurrency.code}`}
                min="0"
                step="0.01"
              />
              <button type="button" class="ed-btn ed-btn-primary text-xs" onclick={addManualWishlist}>
                + Добавить
              </button>
              {#if activeAccount?.steam_profile_url || activeAccount?.steam_id64}
                <button
                  type="button"
                  class="ed-btn ed-btn-soft text-xs"
                  disabled={wlImporting || wlBatchRunning}
                  onclick={() => importWishlistForAccount(activeAccount.id)}
                >
                  {wlImporting ? '⏳ Импорт...' : `↓ Из Steam (${activeAccount.name})`}
                </button>
              {/if}
            </div>

            <div class="flex flex-wrap items-center justify-between gap-2 text-xs">
              <div class="flex flex-wrap items-center gap-2">
                <select class="ed-input !py-1.5 text-xs" bind:value={wlAccountFilter}>
                  <option value="all">Все аккаунты ({wishlist.length})</option>
                  {#if friendAccounts.length > 0}
                    <optgroup label="Мои аккаунты">
                      {#each ownAccounts as acc (acc.id)}
                        <option value={String(acc.id)}>{acc.name} ({acc.region})</option>
                      {/each}
                    </optgroup>
                    <optgroup label="Друзья (подарки)">
                      {#each friendAccounts as acc (acc.id)}
                        <option value={String(acc.id)}>
                          🎁 {acc.name} ({acc.region === 'UNKNOWN' ? 'Global-only' : acc.region})
                        </option>
                      {/each}
                    </optgroup>
                  {:else}
                    {#each accounts as acc (acc.id)}
                      <option value={String(acc.id)}>{acc.name} ({acc.region})</option>
                    {/each}
                  {/if}
                </select>

                <input
                  class="ed-input !py-1.5 text-xs w-44"
                  bind:value={wlTextFilter}
                  placeholder="Фильтр по названию..."
                />

                <select class="ed-input !py-1.5 text-xs" bind:value={wlSort}>
                  <option value="added_desc">Сначала новые</option>
                  <option value="savings_pct_desc">По выгоде vs Steam (% ↓)</option>
                  <option value="savings_desc">По выгоде vs Steam ({displaySymbol()} ↓)</option>
                  <option value="best_asc">По лучшей цене ↑</option>
                  <option value="steam_asc">По цене Steam ↑</option>
                  <option value="checked_desc">Недавно проверенные ↓</option>
                  <option value="name_asc">По алфавиту А–Я</option>
                </select>

                <label class="inline-flex items-center gap-1.5 cursor-pointer select-none px-2.5 py-1.5 rounded-lg" style="background: var(--surface-2)">
                  <input type="checkbox" bind:checked={wlHideOwned} />
                  <span>Скрыть купленные</span>
                </label>
              </div>

              {#if wishlist.length > 0}
                <button
                  type="button"
                  class="ed-btn ed-btn-rose !py-1 !px-2.5 text-xs"
                  disabled={wlBatchRunning}
                  onclick={clearWishlistItems}
                >
                  Очистить
                </button>
              {/if}
            </div>

            {#if !filteredWishlist.length}
              <div class="text-xs py-8 text-center" style="color: var(--muted)">
                Список отслеживания пуст. Добавьте игру выше, из результатов поиска или импортируйте вишлист Steam.
              </div>
            {:else}
              <div class="overflow-x-auto">
                <table class="w-full min-w-[740px] table-fixed border-collapse text-xs">
                  <colgroup>
                    <col />
                    <col class="w-[140px]" />
                    <col class="w-[96px]" />
                    <col class="w-[138px]" />
                    <col class="w-[94px]" />
                    <col class="w-[92px]" />
                    <col class="w-[88px]" />
                  </colgroup>
                  <thead>
                    <tr style="border-bottom: 1px solid var(--border); color: var(--muted)">
                      <th class="py-2 pr-3 text-left font-semibold uppercase tracking-wider text-[10.5px]">
                        <button type="button" class="cursor-pointer hover:underline uppercase" onclick={() => toggleWishlistSort('name')}>
                          Игра{wlSort === 'name_asc' ? ' ↑' : ''}
                        </button>
                      </th>
                      <th class="py-2 px-2 text-left font-semibold uppercase tracking-wider text-[10.5px] whitespace-nowrap">
                        Магазин / Прод.
                      </th>
                      <th class="py-2 px-2 text-right font-semibold uppercase tracking-wider text-[10.5px] whitespace-nowrap">
                        <button type="button" class="cursor-pointer hover:underline uppercase" onclick={() => toggleWishlistSort('best')}>
                          Цена {displaySymbol()}{wlSort === 'best_asc' ? ' ↑' : ''}
                        </button>
                      </th>
                      <th class="py-2 px-2 text-left font-semibold uppercase tracking-wider text-[10.5px] whitespace-nowrap">
                        <button type="button" class="cursor-pointer hover:underline uppercase" onclick={() => toggleWishlistSort('savings')}>
                          vs Steam{wlSort === 'savings_pct_desc' ? ' %↓' : wlSort === 'savings_desc' ? ` ${displaySymbol()}↓` : ''}
                        </button>
                      </th>
                      <th class="py-2 px-2 text-right font-semibold uppercase tracking-wider text-[10.5px] whitespace-nowrap">
                        <button type="button" class="cursor-pointer hover:underline uppercase" onclick={() => toggleWishlistSort('steam')}>
                          Steam {displaySymbol()}{wlSort === 'steam_asc' ? ' ↑' : ''}
                        </button>
                      </th>
                      <th class="py-2 px-2 text-left font-semibold uppercase tracking-wider text-[10.5px] whitespace-nowrap">
                        Регион
                      </th>
                      <th class="py-2 pl-2 text-right font-semibold uppercase tracking-wider text-[10.5px] whitespace-nowrap">
                        Лот
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {#each filteredWishlist as item (item.id)}
                      <tr
                        class="transition-colors"
                        style="border-bottom: 1px solid var(--border); {item.target_price_rub && item.last_best_price_rub != null && item.last_best_price_rub <= item.target_price_rub ? 'background: var(--ok-soft);' : ''}"
                      >
                        <td class="py-2.5 pr-3 align-middle">
                          <div class="flex flex-wrap items-center gap-1.5 min-w-0">
                            <button
                              type="button"
                              class="font-bold text-[13px] text-left hover:underline cursor-pointer truncate max-w-full"
                              style="color: {item.last_check_fallback ? 'var(--amber)' : 'var(--fg)'}"
                              title={item.last_check_fallback
                                ? `${item.query} — последняя проверка выполнена локальным фильтром (LLM была недоступна)`
                                : item.query}
                              onclick={() => runSearch(item.query)}
                            >
                              {item.query}
                            </button>
                            {#if item.owned_on_accounts?.length}
                              <span class="px-1.5 py-0.5 rounded-full text-[10px] font-bold shrink-0" style="background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd);">
                                ✓ Есть
                              </span>
                            {/if}
                            {#if item.target_price_rub && item.last_best_price_rub != null && item.last_best_price_rub <= item.target_price_rub}
                              <span class="px-1.5 py-0.5 rounded-full text-[10px] font-bold shrink-0" style="background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);">
                                ЦЕЛЬ
                              </span>
                            {/if}
                          </div>
                          {#if wishlistMetaParts(item)}
                            <div class="text-[10.5px] font-mono tabular mt-0.5 truncate" style="color: var(--muted)">
                              {wishlistMetaParts(item)}
                            </div>
                          {/if}
                        </td>

                        <td class="py-2.5 px-2 align-middle">
                          {#if item.last_best_store}
                            <div class="font-medium truncate" title={item.last_best_store}>{item.last_best_store}</div>
                            {#if item.last_best_seller}
                              <div class="text-[10.5px] truncate" style="color: var(--muted)" title={item.last_best_seller}>
                                {item.last_best_seller}
                              </div>
                            {/if}
                          {:else}
                            <span style="color: var(--muted)">—</span>
                          {/if}
                        </td>

                        <td class="py-2.5 px-2 align-middle text-right font-mono tabular">
                          {#if item.last_best_price_rub != null}
                            <div
                              class="text-[13px] font-extrabold leading-tight"
                              style={wishlistPriceColor(item)}
                            >
                              {fmtMoney(item.last_best_price_rub)}
                            </div>
                            {#if item._delta !== null && item._delta !== 0}
                              <div class="text-[10px] mt-0.5" style="color: {item._delta < 0 ? 'var(--ok)' : 'var(--rose)'}">
                                Δ {fmtDelta(item._delta)}
                              </div>
                            {/if}
                          {:else}
                            <span style="color: var(--muted)">—</span>
                          {/if}
                        </td>

                        <td class="py-2.5 px-2 align-middle font-mono tabular">
                          {#if item._sav}
                            {#if item._sav.diffRub < -1}
                              <span
                                class="px-2 py-0.5 rounded-full text-[10.5px] font-bold inline-block leading-tight"
                                style="background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);"
                              >
                                {fmtDelta(item._sav.diffRub)} ({item._sav.diffPct}%)
                              </span>
                            {:else if item._sav.diffRub > 1}
                              <span
                                class="px-2 py-0.5 rounded-full text-[10.5px] font-bold inline-block leading-tight"
                                style="background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);"
                              >
                                {fmtDelta(item._sav.diffRub)} (+{item._sav.diffPct}%)
                              </span>
                            {:else}
                              <span
                                class="px-2 py-0.5 rounded-full text-[10px] inline-block"
                                style="background: var(--accent-soft); color: var(--accent-text); border: 1px solid var(--accent-bd);"
                              >
                                ≈ Steam
                              </span>
                            {/if}
                          {:else}
                            <span style="color: var(--muted)">—</span>
                          {/if}
                        </td>

                        <td class="py-2.5 px-2 align-middle text-right font-mono tabular">
                          {#if item.last_steam_price_rub}
                            <div class="text-[12.5px] font-semibold leading-tight" style="color: var(--accent-text)">
                              {fmtMoney(item.last_steam_price_rub)}
                            </div>
                            {#if item.last_steam_discount_pct}
                              <span class="px-1.5 py-0.2 rounded-full text-[10px] font-bold inline-block mt-0.5" style="background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);">
                                −{Math.abs(item.last_steam_discount_pct)}%
                              </span>
                            {/if}
                          {:else}
                            <span style="color: var(--muted)">—</span>
                          {/if}
                        </td>

                        <td class="py-2.5 px-2 align-middle">
                          {#if item.last_best_region}
                            <span
                              class="px-2 py-0.5 rounded-full text-[10px] font-mono font-semibold inline-block truncate max-w-full"
                              style={item._regOk === true
                                ? 'background: var(--ok-soft); color: var(--ok); border: 1px solid var(--ok-bd);'
                                : item._regOk === false
                                  ? 'background: var(--rose-soft); color: var(--rose); border: 1px solid var(--rose-bd);'
                                  : 'background: var(--surface-3); color: var(--muted);'}
                              title={REGION_LABELS[item.last_best_region] || item.last_best_region}
                            >
                              {REGION_LABELS[item.last_best_region] || item.last_best_region}
                            </span>
                          {:else}
                            <span style="color: var(--muted)">—</span>
                          {/if}
                        </td>

                        <td class="py-2.5 pl-2 align-middle text-right whitespace-nowrap">
                          <div class="inline-flex items-center gap-1">
                            {#if safeExternalUrl(item.last_best_url)}
                              <a href={safeExternalUrl(item.last_best_url)} target="_blank" rel="noopener noreferrer" class="ed-btn !py-1 !px-1.5 text-xs" aria-label={`Открыть предложение для ${item.query}`}>
                                ↗
                              </a>
                            {/if}
                            <button
                              type="button"
                              class="ed-btn !py-1 !px-1.5 text-xs"
                              disabled={wlBatchRunning || checkingWlIds.includes(item.id)}
                              onclick={() => checkSingleWishlist(item)}
                              aria-label={`Проверить цену ${item.query}`}
                            >
                              {checkingWlIds.includes(item.id) ? '…' : '↻'}
                            </button>
                            <button
                              type="button"
                              class="ed-btn ed-btn-rose !py-1 !px-1.5 text-xs"
                              disabled={wlBatchRunning || checkingWlIds.includes(item.id)}
                              onclick={() => removeWishlistItem(item.id)}
                              aria-label={`Удалить ${item.query} из вишлиста`}
                            >
                              ✕
                            </button>
                          </div>
                        </td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              </div>
            {/if}
          </section>

              <!-- PANE 2: FULL-WIDTH SEARCH HISTORY LOG -->
              <section class="wl-slide-pane wl-pane-history p-4 sm:p-5 flex flex-col gap-3" inert={!wlShowHistory}>
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div class="ed-kicker">ЖУРНАЛ ЗАПРОСОВ</div>
                    <h2 class="text-base font-bold mt-0.5">Последние проверки ({history.length})</h2>
                  </div>
                  <button
                    type="button"
                    class="ed-btn ed-btn-soft text-xs"
                    onclick={() => (wlShowHistory = false)}
                  >
                    ← Вернуться к вишлисту
                  </button>
                </div>

                {#if !history.length}
                  <div class="text-xs py-8 text-center" style="color: var(--muted)">История поисков пока пуста.</div>
                {:else}
                  <div class="grid grid-cols-1 md:grid-cols-2 gap-2.5 max-h-[680px] overflow-y-auto pr-1">
                    {#each history as h (h.id)}
                      <button
                        type="button"
                        class="text-left p-3 rounded-lg transition-colors cursor-pointer flex items-center justify-between gap-3"
                        style="background: var(--surface-2); border: 1px solid var(--border)"
                        onclick={() => openHistoryEntry(h.id)}
                      >
                        <div class="min-w-0">
                          <div class="font-semibold text-xs truncate">{h.query}</div>
                          <div class="text-[11px] font-mono mt-0.5" style="color: var(--muted)">
                            {h.account_region} · {h.total_offers} лотов · {fmtDate(h.created_at)}
                          </div>
                        </div>
                        <div class="text-right font-mono tabular shrink-0">
                          <div class="text-xs font-bold" style="color: var(--accent-text)">{fmtMoney(h.best_account_price_rub)}</div>
                          <div class="text-[10.5px]" style="color: var(--muted)">{h.best_account_store || '—'}</div>
                        </div>
                      </button>
                    {/each}
                  </div>
                {/if}
              </section>
            </div>
          </div>

          {#if !wlShowHistory}
            <button
              type="button"
              class="wl-edge-handle"
              style="border-left: 1px solid var(--border)"
              title="Открыть журнал запросов"
              onclick={() => (wlShowHistory = true)}
            >
              <span class="font-mono text-sm" style="color: var(--accent-text)">›</span>
              <span class="text-[10.5px] font-mono tracking-wider uppercase" style="writing-mode: vertical-rl;">
                Журнал ({history.length})
              </span>
            </button>
          {/if}
        </div>
      {/if}

      <!-- ==================== PAGE 3: STEAM ACCOUNTS ==================== -->
      {#if activeView === 'accounts'}
        <header class="flex flex-wrap items-end justify-between gap-3">
          <div>
            <div class="ed-kicker">03 // ПРОФИЛИ РЕГИОНОВ STEAM (ЛОКАЛЬНО)</div>
            <h1 class="text-xl sm:text-2xl font-bold tracking-tight mt-0.5">
              Профили регионов и синхронизация библиотек
            </h1>
            <p class="text-xs mt-1" style="color: var(--muted)">
              Хранятся только локально в приложении — для фильтрации ключей по региону и чтения вашего публичного вишлиста/библиотеки Steam. В самом Steam ничего не регистрируется.
            </p>
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <button
              type="button"
              class="ed-btn text-xs"
              disabled={probingProfiles}
              onclick={probeProfiles}
              title="Получить ID64 и страну из публичных профилей Steam (loccountrycode) одним пакетным запросом"
            >
              {probingProfiles ? '⏳ Проверка...' : '🔍 Проверить страны профилей'}
            </button>
            {#if accForm.id}
              <button type="button" class="ed-btn text-xs" onclick={resetAccForm}>← Новый профиль</button>
            {/if}
          </div>
        </header>

        <div class="grid grid-cols-1 xl:grid-cols-12 gap-4">
          <section class="xl:col-span-7 grid grid-cols-1 sm:grid-cols-2 gap-3 self-start">
            {#each accounts as acc (acc.id)}
              <div
                class="ed-card p-4 flex flex-col justify-between gap-3"
                style="border-color: {acc.id === activeAccount?.id ? 'var(--accent-bd)' : 'var(--border)'}"
              >
                <div class="flex flex-col gap-1.5">
                  <div class="flex items-center justify-between gap-2">
                    <div class="flex items-center gap-1.5 min-w-0">
                      <span class="font-bold text-sm truncate">{acc.name}</span>
                      {#if acc.is_friend}
                        <span class="px-1.5 py-0.5 rounded-full text-[10px] font-bold shrink-0" style="background: var(--amber-soft); color: var(--amber); border: 1px solid var(--amber-bd);">
                          🎁 Друг
                        </span>
                      {/if}
                    </div>
                    <span class="font-mono text-xs px-2 py-0.5 rounded font-bold shrink-0" style="background: var(--surface-2); color: var(--accent-text)">
                      {acc.region === 'UNKNOWN' ? 'Global-only' : `${acc.region} · ${acc.currency}`}
                    </span>
                  </div>

                  <div class="flex flex-wrap items-center gap-1.5 text-[11px] font-mono" style="color: var(--muted)">
                    <span>{acc.allow_keys ? '✓ Ключи' : '✕ Без ключей'}</span>
                    <span>· {acc.allow_gifts ? '✓ Гифты' : '✕ Без гифтов'}</span>
                    {#if acc.is_default}
                      <span style="color: var(--ok)">· По умолчанию</span>
                    {/if}
                  </div>

                  {#if acc.steam_id64 || acc.owned_games_count > 0 || acc.profile_country}
                    <div class="text-xs px-2.5 py-1.5 rounded-lg font-mono flex flex-col gap-0.5" style="background: var(--surface-2)">
                      {#if acc.steam_id64}
                        <div>ID64: {acc.steam_id64}</div>
                      {/if}
                      {#if acc.owned_games_count > 0}
                        <div style="color: var(--ok)">Игр в библиотеке: {acc.owned_games_count}</div>
                      {/if}
                      {#if acc.profile_country}
                        <div
                          style="color: {acc.region !== 'UNKNOWN' && acc.profile_country !== acc.region ? 'var(--amber)' : 'var(--muted)'}"
                          title="Страна из публичного профиля Steam (loccountrycode). Это ориентир — реальный регион магазина может отличаться."
                        >
                          Профиль Steam: {acc.profile_country}{#if acc.region !== 'UNKNOWN' && acc.profile_country !== acc.region} (≠ {acc.region}){/if}
                        </div>
                      {/if}
                    </div>
                  {/if}

                  {#if acc.notes}
                    <div class="text-xs" style="color: var(--muted)">{acc.notes}</div>
                  {/if}
                </div>

                <div class="flex flex-wrap items-center gap-1.5 pt-1">
                  <button
                    type="button"
                    class="ed-btn !py-1 !px-2.5 text-xs {acc.id === activeAccount?.id ? 'ed-btn-soft' : ''}"
                    onclick={() => {
                      activeAccountId = acc.id;
                      showToast(`Активен профиль: ${acc.name}`);
                    }}
                  >
                    {acc.id === activeAccount?.id ? '✓ Активен' : 'Выбрать'}
                  </button>

                  {#if acc.steam_profile_url || acc.steam_id64}
                    <button
                      type="button"
                      class="ed-btn !py-1 !px-2.5 text-xs"
                      disabled={accBusyId === acc.id}
                      onclick={() => syncAccountLibrary(acc)}
                    >
                      {accBusyId === acc.id ? '⏳...' : '↻ Библиотека'}
                    </button>
                    <button
                      type="button"
                      class="ed-btn !py-1 !px-2.5 text-xs"
                      disabled={wlImporting || wlBatchRunning}
                      onclick={() => importWishlistForAccount(acc.id)}
                    >
                      ↓ Вишлист
                    </button>
                  {/if}

                  <button type="button" class="ed-btn !py-1 !px-2.5 text-xs" onclick={() => editAccount(acc)}>
                    Изм.
                  </button>
                  <button type="button" class="ed-btn ed-btn-rose !py-1 !px-2 text-xs" disabled={wlBatchRunning} onclick={() => removeAccount(acc)}>
                    ✕
                  </button>
                </div>
              </div>
            {/each}
          </section>

          <section class="xl:col-span-5 ed-card p-4 sm:p-5 flex flex-col gap-3 self-start">
            <div>
              <div class="ed-kicker">
                {accForm.id ? 'РЕДАКТИРОВАНИЕ ПРОФИЛЯ' : 'ЛОКАЛЬНЫЙ ПРОФИЛЬ В ПРИЛОЖЕНИИ'}
              </div>
              <h2 class="text-base font-bold mt-0.5">
                {accForm.id ? accForm.name : 'Добавить профиль региона Steam'}
              </h2>
            </div>

            <label class="flex flex-col gap-1 text-xs">
              <span style="color: var(--muted)">Название профиля</span>
              <input
                class="ed-input"
                style={accNameError ? 'border-color: var(--rose)' : ''}
                bind:value={accForm.name}
                oninput={() => (accNameError = '')}
                placeholder="Например: Основной РФ / Казахстан"
              />
              {#if accNameError}
                <span class="text-[11px]" style="color: var(--rose)">{accNameError}</span>
              {/if}
            </label>

            <div class="grid grid-cols-2 gap-2.5">
              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">Регион магазина Steam</span>
                <select
                  class="ed-input"
                  bind:value={accForm.region}
                  onchange={() => {
                    if (REGION_TO_CURRENCY[accForm.region]) {
                      accForm.currency = REGION_TO_CURRENCY[accForm.region];
                    }
                    if (accForm.region === 'UNKNOWN') {
                      accForm.allow_gifts = false;
                    }
                  }}
                >
                  {#each Object.keys(REGION_TO_CURRENCY) as r (r)}
                    <option value={r}>{r} — {REGION_LABELS[r] || r}</option>
                  {/each}
                </select>
              </label>

              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">Валюта кошелька</span>
                <select class="ed-input" bind:value={accForm.currency}>
                  {#each DISPLAY_CURRENCIES as c (c)}
                    <option value={c}>{c}</option>
                  {/each}
                </select>
              </label>
            </div>

            {#if accForm.region === 'UNKNOWN'}
              <div class="text-[11px] px-2.5 py-2 rounded-lg leading-snug" style="background: var(--amber-soft); color: var(--amber); border: 1px solid var(--amber-bd);">
                При неизвестном регионе ищутся <b>только Global-ключи</b> (безопасно для РФ, КЗ, УА, ЕС). Гифты Steam лучше оставить выключенными; эталонная цена Steam берётся с вашего основного аккаунта.
              </div>
            {/if}

            <label class="flex flex-col gap-1 text-xs">
              <span style="color: var(--muted)">Ссылка на публичный профиль Steam или SteamID64</span>
              <input
                class="ed-input font-mono text-xs"
                bind:value={accForm.steam_profile_url}
                oninput={() => {
                  if (!accForm.name.trim()) {
                    const guessed = deriveNameFromSteamUrl(accForm.steam_profile_url, accForm.region);
                    if (guessed) accNameError = '';
                  }
                }}
                placeholder="https://steamcommunity.com/id/... или 76561198..."
              />
              <span class="text-[10.5px]" style="color: var(--muted)">
                Если оставить название пустым, оно заполнится автоматически из ссылки на Steam.
              </span>
            </label>

            <div class="flex flex-wrap items-center gap-4 text-xs py-1">
              <label class="inline-flex items-center gap-1.5 cursor-pointer">
                <input type="checkbox" bind:checked={accForm.allow_keys} />
                <span>Разрешить ключи</span>
              </label>
              <label class="inline-flex items-center gap-1.5 cursor-pointer">
                <input type="checkbox" bind:checked={accForm.allow_gifts} />
                <span>Разрешить Steam Gifts</span>
              </label>
              <label
                class="inline-flex items-center gap-1.5 cursor-pointer"
                title="Друзья не попадают в ваш личный бейдж «Уже есть» и список ваших аккаунтов, но их вишлисты и подсказки для подарков работают"
              >
                <input
                  type="checkbox"
                  bind:checked={accForm.is_friend}
                  onchange={() => {
                    if (accForm.is_friend) accForm.is_default = false;
                  }}
                />
                <span>🎁 Друг (для подарков)</span>
              </label>
              <label
                class="inline-flex items-center gap-1.5 cursor-pointer"
                style={accForm.is_friend ? 'opacity: 0.45;' : ''}
                title="Выбирается автоматически при открытии программы и в поиске"
              >
                <input type="checkbox" disabled={accForm.is_friend} bind:checked={accForm.is_default} />
                <span>По умолчанию</span>
              </label>
            </div>

            <label class="flex flex-col gap-1 text-xs">
              <span style="color: var(--muted)">Заметка</span>
              <input class="ed-input" bind:value={accForm.notes} placeholder="Опционально..." />
            </label>

            <div class="flex items-center gap-2 pt-1">
              <button type="button" class="ed-btn ed-btn-primary flex-1" onclick={saveAccount}>
                {accForm.id ? 'Сохранить изменения' : 'Сохранить профиль'}
              </button>
              {#if accForm.id}
                <button type="button" class="ed-btn" onclick={resetAccForm}>Отмена</button>
              {/if}
            </div>
          </section>
        </div>
      {/if}

      <!-- ==================== PAGE 4: STORES & AI CONNECTOR BUILDER ==================== -->
      {#if activeView === 'stores'}
        <header class="flex flex-wrap items-end justify-between gap-3">
          <div>
            <div class="ed-kicker">04 // ИСТОЧНИКИ И ПАРСЕРЫ</div>
            <h1 class="text-xl sm:text-2xl font-bold tracking-tight mt-0.5">
              Торговые площадки и ИИ-конструктор парсеров
            </h1>
            <p class="text-xs mt-1" style="color: var(--muted)">
              Включайте встроенные магазины или подключайте новые витрины с автоматическим подбором селекторов через LLM и прослойку чтения страниц.
            </p>
          </div>

          <div class="flex flex-wrap items-center gap-2">
            {#if missingBuiltinsCount > 0}
              <button
                type="button"
                class="ed-btn"
                disabled={restoringBuiltins}
                onclick={restoreBuiltinStores}
              >
                {restoringBuiltins
                  ? 'Восстановление...'
                  : `↺ Восстановить встроенные (${missingBuiltinsCount})`}
              </button>
            {/if}
            <button
              type="button"
              class="ed-btn ed-btn-primary"
              onclick={() => {
                editingStore = null;
                storeModalOpen = true;
              }}
            >
              + Добавить площадку
            </button>
          </div>
        </header>

        <div class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3.5">
          {#each stores as st (st.id)}
            <div
              class="ed-card p-4 flex flex-col justify-between gap-3 transition-opacity"
              style="opacity: {st.enabled ? 1 : 0.65}"
            >
              <div class="flex flex-col gap-1.5">
                <div class="flex items-center justify-between gap-2">
                  <div class="flex items-center gap-2.5 min-w-0">
                    <label class="ed-switch" title={st.enabled ? 'Отключить площадку' : 'Включить площадку'}>
                      <input
                        type="checkbox"
                        checked={st.enabled}
                        onchange={(e) => toggleStoreEnabled(st, e.currentTarget)}
                      />
                      <span class="ed-slider"></span>
                    </label>
                    <span class="font-bold text-sm truncate">{st.name}</span>
                  </div>
                  <span class="font-mono text-[10px] px-2 py-0.5 rounded shrink-0" style="background: var(--surface-2); color: var(--accent-text)">
                    {st.is_builtin ? 'BUILTIN' : st.kind === 'custom_json' ? 'JSON API' : 'HTML'}
                  </span>
                </div>

                {#if st.url_template}
                  <div class="font-mono text-[11px] truncate" style="color: var(--muted)" title={st.url_template}>
                    {st.url_template}
                  </div>
                {/if}
                {#if st.notes}
                  <div class="text-xs leading-snug" style="color: var(--muted)">{st.notes}</div>
                {/if}
              </div>

              <div class="flex items-center justify-between gap-2 pt-1">
                <span class="text-[11px] font-mono" style="color: {st.enabled ? 'var(--ok)' : 'var(--muted)'}">
                  {st.enabled ? '● Активна' : '○ Отключена'}
                </span>

                <div class="flex items-center gap-1.5">
                  <button
                    type="button"
                    class="ed-btn !py-1 !px-2.5 text-xs"
                    onclick={() => {
                      editingStore = st;
                      storeModalOpen = true;
                    }}
                  >
                    Настроить / Тест
                  </button>
                  {#if st.id !== 'steam_official'}
                    <button
                      type="button"
                      class="ed-btn ed-btn-rose !py-1 !px-2 text-xs"
                      title="Удалить площадку"
                      aria-label="Удалить площадку"
                      onclick={() => removeStore(st)}
                    >
                      ✕
                    </button>
                  {/if}
                </div>
              </div>
            </div>
          {/each}
        </div>
      {/if}

      <!-- ==================== PAGE 5: AI & STEAM API SETTINGS ==================== -->
      {#if activeView === 'settings'}
        <header>
          <div class="ed-kicker">05 // КОНФИГУРАЦИЯ ДВИЖКА</div>
          <h1 class="text-xl sm:text-2xl font-bold tracking-tight mt-0.5">
            Провайдер LLM, Steam Web API и правила сравнения
          </h1>
        </header>

        <div class="grid grid-cols-1 xl:grid-cols-12 gap-4">
          <section class="xl:col-span-7 ed-card p-4 sm:p-5 flex flex-col gap-3.5">
            <div>
              <div class="ed-kicker">LLM ENGINE</div>
              <h2 class="text-base font-bold mt-0.5">Подключение ИИ-модели</h2>
              <p class="text-xs mt-0.5" style="color: var(--muted)">
                Используется для фильтрации шумных маркетплейсов и автонастройки CSS/JSON-селекторов новых торговых площадок.
              </p>
            </div>

            <!-- Saved LLM Profiles -->
            <div class="p-3 rounded-lg flex flex-col gap-2.5" style="background: var(--surface-2); border: 1px solid var(--border)">
              <div class="flex items-center justify-between gap-2">
                <span class="text-[11px] font-mono uppercase tracking-wider font-semibold" style="color: var(--accent-text)">
                  Профили LLM ({llmProfiles.length})
                </span>
                <span class="text-[10.5px]" style="color: var(--muted)">
                  Быстрое переключение провайдера, модели и ключа
                </span>
              </div>

              {#if llmProfiles.length > 0}
                <div class="flex flex-wrap gap-1.5">
                  {#each llmProfiles as prof (prof.id)}
                    <div
                      class="inline-flex items-center gap-1 rounded-full pl-2.5 pr-1 py-1 text-xs"
                      style={isLlmProfileActive(prof)
                        ? 'background: var(--accent-soft); border: 1px solid var(--accent-bd); color: var(--accent-text)'
                        : 'background: var(--surface); border: 1px solid var(--border); color: var(--fg)'}
                    >
                      <button
                        type="button"
                        class="flex items-center gap-1.5 cursor-pointer text-left"
                        title={`${prof.api_provider} · ${prof.model}${prof.has_api_key ? ' · ключ сохранён' : ''}`}
                        onclick={() => activateLlmProfile(prof)}
                      >
                        <span class="font-semibold">{prof.name}</span>
                        <span class="font-mono text-[10px] opacity-75 max-w-[140px] truncate">{prof.model}</span>
                      </button>
                      <button
                        type="button"
                        class="w-5 h-5 rounded-full inline-flex items-center justify-center text-[10px] cursor-pointer hover:opacity-100 opacity-60"
                        style="color: var(--rose)"
                        title="Удалить профиль"
                        onclick={() => deleteLlmProfile(prof)}
                      >
                        ✕
                      </button>
                    </div>
                  {/each}
                </div>
              {:else}
                <div class="text-[11px]" style="color: var(--muted)">
                  Профили ещё не сохранены. Настройте провайдера ниже и сохраните его как профиль для переключения в 1 клик.
                </div>
              {/if}

              <div class="flex flex-wrap items-center gap-2">
                <input
                  class="ed-input flex-1 min-w-[180px] text-xs !py-1.5"
                  bind:value={newProfileName}
                  placeholder="Название профиля (напр. OpenRouter Free, Ollama 7B)..."
                  onkeydown={(e) => e.key === 'Enter' && saveCurrentAsProfile()}
                />
                <button
                  type="button"
                  class="ed-btn ed-btn-soft !py-1.5 text-xs"
                  disabled={savingProfile}
                  onclick={saveCurrentAsProfile}
                >
                  {savingProfile ? 'Сохранение...' : '+ Сохранить профиль'}
                </button>
              </div>
            </div>

            <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">Пресет провайдера</span>
                <select
                  class="ed-input"
                  value={setProvider}
                  onchange={(e) => handleProviderChange(e.currentTarget.value)}
                >
                  {#each PROVIDER_PRESETS as p (p.id)}
                    <option value={p.id}>{p.label}</option>
                  {/each}
                </select>
              </label>

              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">Base URL (OpenAI-совместимый)</span>
                <input class="ed-input font-mono text-xs" bind:value={setBaseUrl} />
              </label>
            </div>

            <label class="flex flex-col gap-1 text-xs">
              <div class="flex items-center justify-between">
                <span style="color: var(--muted)">
                  API-ключ {isLocalProvider(setProvider, setBaseUrl) ? '(не нужен для локального сервера)' : ''}
                </span>
                {#if settings.has_api_key && sameKeyOrigin}
                  <span class="font-mono text-[11px]" style="color: var(--ok)">
                    Сохранён: {settings.api_key_masked}
                  </span>
                {:else if settings.has_api_key && !isLocalProvider(setProvider, setBaseUrl)}
                  <span class="font-mono text-[11px]" style="color: var(--amber)">
                    Другой провайдер — введите ключ
                  </span>
                {/if}
              </div>
              <div class="flex items-center gap-2">
                <input
                  type="password"
                  class="ed-input flex-1 font-mono text-xs"
                  bind:value={setApiKey}
                  placeholder={settings.has_api_key && sameKeyOrigin ? 'Оставьте пустым, чтобы не менять ключ...' : 'Вставьте API-ключ для этого провайдера...'}
                />
                {#if settings.has_api_key && sameKeyOrigin}
                  <button
                    type="button"
                    class="ed-btn ed-btn-rose text-xs"
                    onclick={() => clearSavedKeyOnly(false)}
                  >
                    Удалить ключ
                  </button>
                {/if}
              </div>
            </label>

            <div class="flex flex-col gap-1.5 text-xs">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <span style="color: var(--muted)">Рабочая модель</span>
                <button
                  type="button"
                  class="ed-btn !py-1 !px-2.5 text-xs"
                  disabled={loadingModels}
                  onclick={fetchModelsCatalog}
                >
                  {loadingModels ? '⏳ Загрузка...' : '↻ Загрузить список моделей'}
                </button>
              </div>
              <input class="ed-input font-mono text-xs" bind:value={setModel} placeholder="nvidia/nemotron-3.5-super-vl:free" />
              <p class="text-[11px] leading-snug" style="color: var(--muted)">
                Для быстрого сканирования вишлиста рекомендуется выбирать быстрые модели <strong>без thinking/reasoning</strong> — задача классификации не требует длинных рассуждений и реже упирается в таймаут.
              </p>

              {#if loadedModels.length > 0}
                <select
                  class="ed-input font-mono text-xs mt-1"
                  value={setModel}
                  onchange={(e) => (setModel = e.currentTarget.value)}
                >
                  {#each loadedModels as m (m.id)}
                    <option value={m.id}>{m.id} {m.name ? `— ${m.name}` : ''}</option>
                  {/each}
                </select>
              {/if}
            </div>

            {#if setProvider === 'openrouter'}
              <label class="inline-flex items-center gap-2 text-xs cursor-pointer">
                <input type="checkbox" bind:checked={setFreeOnly} />
                <span>Строгая защита <code>:free</code> (блокировать платные модели на OpenRouter)</span>
              </label>
            {/if}

            <div class="flex flex-wrap items-center gap-2 pt-1">
              <button type="button" class="ed-btn ed-btn-soft" disabled={testingLlm} onclick={testLlmConnection}>
                {testingLlm ? '⏳ Проверка...' : '⚡ Проверить подключение'}
              </button>
              <button type="button" class="ed-btn ed-btn-primary" disabled={savingSettings} onclick={() => saveAllSettings(false, false)}>
                {savingSettings ? 'Сохранение...' : 'Сохранить настройки'}
              </button>
            </div>

            {#if llmTestReport}
              <div
                class="p-3 rounded-lg text-xs font-mono"
                style="background: var(--surface-2); border: 1px solid {llmTestReport.ok ? 'var(--ok-bd)' : 'var(--rose-bd)'}"
              >
                {#if llmTestReport.ok}
                  <div style="color: var(--ok)">
                    ✓ Подключение активно · Модель: {llmTestReport.model_actual} · {Math.round(llmTestReport.latency_ms || 0)} мс
                  </div>
                {:else}
                  <div style="color: var(--rose)">✕ Ошибка: {llmTestReport.error}</div>
                {/if}
              </div>
            {/if}
          </section>

          <section class="xl:col-span-5 flex flex-col gap-4">
            <div class="ed-card p-4 sm:p-5 flex flex-col gap-3">
              <div>
                <div class="ed-kicker">STEAM WEB API</div>
                <h2 class="text-base font-bold mt-0.5">Ключ Steam Web API (опционально)</h2>
                <p class="text-xs mt-0.5" style="color: var(--muted)">
                  Позволяет надёжно синхронизировать библиотеку игр даже при закрытом анонимном XML-фиде Steam.
                </p>
              </div>

              <div class="flex items-center justify-between text-xs">
                <span style="color: var(--muted)">Статус ключа:</span>
                <span class="font-mono" style="color: {settings.has_steam_api_key ? 'var(--ok)' : 'var(--muted)'}">
                  {settings.has_steam_api_key ? settings.steam_api_key_masked : 'Не задан'}
                </span>
              </div>

              <div class="flex items-center gap-2">
                <input
                  type="password"
                  class="ed-input flex-1 font-mono text-xs"
                  bind:value={setSteamKey}
                  placeholder="Steam Web API Key..."
                />
                {#if settings.has_steam_api_key}
                  <button
                    type="button"
                    class="ed-btn ed-btn-rose text-xs"
                    onclick={() => clearSavedKeyOnly(true)}
                  >
                    Очистить
                  </button>
                {/if}
              </div>
            </div>

            <div class="ed-card p-4 sm:p-5 flex flex-col gap-3">
              <div>
                <div class="ed-kicker">ПРАВИЛА ОТБОРА</div>
                <h2 class="text-base font-bold mt-0.5">Параметры по умолчанию</h2>
              </div>

              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">
                  Порог рекомендации Deluxe / GOTY над Standard: <strong class="font-mono" style="color: var(--accent-text)">+{setDeltaPct}%</strong>
                </span>
                <input type="range" min="0" max="50" step="1" bind:value={setDeltaPct} />
              </label>

              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">Режим фильтрации по умолчанию</span>
                <select class="ed-input" bind:value={setDefMatcher}>
                  <option value="hybrid_all">Гибрид (Префильтр + LLM)</option>
                  <option value="openrouter_full">Полный LLM-анализ</option>
                  <option value="deterministic">Только локальные правила</option>
                </select>
              </label>

              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">Региональный режим по умолчанию</span>
                <select class="ed-input" bind:value={setDefSearch}>
                  <option value="account_only">Строго регион аккаунта</option>
                  <option value="compare_all">Аккаунт + сравнение регионов</option>
                  <option value="custom_regions">Свой список регионов</option>
                </select>
              </label>

              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">
                  Хранить записей в журнале проверок <span class="font-mono">(10–500)</span>
                </span>
                <input
                  type="number"
                  min="10"
                  max="500"
                  step="10"
                  class="ed-input font-mono text-xs tabular"
                  bind:value={setHistoryLimit}
                />
              </label>

              <label class="flex flex-col gap-1 text-xs">
                <span style="color: var(--muted)">
                  Многопоточная проверка вишлиста:
                  <strong class="font-mono" style="color: var(--accent-text)">
                    {setWishlistConcurrency <= 1 ? '1 поток (по очереди)' : `×${setWishlistConcurrency} параллельно`}
                  </strong>
                </span>
                <input type="range" min="1" max="8" step="1" bind:value={setWishlistConcurrency} />
                <span class="text-[10.5px]" style="color: var(--muted)">
                  1 — по очереди; 2–4 — оптимально; 5–8 — максимально быстро, но выше риск 429 на бесплатных LLM.
                </span>
              </label>

              <div class="flex flex-col gap-2 pt-1 border-t" style="border-color: var(--border)">
                <label class="inline-flex items-center gap-2 text-xs cursor-pointer">
                  <input type="checkbox" bind:checked={setShowDebugInfo} />
                  <span>Показывать отладочную информацию (тайминги, <code>filter_stage</code>, причины)</span>
                </label>
                <label class="inline-flex items-center gap-2 text-xs cursor-pointer">
                  <input type="checkbox" bind:checked={setShowPriceScale} />
                  <span>Показывать сегментную шкалу цен над таблицей</span>
                </label>
              </div>

              <button
                type="button"
                class="ed-btn ed-btn-primary w-full"
                disabled={savingSettings}
                onclick={() => saveAllSettings(false, false)}
              >
                Сохранить все параметры
              </button>
            </div>
          </section>

          <section class="xl:col-span-12 ed-card p-4 sm:p-5 flex flex-col gap-3">
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div>
                <div class="ed-kicker">БРАУЗЕРНОЕ РАСШИРЕНИЕ (MANIFEST V3)</div>
                <h2 class="text-base font-bold mt-0.5">Плагин для Steam Store (Chromium + Firefox)</h2>
                <p class="text-xs mt-0.5 max-w-2xl" style="color: var(--muted)">
                  Показывает лучшие цены и региональные цены Steam прямо на странице игры в Steam.
                  Доступ открыт только на узкий API <code>/api/ext/*</code> по токену сопряжения — настройки и ключи LLM расширению недоступны.
                </p>
              </div>
              <label class="inline-flex items-center gap-2 text-xs font-semibold cursor-pointer shrink-0">
                <span style="color: var(--muted)">{extSettings.enabled ? 'Включено' : 'Выключено'}</span>
                <span class="ed-switch">
                  <input
                    type="checkbox"
                    checked={extSettings.enabled}
                    disabled={extBusy}
                    onchange={async (e) => {
                      const el = e.currentTarget;
                      const next = el.checked;
                      const ok = await updateExtensionIntegration(
                        { enabled: next },
                        next
                          ? 'Интеграция с расширением включена'
                          : 'Интеграция с расширением выключена'
                      );
                      if (!ok) el.checked = Boolean(extSettings.enabled);
                    }}
                  />
                  <span class="ed-slider"></span>
                </span>
              </label>
            </div>

            {#if extSettings.enabled && extSettings.token}
              <div class="flex flex-wrap items-center gap-2 pt-1">
                <input
                  type={extShowToken ? 'text' : 'password'}
                  readonly
                  class="ed-input font-mono text-xs flex-1 min-w-[220px]"
                  value={extSettings.token}
                  aria-label="Токен сопряжения расширения"
                />
                <button
                  type="button"
                  class="ed-btn text-xs"
                  onclick={() => (extShowToken = !extShowToken)}
                >
                  {extShowToken ? 'Скрыть' : 'Показать'}
                </button>
                <button
                  type="button"
                  class="ed-btn ed-btn-soft text-xs"
                  onclick={copyExtensionToken}
                >
                  Копировать токен
                </button>
                <button
                  type="button"
                  class="ed-btn ed-btn-rose text-xs"
                  disabled={extBusy}
                  onclick={() =>
                    updateExtensionIntegration(
                      { regenerate_token: true },
                      'Токен перегенерирован — обновите его в расширении'
                    )}
                >
                  ↻ Новый токен
                </button>
              </div>
            {/if}
          </section>

          <section class="xl:col-span-12 ed-card p-4 sm:p-5 flex flex-col gap-3">
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div>
                <div class="ed-kicker">КЛИЕНТ STEAM (ВСТРОЕННЫЙ МОСТ CEF / CDP)</div>
                <h2 class="text-base font-bold mt-0.5">Прямая интеграция в десктопный клиент Steam</h2>
                <p class="text-xs mt-0.5 max-w-2xl" style="color: var(--muted)">
                  Встраивает карточку цен SDH прямо на страницы игр в магазине внутри клиента Steam без сторонних мод-лоадеров.
                  Работает в изолированном JS-мире (<code>Page.createIsolatedWorld</code>) без передачи токенов странице магазина, а внешние предложения открывает в вашем системном браузере.
                </p>
              </div>
              <label class="inline-flex items-center gap-2 text-xs font-semibold cursor-pointer shrink-0">
                <span style="color: var(--muted)">{steamClient.enabled ? 'Включено' : 'Выключено'}</span>
                <span class="ed-switch">
                  <input
                    type="checkbox"
                    checked={steamClient.enabled}
                    disabled={steamBusy}
                    onchange={(e) => toggleSteamClientMaster(e.currentTarget.checked, e.currentTarget)}
                  />
                  <span class="ed-slider"></span>
                </span>
              </label>
            </div>

            <div class="flex flex-wrap items-center gap-2 text-xs">
              {#if steamClient.cef_flag?.cef_flag_present}
                <span
                  class="px-2.5 py-1 rounded-md font-mono font-semibold"
                  style="background: var(--ok-soft); border: 1px solid var(--ok-bd); color: var(--ok);"
                  title={(steamClient.cef_flag?.flag_paths || []).join('\n')}
                >
                  ● Флаг CEF активен
                </span>
              {:else if steamClient.cef_flag?.steam_detected}
                <span
                  class="px-2.5 py-1 rounded-md font-mono font-semibold"
                  style="background: var(--amber-soft); border: 1px solid var(--amber-bd); color: var(--amber);"
                  title={(steamClient.cef_flag?.steam_dirs || []).join('\n')}
                >
                  ○ Флаг CEF ещё не создан
                </span>
              {:else}
                <span
                  class="px-2.5 py-1 rounded-md font-mono"
                  style="background: var(--surface-2); border: 1px solid var(--border); color: var(--muted);"
                >
                  Папка Steam не обнаружена автоматически
                </span>
              {/if}

              {#if steamClient.cef_flag?.launcher_configured}
                <span
                  class="px-2.5 py-1 rounded-md font-mono font-semibold tabular"
                  style="background: var(--ok-soft); border: 1px solid var(--ok-bd); color: var(--ok);"
                  title={steamClient.cef_flag?.launcher_path || ''}
                >
                  ● Ярлык Steam: порт {steamClient.cef_flag.launcher_port}
                </span>
              {/if}

              {#if steamClient.enabled}
                {#if steamClient.runtime?.cdp_reachable}
                  <span
                    class="px-2.5 py-1 rounded-md font-mono font-semibold tabular"
                    style="background: var(--ok-soft); border: 1px solid var(--ok-bd); color: var(--ok);"
                  >
                    ● Steam CEF подключён (:{steamClient.cdp_port}) · вкладок магазина: {steamClient.runtime?.attached_tabs ?? 0}
                  </span>
                  {#if steamClient.runtime?.browser_version}
                    <span
                      class="px-2 py-1 rounded-md font-mono"
                      style="background: var(--surface-2); border: 1px solid var(--border); color: var(--muted);"
                    >
                      {steamClient.runtime.browser_version}
                    </span>
                  {/if}
                {:else if steamClient.runtime?.port_conflict}
                  <span
                    class="px-2.5 py-1 rounded-md font-mono font-semibold tabular"
                    style="background: var(--rose-soft); border: 1px solid var(--rose-bd); color: var(--rose);"
                  >
                    ✕ Порт {steamClient.cdp_port} занят другим процессом
                  </span>
                {:else}
                  <span
                    class="px-2.5 py-1 rounded-md font-mono font-semibold tabular"
                    style="background: var(--amber-soft); border: 1px solid var(--amber-bd); color: var(--amber);"
                  >
                    ○ Ожидание Steam на свободном порту 127.0.0.1:{steamClient.cdp_port}
                  </span>
                {/if}
              {/if}
            </div>

            {#if steamClient.enabled && !steamClient.runtime?.cdp_reachable}
              <div
                class="text-xs px-3 py-2.5 rounded-lg flex flex-wrap items-center justify-between gap-3"
                style="background: var(--surface-2); border: 1px solid var(--border); color: var(--muted);"
              >
                <div class="max-w-2xl leading-relaxed">
                  {#if steamClient.runtime?.last_error}
                    <div style="color: var(--fg)" class="font-medium">{steamClient.runtime.last_error}</div>
                  {/if}
                  <div>
                    Дефолтный порт Steam (<code>8080</code>) почти всегда занят другими программами, поэтому SDH выделяет чистый свободный порт <strong class="font-mono tabular" style="color: var(--fg)">{steamClient.cdp_port}</strong> и прописывает <code>-devtools-port {steamClient.cdp_port}</code> в ярлык Steam. Нажмите кнопку справа для мягкого перезапуска Steam на этом порту.
                  </div>
                </div>
                <button
                  type="button"
                  class="ed-btn ed-btn-primary text-xs shrink-0"
                  disabled={steamRestartBusy || steamBusy}
                  onclick={restartSteamWithBridge}
                >
                  {steamRestartBusy
                    ? '⏳ Перезапускаем Steam…'
                    : `⚡ Перезапустить Steam на порту ${steamClient.cdp_port}`}
                </button>
              </div>
            {/if}

            {#if steamClient.enabled && steamClient.runtime?.last_injected_app}
              <div class="text-xs" style="color: var(--muted)">
                Последняя открытая карточка в клиенте Steam:
                <strong style="color: var(--fg)">{steamClient.runtime.last_injected_app}</strong>
              </div>
            {/if}

            <div class="flex flex-wrap items-center justify-between gap-3 pt-1">
              <label class="inline-flex items-center gap-2 text-xs cursor-pointer">
                <input
                  type="checkbox"
                  checked={steamClient.auto_search_fast}
                  disabled={steamBusy}
                  onchange={async (e) => {
                    const el = e.currentTarget;
                    const next = el.checked;
                    const ok = await updateSteamClientIntegration(
                      { auto_search_fast: next },
                      next
                        ? 'Автопоиск в клиенте Steam включён'
                        : 'Автопоиск в клиенте Steam выключен'
                    );
                    if (!ok) el.checked = Boolean(steamClient.auto_search_fast);
                  }}
                />
                <span>Автоматически запускать быстрый поиск (без ИИ), если игры ещё нет в кэше</span>
              </label>

              <div class="flex flex-wrap items-center gap-2">
                <label class="inline-flex items-center gap-1.5 text-xs" style="color: var(--muted)">
                  <span>Порт CEF:</span>
                  <input
                    type="number"
                    min="1024"
                    max="65535"
                    class="ed-input font-mono text-xs w-24 py-1 px-2 tabular"
                    bind:value={steamPortDraft}
                    onchange={() => {
                      const p = Number(steamPortDraft);
                      if (Number.isInteger(p) && p >= 1024 && p <= 65535 && p !== steamClient.cdp_port) {
                        updateSteamClientIntegration({ cdp_port: p }, `Порт CEF обновлён: ${p}`);
                      } else {
                        steamPortDraft = steamClient.cdp_port || 28765;
                      }
                    }}
                  />
                </label>

                <button
                  type="button"
                  class="ed-btn text-xs"
                  disabled={steamBusy}
                  title="Автоматически подобрать гарантированно свободный локальный порт"
                  onclick={() =>
                    updateSteamClientIntegration(
                      {
                        pick_free_port: true,
                        configure_cef_flag: steamClient.cef_flag?.cef_flag_present ? true : undefined,
                      },
                      'Подобран свободный порт для Steam CEF'
                    )}
                >
                  Автовыбор порта
                </button>

                <button
                  type="button"
                  class="ed-btn text-xs"
                  disabled={steamBusy}
                  onclick={() => loadSteamClientSettings()}
                >
                  ↻ Статус
                </button>

                {#if steamClient.cef_flag?.steam_detected && (!steamClient.cef_flag?.cef_flag_present || !steamClient.cef_flag?.launcher_configured)}
                  <button
                    type="button"
                    class="ed-btn ed-btn-soft text-xs"
                    disabled={steamBusy}
                    onclick={() =>
                      updateSteamClientIntegration(
                        { configure_cef_flag: true },
                        `Флаг CEF и ярлык Steam (порт ${steamClient.cdp_port}) настроены`
                      )}
                  >
                    Настроить ярлык и флаг Steam
                  </button>
                {:else if steamClient.cef_flag?.cef_flag_present || steamClient.cef_flag?.launcher_configured}
                  <button
                    type="button"
                    class="ed-btn ed-btn-rose text-xs"
                    disabled={steamBusy}
                    title="Выключает интеграцию, удаляет .cef-enable-remote-debugging и очищает локальный ярлык steam.desktop"
                    onclick={() =>
                      updateSteamClientIntegration(
                        { enabled: false, configure_cef_flag: false },
                        'Интеграция выключена, флаг CEF и переопределение ярлыка Steam удалены'
                      )}
                  >
                    Удалить из Steam
                  </button>
                {/if}
              </div>
            </div>
          </section>

          <section class="xl:col-span-12 ed-card p-4 sm:p-5 flex flex-col sm:flex-row sm:items-center justify-between gap-4">
            <div>
              <div class="ed-kicker">ПЕРЕНОС И РЕЗЕРВНАЯ КОПИЯ</div>
              <h2 class="text-base font-bold mt-0.5">Экспорт и импорт настроек</h2>
              <p class="text-xs mt-0.5" style="color: var(--muted)">
                Сохраняет параметры ИИ, все площадки (включая кастомные) и аккаунты Steam в JSON.
                Вариант «без ключей» безопасен для передачи другим, «с ключами» — для быстрого переноса на другой ПК.
              </p>
            </div>
            <div class="flex flex-wrap items-center gap-2 shrink-0">
              <button
                type="button"
                class="ed-btn ed-btn-soft text-xs"
                disabled={exportingConfig}
                onclick={() => exportConfigFile(false)}
              >
                ↓ Экспорт без ключей
              </button>
              <button
                type="button"
                class="ed-btn text-xs"
                style="border-color: var(--amber-bd); color: var(--amber)"
                disabled={exportingConfig}
                onclick={() => exportConfigFile(true)}
              >
                🔑 Экспорт с ключами
              </button>
              <input
                bind:this={configFileInput}
                type="file"
                accept=".json,application/json"
                class="hidden"
                onchange={handleImportConfigFile}
              />
              <button
                type="button"
                class="ed-btn text-xs"
                disabled={importingConfig}
                onclick={() => configFileInput?.click()}
              >
                {importingConfig ? '⏳ Импорт...' : '↑ Импорт из JSON'}
              </button>
            </div>
          </section>
        </div>
      {/if}
    </div>
  </main>

  <!-- Modals -->
  <CommandPalette
    open={cmdOpen}
    {accounts}
    activeAccountId={activeAccount?.id ?? null}
    {theme}
    onClose={() => (cmdOpen = false)}
    onNavigate={(v) => navigateTo(v)}
    onSelectAccount={(id) => {
      activeAccountId = id;
      showToast('Активный аккаунт переключён');
    }}
    onToggleTheme={() => setTheme(theme === 'dark' ? 'light' : 'dark')}
    onQuickSearch={(q) => runSearch(q)}
    onOpenNewStore={() => {
      activeView = 'stores';
      editingStore = null;
      storeModalOpen = true;
    }}
  />

  <StoreModal
    open={storeModalOpen}
    initialStore={editingStore}
    onClose={() => (storeModalOpen = false)}
    onSaved={async () => {
      try {
        stores = await api('/api/stores');
        showToast('Площадка сохранена');
      } catch (err) {
        showToast(`Площадка сохранена, но список не обновился: ${err.message}`, 'err');
      }
    }}
    onDeleted={(deleted) => {
      stores = stores.filter((s) => s.id !== deleted.id);
      showToast(`Площадка «${deleted.name}» удалена`);
    }}
  />
</div>
