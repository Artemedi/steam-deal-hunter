# Архитектура Steam Deal Hunter

Документ описывает устройство бэкенда, фронтенда, конвейера поиска и матчинга, управление конкурентностью, суточное логирование и модель безопасности версии **`v0.3.6`**.

---

## Общая схема

```mermaid
flowchart LR
    UI["Svelte 5 + Tailwind v4<br/>(src/deal_hunter/static)"] -->|"REST API + X-SDH-Client: 1"| API["FastAPI + Security Guard<br/>(src/deal_hunter/app.py)"]
    API --> SVC["DealHunterService<br/>(service.py)"]
    API --> DB[("SQLite WAL<br/>data/deal_hunter.db")]
    API --> LOG["DailyDateFileHandler<br/>log/YYYY-MM-DD.log"]
    SVC --> NORM["canonicalize_search_query<br/>(matchers/rules.py)"]
    NORM --> COL["Асинхронные коллекторы (20s timeout)<br/>Steam · Plati Elastic · RT · iWillPlay · Custom"]
    SVC --> HIST["Augmented Steam API v2<br/>(collectors/steam_history.py + 12h кэш)"]
    COL --> FX["Курсы ЦБ РФ<br/>(fx.py + кэш)"]
    COL --> PRE["Детерминированный prefilter<br/>(rapidfuzz + правила)"]
    PRE --> LLM["OpenAI-compat батч-матчер<br/>(matchers/openrouter.py · 429/503 retry)"]
    API --> PR["SSRF-guarded Page Reader<br/>(collectors/page_reader.py)"]
    PR --> LLM
```

---

## Структура проекта

```text
steam-deal-hunter/
├── frontend/                       # Исходники UI (Svelte 5 Runes + Tailwind CSS v4 + Vite 6)
│   └── src/
│       ├── App.svelte              # Навигация, поиск, многопоточный пул вишлиста, профили LLM
│       ├── app.css                 # Дизайн-токены (:root), темы, GPU slide-track вишлиста/журнала
│       └── lib/
│           ├── api.js              # API-клиент (X-SDH-Client), форматирование цен и курсов 1/100 ед.
│           ├── palette.js          # HSL/RGB расчёт производных токенов и контраста WCAG
│           ├── PaletteCustomizer.svelte # 4 слота семантической палитры (Фон, Акцент, Выгода, Минус)
│           ├── FxWidget.svelte     # Переключаемые курсы ЦБ РФ + мини-калькулятор
│           ├── PriceRadar.svelte   # 1-колоночная двухполовинная сегментная шкала выгоды (5 капсул)
│           ├── OffersTable.svelte  # Таблица с центральной осью решения, Базой и Мин. ценой Steam
│           ├── CommandPalette.svelte # Командная палитра (Ctrl+K)
│           └── StoreModal.svelte   # Конструктор площадок + ИИ-инспектор с диагностикой антибота/SPA
├── src/deal_hunter/
│   ├── app.py                      # FastAPI, lifespan-хук логов, CSRF/Host guard, REST-эндпоинты
│   ├── service.py                  # Оркестрация поиска, аномалий цен, библиотеки Steam и инспектора
│   ├── db.py                       # SQLite WAL хранилище, профили LLM, атомарный экспорт/импорт JSON
│   ├── logging_setup.py            # DailyDateFileHandler (log/YYYY-MM-DD.log, ротация в 00:00, 14 дней)
│   ├── models.py                   # Pydantic v2 схемы настроек, профилей, лотов и вердиктов
│   ├── fx.py                       # Загрузка всех валют ЦБ РФ с кэшем и офлайн-фоллбэком
│   ├── collectors/
│   │   ├── base.py                 # Общие заголовки, парсер цен/валют и детектор антибот-страниц
│   │   ├── steam_store.py          # Официальная витрина Steam по регионам (RU, KZ, UA, US и др.)
│   │   ├── steam_history.py        # Исторический минимум цены (Augmented Steam v2 + кэш + cooldown)
│   │   ├── steam_profile.py        # Резолв SteamID64, синхронизация библиотеки и импорт вишлиста
│   │   ├── builtins.py             # Plati (Digiseller Elastic + опции регионов), RT Игры, iWillPlay
│   │   ├── custom_store.py         # Универсальный HTML (Auto-DOM / CSS) и JSON API коннектор
│   │   └── page_reader.py          # SSRF-защищённый ридер и дистиллятор DOM/JSON (+ r.jina.ai opt-in)
│   ├── matchers/
│   │   ├── rules.py                # Канонизация запросов, стоп-слова, единственное/множественное число
│   │   └── openrouter.py           # OpenAI-compat клиент (семафоры, <think>-очистка, 429/503 ретраи)
│   └── static/                     # Собранный фронтенд-бандл (раздаётся напрямую через FastAPI)
├── tests/                          # Офлайн-изолированный набор автотестов (50 тестов pytest)
├── docs/                           # Документация и скриншоты интерфейса
├── run.py                          # Точка входа CLI, инициализация логов, Uvicorn и --self-test
├── start.bat / start.sh            # Кроссплатформенные лаунчеры portable-сборки (.venv/.installed)
└── pyproject.toml                  # Зависимости Python 3.11+ и конфигурация сборки/тестов
```

---

## Конвейер поиска и оценки предложений

1. **Канонизация запроса (`canonicalize_search_query`)**: приводит дефисы, тире, двоеточия и кавычки к единому виду, сохраняя внутрисловные апострофы (`Baldur's Gate 3`) и значащие символы (`N++`).
2. **Параллельный сбор с жёстким таймаутом (`20s` на магазин)**:
   - Официальный Steam опрашивается сразу по нескольким регионам с пересчётом валют в `RUB` через `fx.py`.
   - `Plati.Market` (`collect_plati`) параллельно запрашивает срезы `Steam` и `Steam Gift` через Digiseller Elastic API, отбирает релевантные лоты через ранний `hard_prefilter_offer` и обогащает топ-карточки запросами к `products/{id}/data` (региональные модификаторы цены и запреты вида «кроме РФ»).
