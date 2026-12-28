# Архитектура Steam Deal Hunter

Документ описывает устройство **двух равноценных движков** (**Safe Rust / Axum** и **Python / FastAPI**), общего фронтенда (`ui_dist/`), браузерного расширения (`extension/`), конвейера поиска и матчинга, управления конкурентностью, суточного логирования и модели безопасности версии **`v0.6.0`**.

---

## Общая схема

```mermaid
flowchart LR
    UI["Svelte 5 + Tailwind v4<br/>(ui_dist/ · вшит в .exe)"] -->|"REST API + X-SDH-Client: 1"| API["Axum (Rust src/*.rs)<br/>или FastAPI (src/deal_hunter/)"]
    EXT["MV3 Browser Extension<br/>(Chromium + Firefox · Shadow DOM)"] -->|"/api/ext/* + Bearer token"| API
    STEAM["Клиент Steam (CEF)<br/>store.steampowered.com"] <-->|"CDP WebSocket 127.0.0.1:free-port<br/>изолированный JS-мир"| BRIDGE["steam_client.rs<br/>CDP-мост"]
    BRIDGE --> SVC
    API --> SVC["DealHunterService<br/>(service/mod.rs | service.py)"]
    API --> UPD["UpdateChecker<br/>(GitHub Releases · 1h)"]
    API --> DB[("Общая SQLite WAL<br/>data/deal_hunter.db")]
    API --> LOG["Суточные логи<br/>log/YYYY-MM-DD.log"]
    SVC --> NORM["canonicalize_search_query"]
    NORM --> COL["Асинхронные коллекторы (20s timeout)<br/>Steam · Plati Elastic · RT · iWillPlay · Custom"]
    SVC --> HIST["Augmented Steam API v2<br/>(12h SQLite-кэш)"]
    COL --> FX["Курсы ЦБ РФ (кэш)"]
    COL --> PRE["Детерминированный prefilter"]
    PRE --> LLM["OpenAI-compat батч-матчер<br/>(429/503 retry + fallback)"]
    API --> PR["SSRF-guarded Page Reader<br/>(DNS pinning)"]
    PR --> LLM
```

---

## Структура проекта (Dual-Engine)

### Rust vs Python

Начиная с **`v0.4.0`** репозиторий содержит **оба равноценных движка** с единым фронтендом `ui_dist/` и полностью совместимой базой `data/deal_hunter.db`:

| Метрика | Python `FastAPI` (`src/deal_hunter/`) | Safe Rust `Axum` (`src/*.rs`) | Разница |
| :--- | ---: | ---: | ---: |
| **Размер standalone `.exe`** | ~30 MB (PyInstaller) | **6.81 MB** (`7,138,304` байт) | **4.4× меньше** |
| **Пиковое потребление RAM (RSS)** | 51.57 MB | **16.69 MB** | **3.1× меньше** |
| **Локальный hot-path (200 итер.)** | 8,370.02 ms | **113.57 ms** | **73.7× быстрее** |
| **Совместимость `ab_parity.py`** | эталон | **100 / 100** (`max_abs_err = 1.42e-14`) | **1:1 паритет** |
| **Unsafe-блоки / Clippy warnings** | — | **0 / 0** (`#![forbid(unsafe_code)]`) | **100% Safe** |
| **UI-бандл** | раздача `ui_dist/` | вшит в бинарник (`build.rs`) | единый Svelte 5 |

