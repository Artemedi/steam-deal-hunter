<div align="center">

<h1>Steam Deal Hunter</h1>

<p>
  <strong>Поиск самых дешёвых ключей, гифтов и региональных цен Steam — без мусора и регистрации</strong><br />
  Работает локально и сразу из коробки: API-ключи и нейросети не нужны.
</p>

<p>
  <a href="https://github.com/Artemedi/steam-deal-hunter/releases/latest">
    <img src="https://img.shields.io/badge/release-v0.4.0-38b2d0?style=flat-square&labelColor=0c1117" alt="Release v0.4.0" />
  </a>
  <img src="https://img.shields.io/badge/single-.exe%20(6.8%20MB)-45b899?style=flat-square&labelColor=0c1117" alt="Single .exe" />
  <img src="https://img.shields.io/badge/Python-3.11%2B%20optional-dfa64b?style=flat-square&labelColor=0c1117" alt="Python optional" />
</p>

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/light-theme.png" />
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/hero-search.png" />
  <img src="docs/screenshots/hero-search.png" alt="Steam Deal Hunter" width="100%" />
</picture>

</div>

## Быстрый старт

**Windows (проще всего):** скачайте `steam-deal-hunter-v0.4.0-windows-x64.exe` из [Releases](https://github.com/Artemedi/steam-deal-hunter/releases/latest) и запустите — откроется `http://127.0.0.1:8765`. Если порт занят, приложение само выберет свободный.

<details>
<summary><strong>Linux / macOS / Python / сборка из исходников</strong></summary>

- **Linux / macOS:** скачайте архив под вашу платформу из [Releases](https://github.com/Artemedi/steam-deal-hunter/releases/latest) или запустите `./start.sh`.
- **Из исходников (Python 3.11+):**
  ```bash
  git clone https://github.com/Artemedi/steam-deal-hunter.git
  cd steam-deal-hunter
  uv sync
  uv run python run.py
  ```
- **Из исходников (Rust):**
  ```bash
  cargo build --release
  ./target/release/steam-deal-hunter
  ```

Данные хранятся локально в `data/deal_hunter.db`, логи — в `log/YYYY-MM-DD.log`.

</details>

## Что умеет

- Сравнивает официальные цены Steam (**RU · KZ · UA · US**) в рублях по курсам ЦБ РФ.
- Показывает исторический минимум цены (Augmented Steam) и ссылку на SteamDB.
- Ищет предложения на встроенных площадках (`Plati.Market`, `Steampay`, `Ростелеком Игры`, `iWillPlay`, `GGSel`, `KeysForGamers`) и отсеивает оффлайн-аккаунты, аренду, чужие сиквелы и неподходящие регионы.
- Отмечает дополнения отдельной меткой **DLC** и опускает их ниже базовой игры, чтобы дешёвое DLC не перебивало поиск.
- Проверяет вишлист и библиотеку Steam пачкой, позволяет удалять лишние магазины (кроме `Steam Store`) и подключать свои.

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

Репозиторий содержит два равноценных движка (**Rust / Axum** и **Python / FastAPI**) с общим фронтендом `ui_dist/`. Таблица бенчмарков `Rust vs Python` перенесена в [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

```bash
# UI
cd frontend && npm ci && npm run build && cd ..

# Python
uv run pytest -q
uv run python run.py --self-test --no-open

# Rust
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo test --doc
```

</details>

## Документация

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — устройство движков (Rust + Python), бенчмарки и безопасность.
- [docs/CUSTOM_STORES.md](docs/CUSTOM_STORES.md) — как подключить свой магазин.
- [CHANGELOG.md](CHANGELOG.md) — история изменений.
