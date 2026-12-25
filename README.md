<div align="center">

<br />

<h1>Steam Deal Hunter</h1>

<p>
  <strong>Локальный терминал поиска и мультирегионального арбитража цен на игры и DLC в Steam</strong><br />
  Официальные витрины Steam (RU · KZ · UA · US) + маркетплейсы ключей и гифтов + гибридный ИИ-фильтр мусора
</p>

<p>
  <a href="https://github.com/Artemedi/steam-deal-hunter/releases/latest">
    <img src="https://img.shields.io/badge/release-v0.3.5-38b2d0?style=flat-square&labelColor=0c1117" alt="Release v0.3.5" />
  </a>
  <img src="https://img.shields.io/badge/Python-3.11%2B-45b899?style=flat-square&labelColor=0c1117" alt="Python 3.11+" />
  <img src="https://img.shields.io/badge/FastAPI-SQLite%20WAL-38b2d0?style=flat-square&labelColor=0c1117" alt="FastAPI + SQLite" />
  <img src="https://img.shields.io/badge/UI-Svelte%205%20%2B%20Tailwind%20v4-dfa64b?style=flat-square&labelColor=0c1117" alt="Svelte 5 + Tailwind v4" />
  <img src="https://img.shields.io/badge/LLM-OpenRouter%20%7C%20Ollama%20%7C%20OpenAI--compat-45b899?style=flat-square&labelColor=0c1117" alt="OpenAI-compatible LLM" />
</p>

<p>
  <a href="#-быстрый-старт">Быстрый старт</a> ·
  <a href="#-интерфейс-в-работе">Скриншоты</a> ·
  <a href="#-ключевые-возможности">Возможности</a> ·
  <a href="#-llm-провайдеры">LLM-провайдеры</a> ·
  <a href="docs/ARCHITECTURE.md">Архитектура</a> ·
  <a href="docs/CUSTOM_STORES.md">Свои площадки</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/light-theme.png" />
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/hero-search.png" />
  <img src="docs/screenshots/hero-search.png" alt="Steam Deal Hunter v0.3.0 — Editorial Price Terminal" width="100%" />
</picture>

<sub><i>Адаптивная витрина вердиктов, 2-колоночная шкала выгоды, переключаемые курсы ЦБ РФ (1 / 100 ед.) и панель настройки палитры в левом сайдбаре.</i></sub>

</div>

<br />

## Зачем нужен этот проект

Покупать игры и DLC в Steam через сторонние площадки сложно из-за «серого» шума: вперемешку с нормальными ключами и гифтами идут оффлайн-аккаунты, аренда, смена региона, пустые DLC и жёсткие региональные ограничения (`CIS без РФ`, `Только КЗ`, `Global excl. RU`). При этом официальные региональные цены в Steam (РФ, Казахстан, Украина, США) часто меняются на распродажах и пересчитываются в разных валютах.

**Steam Deal Hunter** запускается локально на `http://127.0.0.1:8765` и решает задачу за один запрос:
1. **Нормализует название игры/DLC** (убирает расхождения из-за дефисов, двоеточий и кавычек — например, `Against the Storm - Keepers of the Stone` и `Against the Storm Keepers of the Stone` дают одинаковую выдачу).
2. **Параллельно опрашивает официальный Steam и маркетплейсы** (`Plati.Market`, `Ростелеком Игры`, `Steampay`, `iWillPlay`, `GGSel`, `Keysforgamers` + любые ваши магазины).
3. **Прогоняет гибридный отсев мусора**: быстрый детерминированный `prefilter` + один батч-запрос к выбранной LLM (или полностью локальный режим без API-ключа).
4. **Показывает честное сравнение с официальным Steam** в рублях по актуальным курсам ЦБ РФ — с явным курсом за `1` и `100` единиц иностранной валюты.

---

## Интерфейс в работе

