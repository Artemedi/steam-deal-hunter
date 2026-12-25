<div align="center">

<br />

<h1>Steam Deal Hunter</h1>

<p>
  <strong>Локальный терминал поиска и мультирегионального арбитража цен на игры и DLC в Steam</strong><br />
  Официальные витрины Steam (RU · KZ · UA · US) + исторический минимум Augmented Steam + маркетплейсы ключей и гифтов + гибридный ИИ-фильтр мусора
</p>

<p>
  <a href="https://github.com/Artemedi/steam-deal-hunter/releases/latest">
    <img src="https://img.shields.io/badge/release-v0.4.0-38b2d0?style=flat-square&labelColor=0c1117" alt="Release v0.4.0" />
  </a>
  <img src="https://img.shields.io/badge/Rust-100%25%20Safe%20(single%20.exe)-45b899?style=flat-square&labelColor=0c1117" alt="100% Safe Rust" />
  <img src="https://img.shields.io/badge/Python-3.11%2B%20%2F%20FastAPI-38b2d0?style=flat-square&labelColor=0c1117" alt="Python 3.11+ / FastAPI" />
  <img src="https://img.shields.io/badge/UI-Svelte%205%20%2B%20Tailwind%20v4-dfa64b?style=flat-square&labelColor=0c1117" alt="Svelte 5 + Tailwind v4" />
  <img src="https://img.shields.io/badge/LLM-OpenRouter%20%7C%20Ollama%20%7C%20OpenAI--compat-45b899?style=flat-square&labelColor=0c1117" alt="OpenAI-compatible LLM" />
</p>

<p>
  <a href="#быстрый-старт">Быстрый старт</a> ·
  <a href="#rust-vs-python">Rust vs Python</a> ·
  <a href="#интерфейс-в-работе">Скриншоты</a> ·
  <a href="#ключевые-возможности">Возможности</a> ·
  <a href="docs/index.html">Витрина (HTML)</a> ·
  <a href="docs/ARCHITECTURE.md">Архитектура</a> ·
  <a href="docs/CUSTOM_STORES.md">Свои площадки</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/light-theme.png" />
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/hero-search.png" />
  <img src="docs/screenshots/hero-search.png" alt="Steam Deal Hunter v0.4.0 — Editorial Price Terminal" width="100%" />
</picture>

<sub><i>Центрированная ось принятия решений (Цена · vs Steam в ₽ и % · Тип/Регион), выделенная строка «База Steam», исторический минимум цены из Augmented Steam + SteamDB и 1-колоночная двухполовинная сегментная шкала выгоды.</i></sub>

</div>

<br />

## Зачем нужен этот проект

Покупать игры и DLC в Steam через сторонние площадки сложно из-за маркетплейсного шума: вперемешку с валидными ключами и гифтами идут оффлайн-активации, аренда, смена региона, саундтреки, чужие DLC и жёсткие региональные локи (`СНГ без РФ`, `Только КЗ`, `Global excl. RU`). Одновременно официальные региональные цены в Steam (РФ, Казахстан, Украина, США) меняются на распродажах и требуют сверки как с курсами валют, так и с историческим минимумом цены.

**Steam Deal Hunter** запускается локально на `http://127.0.0.1:8765` и решает задачу за один поиск:

1. **Канонизирует название игры или DLC** — устраняет расхождения из-за дефисов, тире, двоеточий и кавычек (`Against the Storm - Keepers of the Stone` и `Against the Storm Keepers of the Stone` дают идентичную выдачу).
2. **Параллельно опрашивает официальный Steam, историю цен и маркетплейсы** (`Plati.Market` через Digiseller Elastic API, `Steampay`, `Ростелеком Игры`, `iWillPlay`, а также любые подключённые вами HTML/JSON-витрины; ненужные площадки, включая встроенные кроме опорного `Steam Store`, можно удалить и при желании восстановить в один клик).
3. **Прогоняет гибридный отсев мусора**: быстрый детерминированный `prefilter` + один батч-запрос к выбранной LLM (с поддержкой `<think>`-моделей, умными ретраями `HTTP 429`/`503` и мгновенным локальным fallback без API-ключа).
4. **Сводит всё к одной оси принятия решения**: показывает выгоду в рублях и процентах к официальному Steam, исторический минимум цены из **Augmented Steam API v2** и точный пересчёт валют по курсам ЦБ РФ за `1` и `100` единиц.