Лаунчер `start.bat` автоматически предпочитает `steam-deal-hunter.exe` (рядом или в `target\release\`), а при его отсутствии запускает Python-версию (`uv` или `.venv`).

```text
steam-deal-hunter/
├── extension/                      # Браузерное расширение Manifest V3 (Chromium + Firefox, zero-build)
│   ├── manifest.json               # Chromium MV3 (Chrome, Edge, Brave, Opera, Vivaldi, Яндекс)
│   ├── manifest.firefox.json       # Firefox MV3 (gecko.id + background.scripts)
│   ├── background.js               # Изолированный воркер (Bearer token + 127.0.0.1/api/ext/*)
│   ├── content.js / shared.js      # Shadow DOM карточка на store.steampowered.com/app/*
│   ├── popup.{html,css,js}         # Настройки порта, токена, автопоиска и статуса
│   └── tests/extension.test.js     # Юнит-тесты хелперов и манифестов (node --test)
├── frontend/                       # Исходники общего UI (Svelte 5 Runes + Tailwind v4 + Vite 6)
│   ├── src/
│   │   ├── App.svelte              # Навигация, поиск (?q=), вишлист, площадки, настройки расширения
│   │   ├── app.css                 # Дизайн-токены (:root), тёмная/светлая темы, LED-индикатор обновлений
│   │   └── lib/                    # api.js, money.{js,svelte.js}, palette.js, FxWidget, OffersTable и др.
│   └── tests/money.test.js         # Юнит-тесты конвертации валют (node --test)
├── ui_dist/                        # Собранный общий фронтенд (вшивается в Rust .exe и раздаётся Python)
├── src/                            # 100% Safe Rust движок (#![forbid(unsafe_code)])
│   ├── main.rs / lib.rs / cli.rs   # Точка входа, CLI, автоподбор порта на AddrInUse, --self-test
│   ├── api.rs                      # Axum REST-роутер (вкл. /api/update-status, /api/ext/*)
│   ├── api_ext.rs                  # Узкий Bearer-API для расширения (/api/ext/*) + общие core_ext_* функции
│   ├── steam_client.rs             # Встроенный CDP-мост к CEF клиента Steam (свой RFC 6455 WebSocket-клиент)
│   ├── api_stores_wishlist.rs      # Хэндлеры площадок, поиска, истории и вишлиста
│   ├── updater.rs                  # Фоновый чекер GitHub Releases (старт + каждый час)
│   ├── security.rs                 # Host/Origin/X-SDH-Client/Extension guard, DNS-pinned SSRF-фильтр
│   ├── static_assets.rs            # Встроенные ассеты ui_dist/ (генерируются build.rs)
│   ├── db/                         # SQLite WAL (bundled rusqlite), транзакционные CRUD-модули
│   ├── collectors/                 # Steam, Plati Elastic, RT, iWillPlay, custom_store, page_reader
│   ├── matchers/                   # normalize, rules, soa_scorer, llm / llm_protocol
│   └── service/                    # Оркестрация поиска, baseline и AI-анализатор площадок
├── src/deal_hunter/                # Классический Python 3.11+ / FastAPI движок (1:1 паритет)
│   ├── app.py                      # FastAPI, lifespan логов/обновлений, Security guard, REST-эндпоинты
│   ├── service.py                  # Оркестрация поиска, аномалий цен, библиотеки и инспектора
│   ├── db.py                       # SQLite WAL хранилище, delete_store / restore_builtin_stores
│   ├── logging_setup.py            # DailyDateFileHandler (log/YYYY-MM-DD.log, 14 дней)
│   ├── collectors/                 # Зеркальный набор асинхронных коллекторов
│   └── matchers/                   # rules.py (rapidfuzz) и openrouter.py (OpenAI-compat)
├── .github/workflows/              # ci.yml (PR/push verify) и release.yml (Win/Linux/macOS/Portable/Ext)
├── tests/                          # Автотесты Python (pytest) и Rust (core_units, api_and_parity)
├── docs/                           # index.html (/pet-html-ui), ARCHITECTURE.md, CUSTOM_STORES.md, скриншоты
├── Cargo.toml / Cargo.lock         # Конфигурация и зависимости Rust-сборки (+ build.rs)
├── pyproject.toml / uv.lock        # Конфигурация и зависимости Python 3.11+ (+ run.py)
└── start.bat / start.sh            # Лаунчеры (автоподбор порта, предпочитают Rust-бинарник)
```

---

## Интеграция с десктопным клиентом Steam (CDP-мост)

Интерфейс клиента Steam — это Chromium (CEF), а вкладка «Магазин» открывает те же страницы `store.steampowered.com`, что и обычный браузер. Модуль `src/steam_client.rs` встраивает в них ту же Shadow DOM карточку, что и браузерное расширение, **без сторонних мод-лоадеров**:

1. **Включение отладки CEF.** SDH создаёт пустой файл `.cef-enable-remote-debugging` в папке Steam (автопоиск: native, symlink, Flatpak, Snap, Windows, macOS или `SDH_STEAM_DIR`). Порт задаётся флагом `-devtools-port`.
2. **Свободный порт вместо `8080`.** Порт по умолчанию — `28765` (диапазон `28765..28825`), проверяется и `connect`, и `bind` на loopback. Если Steam уже запущен на занятом порту, SDH по `logs/webhelper.txt` и `logs/cef_log.txt` распознаёт `bind() failed: Address already in use`, подбирает свободный порт, прописывает `-cef-enable-debugging -devtools-port <порт>` в пользовательский `~/.local/share/applications/steam.desktop` (с маркером `X-SDH-Managed-Launcher`) и умеет мягко перезапустить Steam одной кнопкой (`POST /api/settings/steam-client/restart-steam`).
3. **Изолированный мир.** Фоновая задача опрашивает `/json/list`, для вкладок `store.steampowered.com` открывает WebSocket (собственная реализация RFC 6455: SHA-1, Base64, маскированные фреймы, без внешних зависимостей), вызывает `Page.createIsolatedWorld` (`grantUniveralAccess: false`) и `Runtime.addBinding` **только в этом мире**. Скрипты страницы магазина не видят мост.
4. **Нет токенов в JS.** Запросы `SDH_LOOKUP` / `SDH_SEARCH` / `SDH_ADD_WISHLIST` обрабатываются in-process через общие функции `core_ext_*`; Bearer-токен расширения в Steam не передаётся вообще. Внешние ссылки (`SDH_OPEN_EXTERNAL`) открываются в системном браузере только после строгой проверки `http(s)` (на Windows через `rundll32`, без `cmd.exe`).
5. **SPA-навигация.** `content.js` отслеживает `Page.navigatedWithinDocument` и `MutationObserver`, перемонтируя карточку при переходах между играми; при выключении интеграции `#sdh-steam-root` удаляется из открытых вкладок.

Настройки и статус — раздел **«5. ИИ и Steam API» → «Клиент Steam»** и `GET/POST /api/settings/steam-client`.

---

## Конвейер поиска и оценки предложений

1. **Канонизация запроса (`canonicalize_search_query`)**: приводит дефисы, тире, двоеточия и кавычки к единому виду, сохраняя внутрисловные апострофы (`Baldur's Gate 3`) и значащие символы (`N++`).
2. **Параллельный сбор с жёстким таймаутом (`20s` на магазин)**:
   - Официальный Steam опрашивается сразу по нескольким регионам с пересчётом валют в `RUB` через `fx.py`.
   - `Plati.Market` (`collect_plati`) параллельно запрашивает срезы `Steam` и `Steam Gift` через Digiseller Elastic API, отбирает релевантные лоты через ранний `hard_prefilter_offer` и обогащает топ-карточки запросами к `products/{id}/data` (региональные модификаторы цены и запреты вида «кроме РФ»).
3. **Параллельный запрос исторического минимума (`steam_history.py`)**: пока работает LLM, фоновая задача (`hist_task` с гарантированной отменой в `finally`) запрашивает **Augmented Steam API v2** (или берёт запись из 12-часового SQLite-кэша `steam_price_history_cache`) и формирует подсказку решения (`at_low`, `wait_recent_sale`, `base_price_increased`, `old_record_check_steamdb`).
4. **Двухступенчатая фильтрация, «серая зона» и защита от Prompt Injection**:
   - `hard_prefilter_offer` до вызова LLM отсекает оффлайн-аккаунты, аренду, услуги пополнения, чужие платформы, несовпадающие номера сиквелов и plural/compound-plural несовпадения (`Serial Cleaner` ≠ `Serial Cleaners`, `Starfield` ≠ `Star Fields`).
   - В `hybrid_all` функция `needs_llm_review` отправляет в LLM только «серую зону» (неоднозначные цены, неявный регион, длинные описания и пограничные заголовки); очевидные совпадения и явные отказы обрабатываются локально.
   - Кандидаты передаются в LLM пачками до **`15` офферов** (и до **`5` игр** за вызов в `POST /api/wishlist/check-batch` через `evaluate_offers_multi_game`) с короткими токенами (`o1`, `o2`, …) и эталоном `steam_reference`. Для поддерживаемых провайдеров thinking отключается (`reasoning: {"effort": "none"}`, с авто-откатом на `HTTP 400`).
   - Детерминированный хелпер `is_unrequested_dlc_pack_or_subtitle` (устойчивый к эмодзи и variation selector) и проверка маркеров `expanded` выполняются и в детерминированном фильтре, и в **post-guard** после ответа LLM — вместе с проверкой оффлайн-аккаунтов, чужих лаунчеров и исключений РФ.
   - Дополнительно работают: экономический guard (расширенные издания с ценой `<= 70%` от базовой игры понижаются в `dlc`) и **фильтр одиночных ценовых аномалий** с fallback базы на минимальный доступный официальный регион Steam при отсутствии игры в регионе аккаунта.
5. **Устойчивость LLM-клиента (`openrouter.py`)**:
   - Очищает блоки рассуждений `<think>...</think>` перед извлечением JSON и повторяет запрос без `response_format`/`temperature` при `HTTP 400`.
   - Выполняет ретраи выбранной модели при `HTTP 429` и `HTTP 503`, учитывая как заголовок `Retry-After`, так и текстовые подсказки провайдера (`"Retry in 15s"`).
   - При полном сбое LLM сервис прозрачно переключается на детерминированный матчер, выставляя флаг `last_check_fallback` для подсветки строки в вишлисте.

---

## Конкурентность, логирование и хранение данных

- **Контроль параллельности**: на фронтенде вишлист проверяется пулом из `1–8` воркеров (`wishlist_concurrency`, по умолчанию `3`) с 6-часовым окном свежести. На сервере внешние вызовы защищены `asyncio.Semaphore` / `tokio::sync::Semaphore`: LLM (`1` поток для локальных `Ollama`/`LM Studio`, `2` для облачных API), Augmented Steam (`2` потока + 60-секундный cooldown после `429` с перепроверкой после семафора), обогащение карточек Digiseller (`6` потоков на запрос).
- **Фоновая проверка релизов (`src/updater.rs` и `src/deal_hunter/app.py`)**: при старте сервера и далее каждый час выполняется лёгкий запрос к `GitHub Releases API` (таймаут 5 сек, лимит тела 256 KB, фильтрация `draft`/`prerelease`, валидация домена `github.com/Artemedi/steam-deal-hunter/...`). Результат кэшируется в памяти и отдаётся в `/api/bootstrap` и `GET /api/update-status`.
- **Суточное логирование (`logging_setup.py`)**: `DailyDateFileHandler` пишет полную `DEBUG`/`WARNING`/`ERROR` телеметрию в `log/YYYY-MM-DD.log` (UTF-8), автоматически открывая новый файл после полуночи без переименования открытых дескрипторов на Windows и удаляя файлы старше `14` дней. FastAPI `lifespan`-хук сохраняет привязку логов `uvicorn.error` и `uvicorn.access` после `dictConfig`. API-ключи в лог никогда не попадают.
- **SQLite WAL и атомарный перенос**: менеджер `_connect()` включает `WAL`, `busy_timeout = 15000` и `foreign_keys = ON`, защищён `threading.RLock()`. Импорт JSON-конфигурации (`import_config`) сначала валидирует все разделы (`settings`, `stores`, `accounts`, `llm_profiles`, лимиты и SSRF), а затем применяет изменения в одной атомарной транзакции.

---

## Модель безопасности

- **Защита локального контура**: middleware `localhost_security_guard` проверяет доверенный `Host` (защита от DNS rebinding, включая корректную обработку bracketed IPv6), запрещает межсайтовые запросы (`Sec-Fetch-Site: cross-site` и проверка `Origin` по хосту/порту/схеме даже при `--host 0.0.0.0`/`::`) и требует заголовок `X-SDH-Client: 1` на всех мутирующих запросах и на `/api/settings/export`.
- **Изоляция браузерного расширения (`/api/ext/*`)**: интеграция выключена по умолчанию (`opt-in`). `Origin: chrome-extension://...` и `moz-extension://...` допускаются **только** на узкий набор маршрутов `/api/ext/{ping,lookup,search,wishlist}` и **только** при валидном 256-битном Bearer-токене (OS CSPRNG `getrandom`, constant-time сравнение `constant_time_eq`). Веб-источники (включая `https://store.steampowered.com`) и DNS-rebinding `Host` на `/api/ext/*` блокируются; расширение не имеет доступа к `/api/settings`, `/api/settings/export` и ключам LLM. Контент-скрипт на странице Steam никогда не получает токен — все HTTP-запросы идут из изолированного background worker.
- **Изоляция секретов по `origin`**: сохранённый API-ключ привязан к `(scheme, host, port)` текущего `api_base_url` — при смене провайдера на другой домен ключ не утекает ни при тестовых запросах, ни при сохранении профиля без нового ключа. Все многооператорные записи настроек, профилей и аккаунтов в SQLite выполняются атомарно внутри транзакций.
- **SSRF-фильтр с DNS-pinning (`safe_fetch_url` / `validate_public_http_url`)**: блокирует loopback, RFC1918, link-local (`169.254.0.0/16`), CGNAT, NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`), IPv4-compatible (`::/96`), site-local (`fec0::/10`), discard (`100::/64`), benchmarking (`2001:2::/48`), IPv6-mapped приватные адреса и не-HTTP схемы на каждом шаге редиректа. В Rust валидированные IP закрепляются на `reqwest::Client::resolve_to_addrs` на каждый хоп (защита от DNS-rebinding TOCTOU). Диапазон `198.18.0.0/15` разрешён исключительно как результат DNS-резолва доменного имени для совместимости с локальными VPN/TUN Fake-IP клиентами.

---

## Фронтенд и визуальная система (`/pet-html-ui`)

- Интерфейс спроектирован вокруг центральной оси таблицы (`Цена → vs Steam → Тип/Регион`), чтобы взгляд не бегал по краям широкого монитора.
- **Регион и кошелёк**: Швейцария выбирается отдельно как `CH`, автоматически устанавливает `CHF` и запрашивает швейцарскую витрину Steam. Профиль и пользовательская площадка поддерживают тот же список валют, что и основная валюта; оба движка принимают CHF, GBP и PLN при сохранении и импорте конфигурации.
- **Основная валюта**: компактный селектор внутри блока курсов валют сайдбара (`FxWidget`) переключает UAH, USD, EUR, RUB, KZT, TRY, PLN, GBP и CHF во всех разделах. Выбор сохраняется в браузере (`sdh_display_currency`). Цены, денежные разницы, история, предпросмотр площадок и калькулятор пересчитываются по курсам приложения; целевая цена вишлиста вводится в выбранной валюте. API и SQLite сохраняют суммы в RUB для совместимости обоих движков. При отсутствии курса сумма не показывается под неверной валютой.
- **Индикатор обновлений и deep-link**: в шапке сайдбара рядом с `PRICE TERMINAL // v0.6.0` расположен LED-индикатор (погашен при актуальной версии, плавно «дышит» изумрудно-зелёным при выходе нового релиза на GitHub с тултипом и переходом на страницу релиза). Веб-интерфейс также поддерживает deep-link `/?q=<название>` для мгновенного открытия разбора из браузерного расширения.
- Семантическая палитра из 4 слотов (`Фон`, `Акцент`, `Выгода`, `Минус`) пересчитывает все производные поверхности (`--surface-*`, `*-soft`, `*-bd`) и контрастный текст кнопок через `palette.js` независимо для тёмной и светлой тем.
- Второстепенные инструменты (палитра, курсы ЦБ РФ, командная палитра) убраны в сворачиваемый блок сайдбара, а отладочная телеметрия (`store_runs`, `filter_stage`, причины вердиктов) полностью исключена из DOM по умолчанию (`show_debug_info = False`).
- Управление площадками: удаление разрешено для всех магазинов, кроме защищённого опорного `steam_official` (`400 Bad Request`). Зарезервированные ID удалённых встроенных площадок нельзя занять пользовательским коннектором (`409 Conflict`). Эндпоинт `POST /api/stores/restore-builtins` возвращает отсутствующие встроенные площадки, не перезаписывая настройки существующих.
- Для документации подготовлена автономная zero-build страница [docs/index.html](index.html) на тех же дизайн-токенах, с переключателем тем и нативным `<dialog>`-лайтбоксом.
