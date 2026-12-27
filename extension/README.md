# Steam Deal Hunter Companion (Browser Extension)

Лёгкое расширение Manifest V3 (Chromium + Firefox) для отображения лучших цен и региональных цен из локального **Steam Deal Hunter** прямо на странице игры в Steam (`https://store.steampowered.com/app/*`).

## Безопасность
- Минимальные права: только `storage` и доступ к `http://127.0.0.1/*` / `http://localhost/*`.
- Контент-скрипт на странице Steam **никогда не видит токен** и не делает запросов на `127.0.0.1` — все запросы идут из изолированного background worker по узкому API `/api/ext/*` с `Authorization: Bearer <token>`.
- Виджет изолирован в **Shadow DOM** и не использует `innerHTML` для данных площадок.

## Установка
1. В локальном **Steam Deal Hunter** откройте раздел **«5. ИИ и Steam API» → «Плагин для браузера»**, включите интеграцию и скопируйте **токен сопряжения**.
2. **Chrome / Edge / Brave / Opera / Vivaldi / Яндекс.Браузер**:
   - Откройте `chrome://extensions` → включите **Режим разработчика** → **Загрузить распакованное расширение** → выберите папку `extension/` (или распакованный `sdh-extension-chromium.zip`).
3. **Firefox**:
   - Используйте `sdh-extension-firefox.zip` (в котором `manifest.firefox.json` переименован в `manifest.json`) через `about:debugging#/runtime/this-firefox` → **Загрузить временное дополнение**.
4. Нажмите на иконку **SDH** в панели браузера, вставьте токен и нажмите **«Сохранить и проверить»**.
