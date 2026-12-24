// Perceptual HSL <-> HEX helpers & curated eye-friendly palettes (/pet-html-ui)

export const DEFAULT_PALETTES = {
  dark: {
    bg: '#0c1117',
    accent: '#38b2d0',
    ok: '#45b899',
    bad: '#dc6d7e',
  },
  light: {
    bg: '#f2f5f8',
    accent: '#0b7aa0',
    ok: '#0f765c',
    bad: '#b32646',
  },
};

export const HARMONY_PRESETS = {
  dark: [
    { id: 'slate_cyan', label: 'Сланец', fullLabel: 'Сланцевый циан (по умолчанию)', colors: { bg: '#0c1117', accent: '#38b2d0', ok: '#45b899', bad: '#dc6d7e' } },
    { id: 'warm_obsidian', label: 'Обсидиан', fullLabel: 'Тёплый обсидиан и янтарь', colors: { bg: '#100e0d', accent: '#d9913b', ok: '#4caf88', bad: '#d97268' } },
    { id: 'nordic_sage', label: 'Шалфей', fullLabel: 'Северный шалфей', colors: { bg: '#0d1312', accent: '#52b79a', ok: '#68c28a', bad: '#d47482' } },
    { id: 'graphite_indigo', label: 'Индиго', fullLabel: 'Графит и индиго', colors: { bg: '#0e1018', accent: '#758bfd', ok: '#48b89f', bad: '#df7288' } },
  ],
  light: [
    { id: 'paper_cyan', label: 'Бумага', fullLabel: 'Холодная бумага (по умолчанию)', colors: { bg: '#f2f5f8', accent: '#0b7aa0', ok: '#0f765c', bad: '#b32646' } },
    { id: 'warm_ivory', label: 'Пергамент', fullLabel: 'Тёплый пергамент', colors: { bg: '#f5f1ea', accent: '#b45b18', ok: '#167458', bad: '#b13838' } },
    { id: 'mist_sage', label: 'Шалфей', fullLabel: 'Утренний шалфей', colors: { bg: '#eff4f2', accent: '#177965', ok: '#147a54', bad: '#ae314d' } },
    { id: 'soft_indigo', label: 'Индиго', fullLabel: 'Светлый индиго', colors: { bg: '#f1f2f8', accent: '#4554b8', ok: '#0f7662', bad: '#b52f55' } },
  ],
};

// Curated muted, low-glare swatches per slot
export const CURATED_SWATCHES = {
  dark: {
    bg: [
      '#0c1117', '#0e141f', '#101218', '#121316', '#100e0d', '#131010',
      '#0c1311', '#0e1516', '#111019', '#141218', '#12151c', '#15181e',
    ],
    accent: [
      '#38b2d0', '#4a9fd8', '#5b8def', '#758bfd', '#967adc', '#c774a8',
      '#3caea3', '#52b79a', '#6eb578', '#c89d4c', '#d9913b', '#d27958',
    ],
    ok: [
      '#45b899', '#3caea3', '#52b788', '#68b86c', '#7db356', '#4aa3b8',
      '#58b09c', '#63c29f', '#48a880', '#70b882', '#3d9e8c', '#5ca8d0',
    ],
    bad: [
      '#dc6d7e', '#e07a7a', '#d97268', '#d46a84', '#cf6e6e', '#d6785e',
      '#e28290', '#cc6373', '#d87e88', '#c96b63', '#df7288', '#cd6a78',
    ],
  },
  light: {
    bg: [
      '#f2f5f8', '#edf2f7', '#f1f2f8', '#f4f4f6', '#f5f1ea', '#f7f3ee',
      '#eff4f2', '#ecf3f4', '#f3f0f6', '#f6f1f3', '#eef2f5', '#e9eff5',
    ],
    accent: [
      '#0b7aa0', '#1d6fa5', '#2f5fb8', '#4554b8', '#6b4ca8', '#9c3d72',
      '#0e7c7b', '#177965', '#2e7d47', '#9a6512', '#b45b18', '#a84832',
    ],
    ok: [
      '#0f765c', '#0e7c7b', '#167a4e', '#26783a', '#146c54', '#0b7285',
      '#1a7f64', '#1f7a58', '#2b7a4b', '#11695c', '#187570', '#1c6d8c',
    ],
    bad: [
      '#b32646', '#b13838', '#a83232', '#ae314d', '#b52f55', '#a63a30',
      '#9e2b42', '#b83f4f', '#9c3248', '#b04238', '#9f2a3e', '#ad2d4a',
    ],
  },
};

