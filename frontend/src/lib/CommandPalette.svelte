<script>
  import { QUICK_GAMES } from './api.js';

  let {
    open = false,
    accounts = [],
    activeAccountId = null,
    theme = 'dark',
    onClose = () => {},
    onNavigate = () => {},
    onSelectAccount = () => {},
    onToggleTheme = () => {},
    onQuickSearch = () => {},
    onOpenNewStore = () => {},
  } = $props();

  let filterText = $state('');
  let selectedIdx = $state(0);
  let inputEl = $state(null);

  $effect(() => {
    if (open) {
      filterText = '';
      selectedIdx = 0;
      queueMicrotask(() => inputEl?.focus());
    }
  });

  let commands = $derived.by(() => {
    const list = [
      { id: 'nav_search', group: 'Навигация', label: 'Перейти: Поиск цен и сравнение регионов', hint: 'Клавиша 1', run: () => onNavigate('search') },
      { id: 'nav_wishlist', group: 'Навигация', label: 'Перейти: Вишлист и история проверок', hint: 'Клавиша 2', run: () => onNavigate('wishlist') },
      { id: 'nav_accounts', group: 'Навигация', label: 'Перейти: Аккаунты Steam и библиотеки', hint: 'Клавиша 3', run: () => onNavigate('accounts') },
      { id: 'nav_stores', group: 'Навигация', label: 'Перейти: Торговые площадки и парсеры', hint: 'Клавиша 4', run: () => onNavigate('stores') },
      { id: 'nav_settings', group: 'Навигация', label: 'Перейти: ИИ-провайдер и Steam API', hint: 'Клавиша 5', run: () => onNavigate('settings') },
      { id: 'act_store', group: 'Действия', label: '+ Добавить площадку (автопарсинг через ИИ)', hint: 'Конструктор', run: () => onOpenNewStore() },
      {
        id: 'act_theme',
        group: 'Действия',
        label: theme === 'dark' ? '☀ Переключить на светлую тему' : '☾ Переключить на тёмную тему',
        hint: 'Тема',
        run: () => onToggleTheme(),
      },
    ];

    for (const acc of accounts) {
      list.push({
        id: `acc_${acc.id}`,
        group: 'Активный аккаунт',
        label: `Выбрать аккаунт: ${acc.name} (${acc.region} · ${acc.currency})`,
        hint: acc.id === activeAccountId ? 'Активен' : 'Переключить',
        run: () => onSelectAccount(acc.id),
      });
    }

    for (const g of QUICK_GAMES) {
      list.push({
        id: `game_${g}`,
        group: 'Быстрый поиск',
        label: `Найти скидки: ${g}`,
        hint: 'Поиск',
        run: () => onQuickSearch(g),
      });
    }

    const q = filterText.trim().toLowerCase();
    if (!q) {
      return [
        ...list.filter((c) => !c.id.startsWith('game_')),
        ...list.filter((c) => c.id.startsWith('game_')).slice(0, 3),
      ];
    }

    const filtered = list.filter(
      (c) => c.label.toLowerCase().includes(q) || c.group.toLowerCase().includes(q)
    );
    filtered.unshift({
      id: `custom_search_${q}`,
      group: 'Живой поиск',
      label: `Искать «${filterText.trim()}» по всем площадкам`,
      hint: 'Enter',
      run: () => onQuickSearch(filterText.trim()),
    });
    return filtered;
  });

  function handleKeydown(e) {
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      selectedIdx = commands.length ? (selectedIdx + 1) % commands.length : 0;
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      selectedIdx = commands.length ? (selectedIdx - 1 + commands.length) % commands.length : 0;
    } else if (e.key === 'Enter' && commands[selectedIdx]) {
      e.preventDefault();
      const cmd = commands[selectedIdx];
      onClose();
      cmd.run();
    }
  }
</script>

<svelte:window onkeydown={(e) => { if (open && e.key === 'Escape') { e.preventDefault(); onClose(); } }} />

{#if open}
  <!-- svelte-ignore a11y_no_static_element_interactions, a11y_click_events_have_key_events -->
  <div
    class="fixed inset-0 z-50 flex items-start justify-center pt-16 px-4"
    style="background: rgba(6, 10, 15, 0.72); backdrop-filter: blur(6px)"
    onclick={(e) => e.target === e.currentTarget && onClose()}
    onkeydown={handleKeydown}
  >
    <div
      class="ed-card w-full max-w-xl overflow-hidden shadow-2xl"
      style="border-color: var(--accent-bd); background: var(--surface)"
      role="dialog"
      aria-modal="true"
      aria-label="Командная палитра"
    >
      <div class="p-3 flex items-center gap-2.5" style="border-bottom: 1px solid var(--border)">
        <span class="font-mono text-xs font-bold px-2 py-1 rounded" style="background: var(--accent-soft); color: var(--accent-text)">
          ⌘K
        </span>
        <input
          bind:this={inputEl}
          bind:value={filterText}
          oninput={() => (selectedIdx = 0)}
          type="text"
          placeholder="Команда, аккаунт или название игры для мгновенного поиска..."
          class="w-full bg-transparent text-sm outline-none"
          style="color: var(--fg)"
        />
        <button class="ed-btn !py-1 !px-2 text-xs" onclick={onClose}>Esc</button>
      </div>

      <div class="max-h-80 overflow-y-auto p-2 flex flex-col gap-1">
        {#each commands as cmd, i (cmd.id)}
          <button
            type="button"
            class="w-full text-left px-3 py-2 rounded-lg flex items-center justify-between gap-3 text-xs transition-colors cursor-pointer"
            style="background: {i === selectedIdx ? 'var(--surface-2)' : 'transparent'}; border: 1px solid {i === selectedIdx ? 'var(--accent-bd)' : 'transparent'}"
            onmouseenter={() => (selectedIdx = i)}
            onclick={() => {
              onClose();
              cmd.run();
            }}
          >
            <div class="flex flex-col gap-0.5 min-w-0">
              <span class="text-[10px] uppercase tracking-wider font-semibold" style="color: var(--muted)">
                {cmd.group}
              </span>
              <span class="font-medium text-[13px] truncate" style="color: var(--fg)">{cmd.label}</span>
            </div>
            <span class="font-mono text-[11px] px-2 py-0.5 rounded shrink-0" style="background: var(--surface-3); color: var(--accent-text)">
              {cmd.hint}
            </span>
          </button>
        {/each}
      </div>

      <div
        class="px-3 py-2 text-[11px] flex items-center justify-between"
        style="border-top: 1px solid var(--border); color: var(--muted); background: var(--bg-rail)"
      >
        <span>↑↓ выбор · Enter выполнить · Esc закрыть</span>
        <span class="font-mono">Ctrl+K</span>
      </div>
    </div>
  </div>
{/if}
