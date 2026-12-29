'use strict';

const ext = globalThis.browser ?? globalThis.chrome;
const shared = globalThis.SDHShared;

const tokenInput = document.getElementById('token-input');
const portInput = document.getElementById('port-input');
const autoSearchInput = document.getElementById('auto-search');
const hideOfflineInput = document.getElementById('hide-offline');
const saveBtn = document.getElementById('save-btn');
const scanBtn = document.getElementById('scan-btn');
const openSdhLink = document.getElementById('open-sdh');
const statusPill = document.getElementById('status-pill');
const msgBox = document.getElementById('msg-box');

function setStatus(kind, text) {
  statusPill.className = `pill pill-${kind}`;
  statusPill.textContent = text;
}

function setMsg(kind, text) {
  if (!text) {
    msgBox.hidden = true;
    msgBox.textContent = '';
    return;
  }
  msgBox.hidden = false;
  msgBox.className = `msg ${kind}`;
  msgBox.textContent = text;
}

function updateOpenLink(port) {
  const p = shared.clampPort(port);
  openSdhLink.href = `http://127.0.0.1:${p}`;
}

async function pingCurrent(port, token) {
  setStatus('muted', 'Проверка…');
  let res = null;
  try {
    res = await ext.runtime.sendMessage({
      type: 'SDH_PING',
      port: shared.clampPort(port),
      token: String(token || '').trim(),
    });
  } catch (err) {
    setStatus('err', 'Ошибка');
    setMsg('err', (err && err.message) || 'Не удалось связаться с фоновым сервисом расширения.');
    return;
  }
  if (res && res.ok) {
    const ver = res.data?.version ? `v${res.data.version}` : 'OK';
    const acc = res.data?.active_account
      ? `${res.data.active_account.name} (${res.data.active_account.region})`
      : '';
    setStatus('ok', `Подключено ${ver}`);
    setMsg('ok', acc ? `Активный аккаунт: ${acc}` : 'Связь с локальным SDH установлена.');
  } else {
    setStatus('err', res?.code === 'NO_TOKEN' ? 'Нужен токен' : 'Нет связи');
    setMsg('err', res?.error || 'Не удалось подключиться к локальному SDH.');
  }
}

async function init() {
  const cfg = await ext.storage.local.get({
    port: 8765,
    token: '',
    autoSearchFast: false,
    hideWhenOffline: false,
  });
  const port = shared.clampPort(cfg.port);
  portInput.value = String(port);
  tokenInput.value = String(cfg.token || '');
  autoSearchInput.checked = Boolean(cfg.autoSearchFast);
  hideOfflineInput.checked = Boolean(cfg.hideWhenOffline);
  updateOpenLink(port);
  await pingCurrent(port, cfg.token);
}

saveBtn.addEventListener('click', async () => {
  const port = shared.clampPort(portInput.value);
  const token = tokenInput.value.trim();
  portInput.value = String(port);
  updateOpenLink(port);
  await ext.storage.local.set({
    port,
    token,
    autoSearchFast: autoSearchInput.checked,
    hideWhenOffline: hideOfflineInput.checked,
  });
  await pingCurrent(port, token);
});

scanBtn.addEventListener('click', async () => {
  scanBtn.disabled = true;
  setMsg('', '');
  setStatus('muted', 'Поиск порта…');
  try {
    const res = await ext.runtime.sendMessage({
      type: 'SDH_SCAN_PORT',
      token: tokenInput.value.trim(),
    });
    if (res && res.ok && res.foundPort) {
      portInput.value = String(res.foundPort);
      updateOpenLink(res.foundPort);
      await ext.storage.local.set({ port: res.foundPort });
      if (res.ping?.ok) {
        setStatus('ok', `Порт ${res.foundPort}`);
        setMsg('ok', `Найден локальный SDH на порту ${res.foundPort}.`);
      } else {
        setStatus('err', `Порт ${res.foundPort}`);
        setMsg('err', `SDH найден на порту ${res.foundPort}: ${res.ping?.error || 'проверьте токен'}`);
      }
    } else {
      setStatus('err', 'Не найден');
      setMsg('err', res?.error || 'Локальный SDH не найден на портах 8765–8770.');
    }
  } catch (err) {
    setStatus('err', 'Ошибка');
    setMsg('err', (err && err.message) || 'Ошибка поиска локального SDH.');
  } finally {
    scanBtn.disabled = false;
  }
});

init();
