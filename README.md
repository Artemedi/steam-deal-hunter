<div align="center">

<h1>Steam Deal Hunter</h1>

<p>
  <strong>Поиск самых дешёвых ключей, гифтов и региональных цен Steam — без мусора и регистрации</strong><br />
  Работает локально и сразу из коробки: API-ключи и нейросети не нужны.
</p>

<p>
  <a href="https://github.com/Artemedi/steam-deal-hunter/releases/latest">
    <img src="https://img.shields.io/badge/release-v0.6.1-38b2d0?style=flat-square&labelColor=0c1117" alt="Release v0.6.1" />
  </a>
  <img src="https://img.shields.io/badge/single-.exe%20(Rust)-45b899?style=flat-square&labelColor=0c1117" alt="Single .exe" />
  <img src="https://img.shields.io/badge/unsafe-forbid-45b899?style=flat-square&labelColor=0c1117" alt="Safe Rust" />
</p>

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/light-theme.png" />
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/hero-search.png" />
  <img src="docs/screenshots/hero-search.png" alt="Steam Deal Hunter" width="100%" />
</picture>

</div>

## Быстрый старт

**Windows (проще всего):** скачайте `steam-deal-hunter-windows-x64.exe` из [Releases](https://github.com/Artemedi/steam-deal-hunter/releases/latest) и запустите — откроется `http://127.0.0.1:8765`. Если порт занят, приложение само выберет свободный.

<details>
<summary><strong>Linux / macOS / сборка из исходников (Rust)</strong></summary>

- **Linux / macOS:** скачайте бинарник под вашу платформу из [Releases](https://github.com/Artemedi/steam-deal-hunter/releases/latest) или запустите `./start.sh`.
- **Из исходников (Rust):**
  ```bash
  git clone https://github.com/Artemedi/steam-deal-hunter.git
  cd steam-deal-hunter
  cargo build --release
  ./target/release/steam-deal-hunter --open
  ```

Данные хранятся локально в `data/deal_hunter.db`, логи — в `log/YYYY-MM-DD.log`.

</details>

## Что умеет

- Сравнивает официальные цены Steam (**RU · KZ · UA · US · EU · CH**) и пересчитывает все суммы в выбранную **основную валюту** (`RUB`, `UAH`, `USD`, `EUR`, `KZT`, `TRY`, `PLN`, `GBP`, `CHF`, `BYN`) по курсам ЦБ РФ.
- Поддерживает **профили друзей для подарков** (`🎁 Друг`), режим неизвестного региона **`UNKNOWN` (строго Global-ключи)** с эталоном цены Steam от вашего основного аккаунта, пакетную проверку страны профиля Steam (`loccountrycode`) и подсказку **«В вишлисте у друзей»** при поиске.
- Показывает исторический минимум цены (Augmented Steam) и ссылку на SteamDB.
- Ищет предложения на встроенных площадках (`Plati.Market`, `Steampay`, `Ростелеком Игры`, `iWillPlay`, `GGSel`, `KeysForGamers`) и отсеивает оффлайн-аккаунты, аренду, чужие сиквелы и неподходящие регионы.
- Отмечает дополнения отдельной меткой **DLC** и опускает их ниже базовой игры, чтобы дешёвое DLC не перебивало поиск.
- Проверяет вишлист и библиотеку Steam пачкой, позволяет удалять лишние магазины (кроме `Steam Store`) и подключать свои.
- Автоматически проверяет выход новых релизов на GitHub (при старте и раз в час) и подсвечивает индикатор рядом с версией в левой панели.
- **Библиотека шаблонов площадок (`templates/store-templates.json`):** проверенные шаблоны магазинов (РФ/СНГ, Казахстан/UA, Global) можно импортировать, экспортировать, сохранять свои, удалять ненужные и обновлять одной кнопкой **«Обновить с GitHub»** прямо из окна добавления площадки — без пересборки приложения (если в `main` обновился только [templates/store-templates.json](templates/store-templates.json), достаточно нажать **«Обновить с GitHub»** или скачать файл из релиза/ветки `main` и нажать **«Импорт JSON»**).
- **Браузерное расширение (Chromium + Firefox, Manifest V3):** показывает компактную карточку с лучшей ценой, региональными ценами Steam и кнопкой «+ Вишлист» прямо на странице игры в Steam (`store.steampowered.com/app/*`).

- **Интеграция прямо в клиент Steam (без плагин-лоадеров):** та же карточка цен появляется на страницах игр во вкладке «Магазин» десктопного клиента Steam. SDH сам подбирает **свободный локальный порт** (по умолчанию `28765`, а не занятый `8080`), включает отладку CEF, настраивает ярлык `steam.desktop` и перезапускает Steam одной кнопкой. Токены в страницу магазина не передаются.

<details>
<summary><strong>Интеграция с клиентом Steam (CEF / CDP)</strong></summary>

1. Откройте **«5. ИИ и Steam API» → «Клиент Steam»** и включите тумблер — SDH создаст флаг `.cef-enable-remote-debugging` в папке Steam и выберет свободный порт.
2. Нажмите **«⚡ Перезапустить Steam на порту N»** (или вручную: `Steam → Выход` и запуск заново).
3. Статус сменится на `● Steam CEF подключён`, а на страницах игр в магазине внутри клиента появится карточка `SDH · STEAM`.

Для Linux (в т.ч. Bazzite/Flatpak) SDH прописывает `-cef-enable-debugging -devtools-port <порт>` в пользовательский `~/.local/share/applications/steam.desktop`; кнопка **«Удалить из Steam»** убирает и флаг, и переопределение. Если порт занят другой программой, SDH увидит `bind() failed` в логах Steam и подберёт другой. Подробности и модель безопасности — в [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

</details>

<details>
<summary><strong>Установка браузерного расширения (Steam Store Companion)</strong></summary>

1. Запустите **Steam Deal Hunter**, откройте **«5. ИИ и Steam API» → «Плагин для Steam Store»**, включите интеграцию и скопируйте токен сопряжения.
2. Скачайте архив из [Releases](https://github.com/Artemedi/steam-deal-hunter/releases/latest) и распакуйте в постоянную папку:
   - **Chrome / Edge / Brave / Opera / Vivaldi / Яндекс.Браузер** → `sdh-extension-chromium.zip` (загрузить через `chrome://extensions` → «Режим разработчика» → «Загрузить распакованное расширение»).
   - **Firefox** → `sdh-extension-firefox.zip` (`about:debugging#/runtime/this-firefox` → «Загрузить временное дополнение…» → `manifest.json`).
3. Нажмите на иконку **SDH** в браузере, вставьте токен и нажмите **«Сохранить и проверить»**. Подробнее — в [extension/README.md](extension/README.md).

</details>

## Без ИИ vs с ИИ (опционально)

Подключать нейросеть **не обязательно** — приложение полноценно работает без единого ключа.

| Режим | Что получаете |
| :--- | :--- |
| **Из коробки (без ключей)** | Все магазины, сравнение регионов Steam, исторический минимум, вишлист, библиотека и встроенный фильтр мусора по правилам. |
| **С LLM (опционально)** | Точнее ловит замаскированные аккаунты и аренду в длинных описаниях, проверяет подозрительно дешёвые лоты относительно цены Steam, лучше разбирает сложные региональные ограничения и автоматически подбирает селекторы для новых магазинов по ссылке. |

<details>
<summary><strong>Ещё скриншоты</strong></summary>

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/steam-regions-fx.png" alt="Регионы Steam и курсы ЦБ РФ" width="100%" /><br /><sub>Регионы Steam и курсы ЦБ РФ</sub></td>
    <td width="50%"><img src="docs/screenshots/stores-llm-inspector.png" alt="Площадки и профили LLM" width="100%" /><br /><sub>Площадки и профили LLM</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/wishlist-library.png" alt="Вишлист и библиотека Steam" width="100%" /><br /><sub>Вишлист и библиотека Steam</sub></td>
    <td width="50%"><img src="docs/screenshots/light-theme.png" alt="Светлая тема" width="100%" /><br /><sub>Светлая тема</sub></td>
  </tr>
</table>

</details>

<details>
<summary><strong>Поддерживаемые LLM-провайдеры и горячие клавиши</strong></summary>

Настраиваются во вкладке **«5. ИИ и Steam API»**:

| Провайдер | Ключ API | Примечание |
| :--- | :---: | :--- |
| **OpenRouter** | Нужен | Есть фильтр бесплатных моделей (`:free`). |
| **Groq / Cerebras / DeepSeek / OpenAI / Gemini / Mistral / Together** | Нужен | Готовые пресеты и очистка `<think>`-блоков. |
| **Ollama / LM Studio** | Не нужен | Локальная работа на `127.0.0.1`. |
| **Любой OpenAI-совместимый URL** | Опционально | Повторы при `HTTP 429` / `503`. |

Горячие клавиши: `/` — фокус в поиск, `Ctrl+K` / `⌘+K` — командная палитра, `1`–`5` — разделы, `Esc` — закрыть окно.

</details>

<details>
<summary><strong>Для разработчиков: тесты и сборка</strong></summary>

Бэкенд полностью написан на **100% Safe Rust (`#![forbid(unsafe_code)]`, Axum + Tokio + SQLite WAL)** со встроенным фронтендом `ui_dist/` (Svelte 5). Подробнее — в [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

```bash
# UI и браузерное расширение
cd frontend && npm ci && npm test && npm run build && cd ..
node --test extension/tests/extension.test.js

# Rust
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo test --doc
```

</details>

## Документация

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — архитектура, пайплайн матчинга, безопасность и модель расширения/Steam CEF.
- [docs/CUSTOM_STORES.md](docs/CUSTOM_STORES.md) — как подключить свой магазин.
- [extension/README.md](extension/README.md) — установка и обновление браузерного расширения.
- [CHANGELOG.md](CHANGELOG.md) — история изменений.