Интерфейс построен в редакционной эстетике **Editorial Price Terminal** на ядре **Svelte 5 (Runes) + Tailwind CSS v4** — с мягкой сланцево-циановой палитрой без кислотных цветов, табличными цифрами (`tabular-nums`), плавными View Transitions и живой настройкой цветов прямо в сайдбаре.

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/steam-regions-fx.png">
        <img src="docs/screenshots/steam-regions-fx.png" alt="Регионы Steam, курсы ЦБ РФ и палитра" width="100%" />
      </a>
      <br />
      <strong>Регионы Steam, курсы ЦБ РФ и живая палитра</strong><br />
      <sub>Явный курс за <code>1</code> и <code>100</code> единиц валюты внутри каждой региональной карточки (<code>RU</code>, <code>KZ</code>, <code>UA</code>, <code>US</code>), плюс 4 квадрата настройки палитры (<code>Фон</code>, <code>Акцент</code>, <code>Выгода</code>, <code>Эталон</code>) с 12 приглушёнными оттенками и готовыми пресетами.</sub>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/stores-llm-inspector.png">
        <img src="docs/screenshots/stores-llm-inspector.png" alt="ИИ-анализатор новых торговых площадок" width="100%" />
      </a>
      <br />
      <strong>Конструктор площадок + ИИ-инспектор страниц</strong><br />
      <sub>Вставьте ссылку на поиск любого магазина — встроенная SSRF-защищённая прослойка прочитает HTML/JSON, очистит DOM и с помощью LLM автоматически подберёт CSS-селекторы или JSON-поля с живой проверкой парсинга.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/wishlist-library.png">
        <img src="docs/screenshots/wishlist-library.png" alt="Вишлист Steam и журнал проверок" width="100%" />
      </a>
      <br />
      <strong>Вишлист, библиотека Steam и журнал проверок</strong><br />
      <sub>Импорт вишлиста и синхронизация купленных игр Steam (подсветка уже имеющихся в библиотеке), целевые цены в рублях, фильтрация, сортировка по выгоде и пакетный мониторинг с кнопкой остановки.</sub>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/light-theme.png">
        <img src="docs/screenshots/light-theme.png" alt="Светлая тема Editorial" width="100%" />
      </a>
      <br />
      <strong>Тёмная и светлая темы (отдельные палитры)</strong><br />
      <sub>Тёмная сланцевая тема по умолчанию и мягкая светлая тема «Холодная бумага». Пользовательские цвета из палитры сохраняются независимо для каждой темы в <code>localStorage</code>.</sub>
    </td>
  </tr>
</table>

---

## Ключевые возможности

| Модуль | Что умеет |
| :--- | :--- |
| **Адаптивная витрина и «Шкала выгоды»** | Показывает только реальные карточки без пустых заглушек (`2–4` карточки одинаковой высоты). 2-колоночная шкала выгоды наглядно сравнивает маркетплейсы с региональными ценами Steam относительно эталонной засечки вашего аккаунта. |
| **Мультивалютный FX-виджет (ЦБ РФ)** | Переключаемые валюты (`KZT`, `UAH`, `USD`, `EUR`, `TRY`) в левом сайдбаре с автоподстройкой под активный аккаунт Steam, расчётом за `1` и `100` единиц валюты (для дробных курсов `< 1 ₽`) и встроенным мини-калькулятором. |
| **Гибридный матчинг + DLC** | Жёсткий детерминированный `prefilter` отсекает оффлайн-аккаунты, аренду, консоли и неверные сиквелы (`Yakuza 0` vs `Yakuza 6`, `F1 2024` vs `F1 2023`), а LLM в одном батч-запросе размечает регионы, типы доставки (`key`/`gift`) и выгодные `Deluxe / GOTY` издания (до `+15%`). Поддерживает целевой поиск отдельных DLC. |
| **ИИ-инспектор площадок** | Добавление любых HTML-магазинов и JSON API (`{query}`-шаблон) через встроенную прослойку чтения веб-страниц (с защитой от SSRF, опциональным `r.jina.ai` fallback для SPA и ручной вставкой HTML/JSON). Подробнее — в [docs/CUSTOM_STORES.md](docs/CUSTOM_STORES.md). |
| **Несколько аккаунтов Steam** | Профили под разные регионы (`RU`, `KZ`, `UA`, `CIS`, `TR`, `AR`, `US`, `EU`, `Global`) с индивидуальной валютой, разрешениями на гифты/ключи и привязкой SteamID для синхронизации библиотеки. |
| **Палитра интерфейса** | 4 цветовых слота (`Фон`, `Акцент`, `Выгода`, `Эталон`), 12 подобранных неагрессивных оттенков на слот, кнопка **«Приглушить»** (HSL-нормализация произвольного цвета) и 4 готовых сочетания (`Сланец`, `Обсидиан`, `Шалфей`, `Индиго`). |
| **Безопасность и приватность** | Сервис слушает только `127.0.0.1`, проверяет `Host`/`Origin` и заголовок `X-SDH-Client` (защита от DNS rebinding и CSRF), хранит ключи локально в SQLite (`WAL`-режим) и никогда не отправляет API-ключи на сторонние домены. |