---

## Rust vs Python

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

---

## Интерфейс в работе

Интерфейс выполнен в редакционной эстетике **Editorial Price Terminal** на ядре **Svelte 5 (Runes) + Tailwind CSS v4** — высококонтрастная тёмная тема по умолчанию, табличные цифры (`tabular-nums`), строгая семантическая кодировка *выгода / минус / акцент* и выдвижная панель (`⚙ Палитра и курсы`) в левом сайдбаре.

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/steam-regions-fx.png">
        <img src="docs/screenshots/steam-regions-fx.png" alt="Регионы Steam, курсы ЦБ РФ и семантическая палитра" width="100%" />
      </a>
      <br />
      <strong>Регионы Steam, курсы ЦБ РФ и живая палитра</strong><br />
      <sub>Сравнение официальных витрин Steam (<code>RU</code>, <code>KZ</code>, <code>UA</code>, <code>US</code>) с курсом за <code>1</code> и <code>100</code> единиц валюты, мини-калькулятор ЦБ РФ и 4 настраиваемых слота семантической палитры.</sub>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/stores-llm-inspector.png">
        <img src="docs/screenshots/stores-llm-inspector.png" alt="Профили LLM, многопоточность и конструктор площадок" width="100%" />
      </a>
      <br />
      <strong>Профили LLM, экспорт конфига и площадки</strong><br />
      <sub>Сохранение и переключение профилей LLM, настройка потоков вишлиста (<code>1–8</code>), экспорт/импорт JSON, ИИ-анализатор новых магазинов, удаление любых площадок (кроме <code>Steam Store</code>) и восстановление встроенных.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/wishlist-library.png">
        <img src="docs/screenshots/wishlist-library.png" alt="Многопоточный вишлист, библиотека Steam и журнал" width="100%" />
      </a>
      <br />
      <strong>Многопоточный вишлист, библиотека Steam и журнал</strong><br />
      <sub>Импорт вишлиста и купленных игр из Steam, параллельный опрос (<code>×3</code> по умолчанию) с 6-часовым кэшем свежести, кнопкой <code>↻ Заново</code> и янтарной подсветкой строк на fallback.</sub>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/light-theme.png">
        <img src="docs/screenshots/light-theme.png" alt="Светлая тема Editorial Price Terminal" width="100%" />
      </a>
      <br />
      <strong>Тёмная и светлая темы с раздельными палитрами</strong><br />
      <sub>Контрастная тёмная тема по умолчанию и спокойная светлая тема. Пользовательские оттенки сохраняются независимо для каждой темы.</sub>
    </td>
  </tr>
</table>

---

## Ключевые возможности

| Модуль | Что умеет |
| :--- | :--- |
| **Ось принятия решения и вердикты** | Верхняя витрина (`2–4` карточки: лучшая цена с экономией в `₽` и `%`, `База Steam`, `Deluxe / GOTY` и лучший другой регион), выделенная строка `База Steam` и пиктограммы ключей/гифтов. |
| **Исторический минимум Steam** | Интеграция с **Augmented Steam API v2** (12-часовой кэш в SQLite + защита от `429`): минимум цены, скидка, дата рекорда, подсказка решения и ссылка на `SteamDB ↗`. |
| **Сегментная шкала выгоды (`PriceRadar`)** | Одноколоночная шкала из 5 двухполовинных капсул (`10` полублоков), где `База Steam` зафиксирована на `3` полных блоках. |
| **Управление площадками (новое в v0.4.0)** | Можно удалять любые площадки (в том числе встроенные `Plati.Market`, `Ростелеком Игры`, `iWillPlay`, `GGSel`, `KeysForGamers`, `Steampay`), кроме опорного `Steam Store`. Удаление доступно с карточки и из модалки настройки с подтверждением; при нехватке встроенных появляется кнопка **«↺ Восстановить встроенные»** (`POST /api/stores/restore-builtins`), не затирающая настройки остальных магазинов. |
| **Гибридный матчинг + Plati Elastic** | Параллельные срезы ключей и гифтов с обогащением опций Digiseller, жёсткий `prefilter`, post-guard от prompt injection и фильтр одиночных ценовых аномалий (`>80%` дешевле Steam). |
| **Многопоточный вишлист и журнал** | Проверка списка в `1–8` потоков (`×3` по умолчанию), `6`-часовое окно свежести, `↻ Заново`, янтарная подсветка fallback-строк и журнал на `10–500` записей. |
| **Профили LLM и перенос настроек** | Именованные профили LLM, умные ретраи `HTTP 429`/`503`, очистка `<think>`-блоков, атомарный экспорт/импорт конфигурации в JSON (с ключами или без). |
| **Безопасность локального сервиса** | Биндинг на `127.0.0.1`, проверка `Host`, `(scheme, host, port)` в `Origin`, `X-SDH-Client: 1`, изоляция API-ключей по origin и SSRF-фильтр с поддержкой VPN Fake-IP. |