export function hexToRgb(hex) {
  const clean = (hex || '').replace('#', '').trim();
  const full = clean.length === 3
    ? clean.split('').map((c) => c + c).join('')
    : clean.padEnd(6, '0').slice(0, 6);
  const num = parseInt(full, 16);
  if (Number.isNaN(num)) return { r: 12, g: 17, b: 23 };
  return { r: (num >> 16) & 255, g: (num >> 8) & 255, b: num & 255 };
}

export function rgbToHex(r, g, b) {
  const cl = (v) => Math.max(0, Math.min(255, Math.round(v)));
  return `#${[cl(r), cl(g), cl(b)].map((v) => v.toString(16).padStart(2, '0')).join('')}`;
}

export function rgbToHsl(r, g, b) {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  let h = 0;
  let s = 0;
  const l = (max + min) / 2;
  if (max !== min) {
    const d = max - min;
    s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
    switch (max) {
      case rn:
        h = (gn - bn) / d + (gn < bn ? 6 : 0);
        break;
      case gn:
        h = (bn - rn) / d + 2;
        break;
      default:
        h = (rn - gn) / d + 4;
    }
    h /= 6;
  }
  return { h: h * 360, s: s * 100, l: l * 100 };
}

export function hslToRgb(h, s, l) {
  const hn = (((h % 360) + 360) % 360) / 360;
  const sn = Math.max(0, Math.min(100, s)) / 100;
  const ln = Math.max(0, Math.min(100, l)) / 100;
  if (sn === 0) {
    const v = ln * 255;
    return { r: v, g: v, b: v };
  }
  const hue2rgb = (p, q, t) => {
    let tt = t;
    if (tt < 0) tt += 1;
    if (tt > 1) tt -= 1;
    if (tt < 1 / 6) return p + (q - p) * 6 * tt;
    if (tt < 1 / 2) return q;
    if (tt < 2 / 3) return p + (q - p) * (2 / 3 - tt) * 6;
    return p;
  };
  const q = ln < 0.5 ? ln * (1 + sn) : ln + sn - ln * sn;
  const p = 2 * ln - q;
  return {
    r: hue2rgb(p, q, hn + 1 / 3) * 255,
    g: hue2rgb(p, q, hn) * 255,
    b: hue2rgb(p, q, hn - 1 / 3) * 255,
  };
}

export function shiftLightness(hex, deltaL, maxSat = null) {
  const { r, g, b } = hexToRgb(hex);
  const hsl = rgbToHsl(r, g, b);
  const s = maxSat !== null ? Math.min(hsl.s, maxSat) : hsl.s;
  const l = Math.max(2, Math.min(99, hsl.l + deltaL));
  const rgb = hslToRgb(hsl.h, s, l);
  return rgbToHex(rgb.r, rgb.g, rgb.b);
}

export function softenColor(hex, theme = 'dark', slot = 'accent') {
  const { r, g, b } = hexToRgb(hex);
  const hsl = rgbToHsl(r, g, b);
  if (slot === 'bg') {
    const targetL = theme === 'dark' ? Math.max(5, Math.min(13, hsl.l)) : Math.max(91, Math.min(97, hsl.l));
    const targetS = Math.min(hsl.s, theme === 'dark' ? 32 : 26);
    const out = hslToRgb(hsl.h, targetS, targetL);
    return rgbToHex(out.r, out.g, out.b);
  }
  const targetS = Math.min(hsl.s, theme === 'dark' ? 66 : 74);
  const targetL = theme === 'dark' ? Math.max(46, Math.min(64, hsl.l)) : Math.max(28, Math.min(44, hsl.l));
  const out = hslToRgb(hsl.h, targetS, targetL);
  return rgbToHex(out.r, out.g, out.b);
}

