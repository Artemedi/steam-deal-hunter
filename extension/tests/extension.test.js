import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import shared from '../shared.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const extDir = path.resolve(__dirname, '..');

test('parseSteamAppId extracts numeric app ids and rejects invalid urls', () => {
  assert.equal(shared.parseSteamAppId('https://store.steampowered.com/app/1091500/Cyberpunk_2077/'), 1091500);
  assert.equal(shared.parseSteamAppId('https://store.steampowered.com/app/105600?l=russian'), 105600);
  assert.equal(shared.parseSteamAppId('https://store.steampowered.com/bundle/1234/'), null);
  assert.equal(shared.parseSteamAppId('javascript:alert(1)'), null);
});

test('cleanSteamTitle strips Steam suffixes and discount prefixes', () => {
  assert.equal(shared.cleanSteamTitle('Save 25% on Rune Dice on Steam'), 'Rune Dice');
  assert.equal(shared.cleanSteamTitle('Сэкономьте 50% при покупке Terraria в Steam'), 'Terraria');
  assert.equal(shared.cleanSteamTitle('  Cyberpunk 2077  '), 'Cyberpunk 2077');
});

test('safeHttpUrl blocks javascript/data/file URLs and allows http(s)', () => {
  assert.equal(shared.safeHttpUrl('https://plati.market/itm/123'), 'https://plati.market/itm/123');
  assert.equal(shared.safeHttpUrl('http://127.0.0.1:8765/?q=Terraria'), 'http://127.0.0.1:8765/?q=Terraria');
  assert.equal(shared.safeHttpUrl('javascript:alert(1)'), null);
  assert.equal(shared.safeHttpUrl('data:text/html,<h1>x</h1>'), null);
  assert.equal(shared.safeHttpUrl('file:///etc/passwd'), null);
  assert.equal(shared.safeHttpUrl(null), null);
});

test('clampPort validates TCP port bounds', () => {
  assert.equal(shared.clampPort(8765), 8765);
  assert.equal(shared.clampPort('8768'), 8768);
  assert.equal(shared.clampPort(80), 8765);
  assert.equal(shared.clampPort(99999), 8765);
  assert.equal(shared.clampPort('abc'), 8765);
});

test('classifyOfferPrice distinguishes cheaper, pricier, equal, official Steam, and no-baseline offers', () => {
  const cheaper = shared.classifyOfferPrice(
    { source: 'plati', price_rub: 800, vs_steam_rub: -200, vs_steam_pct: -20 },
    { price_rub: 1000 }
  );
  assert.equal(cheaper.tone, 'cheaper');
  assert.equal(cheaper.label, '−20% к Steam');
  assert.equal(cheaper.shortLabel, '−20%');

  const pricier = shared.classifyOfferPrice(
    { source: 'plati', price_rub: 1250, vs_steam_rub: 250, vs_steam_pct: 25 },
    { price_rub: 1000 }
  );
  assert.equal(pricier.tone, 'pricier');
  assert.equal(pricier.label, '+25% к Steam');
  assert.equal(pricier.shortLabel, '+25%');

  const same = shared.classifyOfferPrice(
    { source: 'gabestore', price_rub: 1000.4, vs_steam_rub: 0.4, vs_steam_pct: 0.04 },
    { price_rub: 1000 }
  );
  assert.equal(same.tone, 'same');
  assert.equal(same.label, '= цене Steam');
  assert.equal(same.shortLabel, '= Steam');

  const official = shared.classifyOfferPrice(
    { source: 'steam_official', price_rub: 1000, vs_steam_rub: 0, vs_steam_pct: 0 },
    { price_rub: 1000 }
  );
  assert.equal(official.tone, 'steam');
  assert.equal(official.label, 'Офиц. Steam');

  const noBaseline = shared.classifyOfferPrice(
    { source: 'plati', price_rub: 1990, vs_steam_rub: null, vs_steam_pct: null },
    { price_rub: null }
  );
  assert.equal(noBaseline.tone, 'neutral');
  assert.equal(noBaseline.label, '');

  const fallbackPricier = shared.classifyOfferPrice(
    { source: 'plati', price_rub: 1150 },
    { price_rub: 1000 }
  );
  assert.equal(fallbackPricier.tone, 'pricier');
  assert.equal(fallbackPricier.label, '+15% к Steam');
});

test('Chromium and Firefox MV3 manifests have minimal least-privilege permissions', () => {
  for (const file of ['manifest.json', 'manifest.firefox.json']) {
    const raw = fs.readFileSync(path.join(extDir, file), 'utf8');
    const m = JSON.parse(raw);
    assert.equal(m.manifest_version, 3, file);
    assert.deepEqual(m.permissions, ['storage'], `${file} must only request storage permission`);
    assert.deepEqual(
      m.host_permissions,
      ['http://127.0.0.1/*', 'http://localhost/*'],
      `${file} must only request loopback host_permissions`
    );
    assert.deepEqual(
      m.content_scripts[0].matches,
      ['https://store.steampowered.com/app/*'],
      `${file} must scope content script strictly to Steam app pages`
    );
  }
});

test('content.js parses cleanly and boots idempotently in Steam Client isolated world mode', () => {
  const sharedSrc = fs.readFileSync(path.join(extDir, 'shared.js'), 'utf8');
  const contentSrc = fs.readFileSync(path.join(extDir, 'content.js'), 'utf8');

  const sentMessages = [];
  const sandbox = {
    __SDH_IS_STEAM_CLIENT__: true,
    browser: {
      runtime: {
        sendMessage: async (msg) => {
          sentMessages.push(msg);
          return { ok: true, cached: false, in_wishlist: false, summary: null };
        },
      },
    },
    window: {
      location: {
        hostname: 'store.steampowered.com',
        href: 'https://store.steampowered.com/app/1091500/Cyberpunk_2077/',
      },
      addEventListener: () => {},
    },
    document: {
      readyState: 'complete',
      title: 'Save 50% on Cyberpunk 2077 on Steam',
      getElementById: () => null,
      querySelector: () => null,
      documentElement: {},
      addEventListener: () => {},
    },
    setTimeout,
    clearTimeout,
  };
  sandbox.globalThis = sandbox;

  const ctx = vm.createContext(sandbox);
  vm.runInContext(sharedSrc, ctx);
  vm.runInContext(contentSrc, ctx);

  assert.equal(typeof sandbox.SDHShared?.parseSteamAppId, 'function');
  assert.equal(typeof sandbox.__sdh_on_navigate, 'function');
  assert.equal(sandbox.__SDH_CONTENT_BOOTED__, true);
  assert.equal(sentMessages.length, 0, 'Should not send lookup until purchase anchor exists');
});