---

## Быстрый старт

### Вариант 1: Готовый Rust `.exe` из Releases (рекомендуется для Windows)

1. Скачайте **`steam-deal-hunter-v0.4.0-windows-x64.exe`** со страницы [Releases](https://github.com/Artemedi/steam-deal-hunter/releases/latest).
2. Запустите:
   ```powershell
   .\steam-deal-hunter-v0.4.0-windows-x64.exe --host 127.0.0.1 --port 8765
   ```
   При занятом порте `8765` приложение автоматически подберёт свободный порт (если `--port` не задан явно). База сохраняется в `data/deal_hunter.db`, логи — в `log/YYYY-MM-DD.log`.

### Вариант 2: Сборка Rust из исходников

```powershell
cargo build --release
.\target\release\steam-deal-hunter.exe --self-test --no-open
.\target\release\steam-deal-hunter.exe --host 127.0.0.1 --port 8765
```

### Вариант 3: Python 3.11+ (`uv` или `start.bat` / `start.sh`)

```bash
git clone https://github.com/Artemedi/steam-deal-hunter.git
cd steam-deal-hunter
uv sync
uv run python run.py --host 127.0.0.1 --port 8765
```

---

## LLM-провайдеры и профили

Без API-ключа сервис полностью работоспособен — используется локальный детерминированный фильтр. Для точной классификации шумных маркетплейсов подключите любой OpenAI-совместимый провайдер во вкладке **«5. ИИ и Steam API»**:

| Провайдер | Ключ API | Особенности |
| :--- | :---: | :--- |
| **OpenRouter** | Нужен | Каталог бесплатных моделей и опциональная блокировка платных (`:free`). |
| **Groq / Cerebras** | Нужен | Сверхбыстрый батч-анализ карточек. |
| **DeepSeek / OpenAI / Gemini / Mistral / Together** | Нужен | Встроенные пресеты `Base URL`, автоочистка `<think>...</think>`. |
| **Ollama / LM Studio** | Не нужен | Локальная работа на `127.0.0.1` без передачи данных во внешнюю сеть. |
| **Свой OpenAI-совместимый URL** | Опционально | Любой шлюз с ретраями при `HTTP 429` и `HTTP 503`. |

---

## Разработка и тесты

<details>
<summary><strong>Горячие клавиши интерфейса</strong></summary>

| Клавиша | Действие |
| :--- | :--- |
| `/` | Перейти к поиску и установить фокус в поле ввода |
| `Ctrl + K` / `⌘ + K` | Открыть командную палитру |
| `1` – `5` | Переключение разделов (`Поиск`, `Вишлист`, `Аккаунты`, `Площадки`, `ИИ и Steam API`) |
| `Esc` | Закрыть модальное окно или командную палитру |

</details>

<details>
<summary><strong>Сборка UI, тесты Python и Rust</strong></summary>

```powershell
# Пересборка общего фронтенда в ui_dist/
cd frontend && npm ci && npm run build && cd ..

# Python
uv run pytest -q
uv run python run.py --self-test --no-open

# Rust
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo test --doc
cargo build --release
.\target\release\steam-deal-hunter.exe --self-test --no-open
```

</details>

---

## Документация

- [docs/index.html](docs/index.html) — автономная zero-build лендинг-страница документации в стиле **Editorial Price Terminal** (`/pet-html-ui`, тёмная и светлая темы, lightbox скриншотов).
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — архитектура обоих движков (Rust + Python), пайплайн поиска, SQLite WAL, логирование и безопасность.
- [docs/CUSTOM_STORES.md](docs/CUSTOM_STORES.md) — руководство по добавлению своих торговых площадок через ИИ-инспектор, HTML CSS-селекторы или JSON API.
- [CHANGELOG.md](CHANGELOG.md) — полная история релизов `v0.2.0` → `v0.4.0`.