3. **Параллельный запрос исторического минимума (`steam_history.py`)**: пока работает LLM, фоновая задача (`hist_task` с гарантированной отменой в `finally`) запрашивает **Augmented Steam API v2** (или берёт запись из 12-часового SQLite-кэша `steam_price_history_cache`) и формирует подсказку решения (`at_low`, `wait_recent_sale`, `base_price_increased`, `old_record_check_steamdb`).
4. **Двухступенчатая фильтрация и защита от Prompt Injection**:
   - `hard_prefilter_offer` до вызова LLM отсекает оффлайн-аккаунты, аренду, услуги пополнения, чужие платформы, несовпадающие номера сиквелов и ложные совпадения единственного/множественного числа (`Serial Cleaner` ≠ `Serial Cleaners`).
   - Выжившие кандидаты передаются в LLM **одним батч-запросом** с короткими синтетическими токенами (`o1`, `o2`, … вместо сырых ID) и эталонным контекстом `steam_reference`.
   - После ответа LLM срабатывает детерминированный **post-guard** по полному тексту описания (перехватывает попытки продавцов замаскировать оффлайн-аккаунт, сторонний лаунчер или исключение РФ) и **фильтр одиночных ценовых аномалий** (отмечает подозрительные лоты со скидкой `>80%` от Steam, если на рынке нет второго подтверждающего предложения).
5. **Устойчивость LLM-клиента (`openrouter.py`)**:
   - Очищает блоки рассуждений `<think>...</think>` перед извлечением JSON и повторяет запрос без `response_format`/`temperature` при `HTTP 400`.
   - Выполняет ретраи выбранной модели при `HTTP 429` и `HTTP 503`, учитывая как заголовок `Retry-After`, так и текстовые подсказки провайдера (`"Retry in 15s"`).
   - При полном сбое LLM сервис прозрачно переключается на детерминированный матчер, выставляя флаг `last_check_fallback` для подсветки строки в вишлисте.

---

## Конкурентность, логирование и хранение данных

- **Контроль параллельности**: на фронтенде вишлист проверяется пулом из `1–8` воркеров (`wishlist_concurrency`, по умолчанию `3`) с 6-часовым окном свежести. На сервере внешние вызовы защищены `asyncio.Semaphore`: LLM (`1` поток для локальных `Ollama`/`LM Studio`, `2` для облачных API), Augmented Steam (`2` потока + 60-секундный cooldown после `429`), обогащение карточек Digiseller (`4` потока на запрос).
- **Суточное логирование (`logging_setup.py`)**: `DailyDateFileHandler` пишет полную `DEBUG`/`WARNING`/`ERROR` телеметрию в `log/YYYY-MM-DD.log` (UTF-8), автоматически открывая новый файл после полуночи без переименования открытых дескрипторов на Windows и удаляя файлы старше `14` дней. FastAPI `lifespan`-хук сохраняет привязку логов `uvicorn.error` и `uvicorn.access` после `dictConfig`. API-ключи в лог никогда не попадают.
- **SQLite WAL и атомарный перенос**: менеджер `_connect()` включает `WAL`, `busy_timeout = 15000` и `foreign_keys = ON`, защищён `threading.RLock()`. Импорт JSON-конфигурации (`import_config`) сначала валидирует все разделы (`settings`, `stores`, `accounts`, `llm_profiles`, лимиты и SSRF), а затем применяет изменения в одной атомарной транзакции.

---

## Модель безопасности

- **Защита локального контура**: middleware `localhost_security_guard` проверяет доверенный `Host` (защита от DNS rebinding), запрещает межсайтовые запросы (`Sec-Fetch-Site: cross-site` и сверка полной тройки `(scheme, host, port)` у `Origin`) и требует заголовок `X-SDH-Client: 1` на всех мутирующих запросах и на `/api/settings/export`.
- **Изоляция секретов по `origin`**: сохранённый API-ключ привязан к `(scheme, host, port)` текущего `api_base_url` — при смене провайдера на другой домен ключ не утекает ни при тестовых запросах, ни при сохранении профиля без нового ключа.
- **SSRF-фильтр (`validate_public_http_url`)**: блокирует loopback, RFC1918, link-local (`169.254.0.0/16`), CGNAT, IPv6-mapped приватные адреса и не-HTTP схемы на каждом шаге редиректа. Диапазон `198.18.0.0/15` разрешён исключительно как результат DNS-резолва доменного имени для совместимости с локальными VPN/TUN Fake-IP клиентами (прямой ввод такого IP в URL блокируется).

---

## Фронтенд и визуальная система (`/pet-html-ui`)

- Интерфейс спроектирован вокруг центральной оси таблицы (`Цена → vs Steam → Тип/Регион`), чтобы взгляд не бегал по краям широкого монитора.
- Семантическая палитра из 4 слотов (`Фон`, `Акцент`, `Выгода`, `Минус`) пересчитывает все производные поверхности (`--surface-*`, `*-soft`, `*-bd`) и контрастный текст кнопок через `palette.js` независимо для тёмной и светлой тем.
- Второстепенные инструменты (палитра, курсы ЦБ РФ, командная палитра) убраны в сворачиваемый блок сайдбара, а отладочная телеметрия (`store_runs`, `filter_stage`, причины вердиктов) полностью исключена из DOM по умолчанию (`show_debug_info = False`).