function rgbaStr(hex, alpha) {
  const { r, g, b } = hexToRgb(hex);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

function relativeLuminance(hex) {
  const { r, g, b } = hexToRgb(hex);
  const lin = [r, g, b].map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
}

export function loadSavedPalette(theme = 'dark') {
  const fallback = { ...DEFAULT_PALETTES[theme] };
  try {
    const raw = localStorage.getItem(`sdh_palette_${theme}`);
    if (!raw) return fallback;
    const parsed = JSON.parse(raw);
    return {
      bg: /^#[0-9a-f]{6}$/i.test(parsed?.bg || '') ? parsed.bg : fallback.bg,
      accent: /^#[0-9a-f]{6}$/i.test(parsed?.accent || '') ? parsed.accent : fallback.accent,
      ok: /^#[0-9a-f]{6}$/i.test(parsed?.ok || '') ? parsed.ok : fallback.ok,
      // Backward compatibility: older saved palettes had 'amber' instead of 'bad'
      bad: /^#[0-9a-f]{6}$/i.test(parsed?.bad || '') ? parsed.bad : fallback.bad,
    };
  } catch {
    return fallback;
  }
}

export function applyPaletteToDocument(palette, theme = 'dark') {
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  const p = { ...DEFAULT_PALETTES[theme], ...(palette || {}) };

  if (theme === 'dark') {
    root.style.setProperty('--bg', p.bg);
    root.style.setProperty('--bg-rail', shiftLightness(p.bg, 2.0));
    root.style.setProperty('--surface', shiftLightness(p.bg, 4.8));
    root.style.setProperty('--surface-2', shiftLightness(p.bg, 8.2));
    root.style.setProperty('--surface-3', shiftLightness(p.bg, 12.5));
  } else {
    root.style.setProperty('--bg', p.bg);
    root.style.setProperty('--bg-rail', shiftLightness(p.bg, -3.2));
    root.style.setProperty('--surface', '#ffffff');
    root.style.setProperty('--surface-2', shiftLightness(p.bg, -1.8));
    root.style.setProperty('--surface-3', shiftLightness(p.bg, -6.2));
  }

  const accLum = relativeLuminance(p.accent);
  const accInk = accLum > 0.23 ? '#06141c' : '#ffffff';
  const accText = theme === 'dark' ? shiftLightness(p.accent, 9, 72) : shiftLightness(p.accent, -5, 80);
  const accHover = theme === 'dark' ? shiftLightness(p.accent, -6) : shiftLightness(p.accent, -7);

  root.style.setProperty('--accent', p.accent);
  root.style.setProperty('--accent-text', accText);
  root.style.setProperty('--accent-hover', accHover);
  root.style.setProperty('--accent-ink', accInk);
  root.style.setProperty('--accent-soft', rgbaStr(p.accent, theme === 'dark' ? 0.14 : 0.11));
  root.style.setProperty('--accent-bd', rgbaStr(p.accent, theme === 'dark' ? 0.36 : 0.30));

  root.style.setProperty('--ok', p.ok);
  root.style.setProperty('--ok-soft', rgbaStr(p.ok, theme === 'dark' ? 0.14 : 0.10));
  root.style.setProperty('--ok-bd', rgbaStr(p.ok, theme === 'dark' ? 0.34 : 0.28));

  root.style.setProperty('--rose', p.bad);
  root.style.setProperty('--rose-soft', rgbaStr(p.bad, theme === 'dark' ? 0.14 : 0.10));
  root.style.setProperty('--rose-bd', rgbaStr(p.bad, theme === 'dark' ? 0.34 : 0.28));
}