---

## Быстрый старт

### Вариант 1: Portable-сборка из Releases (рекомендуется)

Подходит для **Windows**, **Linux** и **macOS** без ручной настройки проекта:

1. Скачайте **`steam-deal-hunter-portable.zip`** со страницы [Releases](https://github.com/Artemedi/steam-deal-hunter/releases/latest) и распакуйте в любую папку.
2. Запустите сервис:
   - **Windows:** двойной клик по `start.bat` (или `start.bat --port 8766` в терминале).
   - **Linux / macOS:** `./start.sh` (или `./start.sh --port 8766`).
3. Скрипт сам использует `uv` (если установлен) либо создаст изолированное `.venv` через Python 3.11+ и автоматически откроет браузер на `http://127.0.0.1:8765`.
4. Все данные сохраняются локально в `data/deal_hunter.db`.

### Вариант 2: Запуск из исходников (`uv`)

```bash
git clone https://github.com/Artemedi/steam-deal-hunter.git
cd steam-deal-hunter
uv sync
uv run python run.py
```

Полезные флаги запуска:

```bash
uv run python run.py --host 127.0.0.1 --port 8765 --no-open   # запуск без автооткрытия браузера
uv run python run.py --self-test --no-open                    # проверка БД, статики, коннекторов и TLS CA
```

---

## LLM-провайдеры

Без API-ключа сервис полностью работоспособен (работает детерминированный матчер `rapidfuzz` + правила). Для максимальной точности фильтрации на шумных маркетплейсах (`Plati.Market`, `GGSel`) и автоанализа новых площадок подключите любой OpenAI-совместимый провайдер во вкладке **«5 ИИ и Steam API»**:

| Провайдер | Ключ API | Особенности |
| :--- | :---: | :--- |
| **OpenRouter** | Нужен | Встроенная кнопка **«Загрузить `:free` модели»** и fallback-цепочка бесплатных моделей (по умолчанию `nvidia/nemotron-3.5-super-vl:free`). |
| **Groq / Cerebras** | Нужен | Минимальная задержка батч-классификации. |
| **DeepSeek / OpenAI / Gemini / Mistral / Together** | Нужен | Пресеты `base_url` и моделей уже встроены. |
| **Ollama / LM Studio** | Не нужен | Полностью локальный инференс на `127.0.0.1` без отправки данных наружу. |
| **Свой Base URL** | Опционально | Любой корпоративный или self-hosted OpenAI-совместимый шлюз. |

---

## Горячие клавиши и разработка

<details>
<summary><strong>Горячие клавиши интерфейса</strong></summary>

| Клавиша | Действие |
| :--- | :--- |
| `/` | Перейти к поиску и установить фокус в строку ввода |
| `Ctrl + K` / `⌘ + K` | Открыть командную палитру (быстрая навигация и смена аккаунта/темы) |
| `1` – `5` | Мгновенное переключение разделов (`Поиск`, `Вишлист`, `Аккаунты`, `Площадки`, `ИИ и Steam API`) |
| `Esc` | Закрыть открытое модальное окно или командную палитру |

</details>

<details>
<summary><strong>Сборка фронтенда (Svelte 5 + Tailwind v4) и запуск автотестов</strong></summary>

Собранный UI уже включён в `src/deal_hunter/static/`, поэтому Node.js нужен **только** при разработке фронтенда:

```powershell
# Пересборка фронтенда в src/deal_hunter/static/
cd frontend
npm ci
npm run build
cd ..

# Полный прогон тестов и самопроверки бэкенда
uv run pytest -v
uv run python run.py --self-test --no-open
```

</details>

---

## Документация

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — архитектура бэкенда и фронтенда, пайплайн поиска и матчинга, схема безопасности и база данных.
- [docs/CUSTOM_STORES.md](docs/CUSTOM_STORES.md) — пошаговое руководство по добавлению новых торговых площадок через ИИ-инспектор, CSS-селекторы или JSON API.
- [CHANGELOG.md](CHANGELOG.md) — история релизов и ключевых изменений.
