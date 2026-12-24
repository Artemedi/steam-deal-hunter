<script>
  import {
    CURATED_SWATCHES,
    DEFAULT_PALETTES,
    HARMONY_PRESETS,
    softenColor,
  } from './palette.js';

  let {
    theme = 'dark',
    palette = { ...DEFAULT_PALETTES.dark },
    onChange = () => {},
    onReset = () => {},
  } = $props();

  let activeSlot = $state(null); // null | 'bg' | 'accent' | 'ok' | 'bad'

  const SLOTS = [
    { id: 'bg', label: 'Фон', desc: 'Базовый тон окна и карточек' },
    { id: 'accent', label: 'Акцент', desc: 'Кнопки, База Steam и Deluxe' },
    { id: 'ok', label: 'Выгода', desc: 'Выгодные цены и свой регион (+)' },
    { id: 'bad', label: 'Минус', desc: 'Переплата и чужой регион (−)' },
  ];

  let swatchesForSlot = $derived(
    activeSlot ? CURATED_SWATCHES[theme]?.[activeSlot] || [] : []
  );

  let presetsForTheme = $derived(HARMONY_PRESETS[theme] || []);

  let isModified = $derived.by(() => {
    const def = DEFAULT_PALETTES[theme] || DEFAULT_PALETTES.dark;
    return (
      palette.bg?.toLowerCase() !== def.bg.toLowerCase() ||
      palette.accent?.toLowerCase() !== def.accent.toLowerCase() ||
      palette.ok?.toLowerCase() !== def.ok.toLowerCase() ||
      palette.bad?.toLowerCase() !== def.bad.toLowerCase()
    );
  });

  function toggleSlot(slotId) {
    activeSlot = activeSlot === slotId ? null : slotId;
  }

  function pickColor(hex) {
    if (!activeSlot) return;
    onChange({ ...palette, [activeSlot]: hex.toLowerCase() });
  }

  function softenActive() {
    if (!activeSlot) return;
    const soft = softenColor(palette[activeSlot], theme, activeSlot);
    onChange({ ...palette, [activeSlot]: soft });
  }
</script>

<div class="p-2.5 rounded-lg flex flex-col gap-2 text-xs" style="background: var(--surface); border: 1px solid var(--border)">
  <div class="flex items-center justify-between gap-2">
    <span class="text-[11px] font-semibold" style="color: var(--muted)">Палитра интерфейса</span>
    {#if isModified}
      <button
        type="button"
        class="text-[11px] font-mono cursor-pointer hover:underline"
        style="color: var(--accent-text)"
        onclick={() => {
          onReset();
          activeSlot = null;
        }}
        title="Вернуть исходные цвета темы"
      >
        ↺ Сброс
      </button>
    {/if}
  </div>

  <!-- 4 Current Color Squares -->
  <div class="grid grid-cols-4 gap-1">
    {#each SLOTS as slot (slot.id)}
      <button
        type="button"
        class="flex flex-col items-center gap-1 px-0.5 py-1.5 rounded-md cursor-pointer transition-colors"
        style="background: {activeSlot === slot.id ? 'var(--surface-3)' : 'var(--surface-2)'}; border: 1px solid {activeSlot === slot.id ? 'var(--accent-bd)' : 'var(--border)'}"
        onclick={() => toggleSlot(slot.id)}
        title="{slot.label} ({slot.desc}): {palette[slot.id]} — нажмите для выбора оттенка"
      >
        <span
          class="w-5 h-5 rounded-[5px] block shadow-inner"
          style="background: {palette[slot.id]}; border: 1px solid rgba(255,255,255,0.22)"
        ></span>
        <span class="text-[9.5px] font-medium leading-none whitespace-nowrap" style="color: {activeSlot === slot.id ? 'var(--fg)' : 'var(--muted)'}">
          {slot.label}
        </span>
      </button>
    {/each}
  </div>

  <!-- Expandable Curated Swatch Picker for Selected Square -->
  {#if activeSlot}
    <div class="pt-2 flex flex-col gap-2" style="border-top: 1px solid var(--border)">
      <div class="flex items-center justify-between gap-1 text-[11px]">
        <span class="font-semibold">
          {SLOTS.find((s) => s.id === activeSlot)?.label}:
          <code class="font-mono text-[10px]" style="color: var(--muted)">{palette[activeSlot]}</code>
        </span>
        <button
          type="button"
          class="text-[10px] px-1.5 py-0.5 rounded cursor-pointer"
          style="background: var(--surface-2); color: var(--muted)"
          onclick={() => (activeSlot = null)}
        >
          Готово
        </button>
      </div>

      <!-- 6x2 Perceptual Muted Color Grid -->
      <div class="grid grid-cols-6 gap-1.5">
        {#each swatchesForSlot as hex (hex)}
          <button
            type="button"
            class="h-6 rounded-[5px] cursor-pointer transition-transform hover:scale-105 flex items-center justify-center"
            style="background: {hex}; border: 2px solid {palette[activeSlot]?.toLowerCase() === hex.toLowerCase() ? 'var(--fg)' : 'rgba(128,128,128,0.25)'}"
            onclick={() => pickColor(hex)}
            title="Выбрать {hex}"
            aria-label="Оттенок {hex}"
          >
            {#if palette[activeSlot]?.toLowerCase() === hex.toLowerCase()}
              <span class="w-1.5 h-1.5 rounded-full" style="background: {activeSlot === 'bg' && theme === 'dark' ? '#fff' : 'var(--fg)'}"></span>
            {/if}
          </button>
        {/each}
      </div>

      <!-- Fine Custom Color + Perceptual Softener -->
      <div class="flex items-center justify-between gap-1.5 pt-0.5">
        <label class="inline-flex items-center gap-1.5 text-[11px] cursor-pointer" style="color: var(--muted)">
          <input
            type="color"
            class="w-5 h-5 rounded cursor-pointer border-0 p-0 bg-transparent"
            value={palette[activeSlot]}
            oninput={(e) => pickColor(e.currentTarget.value)}
          />
          <span>Свой тон</span>
        </label>

        <button
          type="button"
          class="ed-btn !py-0.5 !px-2 text-[10px]"
          onclick={softenActive}
          title="Приглушить яркость/насыщенность до комфортного для глаз уровня"
        >
          Приглушить
        </button>
      </div>

      <!-- 1-Click Harmonious Combos -->
      <div class="flex flex-col gap-1 pt-1" style="border-top: 1px solid var(--border)">
        <span class="text-[10px] uppercase tracking-wider font-mono" style="color: var(--muted)">
          Готовые сочетания:
        </span>
        <div class="grid grid-cols-2 gap-1">
          {#each presetsForTheme as pr (pr.id)}
            <button
              type="button"
              class="px-2 py-1 rounded text-[10.5px] text-left flex items-center gap-1.5 cursor-pointer"
              style="background: var(--surface-2); border: 1px solid var(--border)"
              title={pr.fullLabel || pr.label}
              onclick={() => onChange({ ...pr.colors })}
            >
              <span class="w-2.5 h-2.5 rounded-full shrink-0" style="background: {pr.colors.accent}"></span>
              <span class="truncate">{pr.label}</span>
            </button>
          {/each}
        </div>
      </div>
    </div>
  {/if}
</div>
