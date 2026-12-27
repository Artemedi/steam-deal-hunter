from __future__ import annotations

import asyncio
import contextlib
import logging
import os
import re
import sys
import time
from pathlib import Path
from typing import Any
from urllib.parse import urlparse, urlsplit

from fastapi import FastAPI, HTTPException, Query, Request
from fastapi.responses import FileResponse, JSONResponse
from fastapi.staticfiles import StaticFiles
from pydantic import BaseModel, Field

from deal_hunter.collectors.page_reader import UnsafeStoreUrlError, validate_public_http_url
from deal_hunter.collectors.steam_profile import SteamProfileError
from deal_hunter.db import Database, SEED_STORES
from deal_hunter.fx import FxConverter
from deal_hunter.logging_setup import DailyDateFileHandler, ensure_uvicorn_file_logging, setup_logging
from deal_hunter.matchers.openrouter import OpenRouterClient
from deal_hunter.models import (
    AppSettingsUpdate,
    LlmProfileCreate,
    SearchRequest,
    SteamAccount,
    StoreConfig,
    WishlistItem,
)
from deal_hunter.service import DealHunterService

logger = logging.getLogger("deal_hunter.app")

IS_FROZEN = getattr(sys, "frozen", False)
PACKAGE_DIR = Path(__file__).resolve().parent
PROJECT_ROOT = PACKAGE_DIR.parent.parent

if IS_FROZEN:
    BUNDLE_DIR = Path(getattr(sys, "_MEIPASS"))
    STATIC_DIR = BUNDLE_DIR / "deal_hunter" / "static"
    DEFAULT_DB_PATH = Path(sys.executable).resolve().parent / "data" / "deal_hunter.db"
else:
    _ui_dist = PROJECT_ROOT / "ui_dist"
    STATIC_DIR = _ui_dist if (_ui_dist / "index.html").exists() else (PACKAGE_DIR / "static")
    _env_db = os.environ.get("DEAL_HUNTER_DB_PATH", "").strip()
    if _env_db:
        DEFAULT_DB_PATH = Path(_env_db).resolve()
    elif "site-packages" in PACKAGE_DIR.parts:
        DEFAULT_DB_PATH = Path.cwd().resolve() / "data" / "deal_hunter.db"
    else:
        DEFAULT_DB_PATH = PROJECT_ROOT / "data" / "deal_hunter.db"

_CYR_MAP = str.maketrans(
    {
        "а": "a", "б": "b", "в": "v", "г": "g", "д": "d", "е": "e", "ё": "e",
        "ж": "zh", "з": "z", "и": "i", "й": "y", "к": "k", "л": "l", "м": "m",
        "н": "n", "о": "o", "п": "p", "р": "r", "с": "s", "т": "t", "у": "u",
        "ф": "f", "х": "kh", "ц": "ts", "ч": "ch", "ш": "sh", "щ": "shch",
        "ъ": "", "ы": "y", "ь": "", "э": "e", "ю": "yu", "я": "ya",
    }
)


def slugify_store_id(raw: str) -> str:
    translit = (raw or "").strip().lower().translate(_CYR_MAP)
    slug = re.sub(r"[^a-z0-9_]+", "_", translit).strip("_")
    return slug[:40] or "custom_store"


def _same_url_origin(a: str, b: str) -> bool:
    pa = urlparse((a or "").strip().rstrip("/"))
    pb = urlparse((b or "").strip().rstrip("/"))
    return (pa.scheme.lower(), (pa.hostname or "").lower(), pa.port) == (
        pb.scheme.lower(),
        (pb.hostname or "").lower(),
        pb.port,
    )


class OpenRouterTestRequest(BaseModel):
    api_key: str | None = None
    api_base_url: str | None = None
    model: str | None = None
    free_only: bool | None = None


class LlmModelsRequest(BaseModel):
    api_key: str | None = None
    api_base_url: str | None = None
    free_only: bool | None = None


class StoreTestRequest(BaseModel):
    store: StoreConfig
    query: str = "Terraria"


class StoreAnalyzeRequest(BaseModel):
    url: str = Field(default="", max_length=2048)
    query: str = Field(default="Terraria", max_length=200)
    raw_content: str | None = Field(default=None, max_length=2_500_000)
    use_reader_fallback: bool = False


class ConfigImportRequest(BaseModel):
    config: dict
    import_keys: bool = True


class WishlistBatchCheckRequest(BaseModel):
    item_ids: list[int] = Field(default_factory=list)
    matcher_mode: str | None = None


def _parse_stable_semver(raw: str) -> tuple[int, int, int] | None:
    s = raw.strip().lstrip("vV").split("+", 1)[0]
    if "-" in s:
        return None
    parts = s.split(".")
    if len(parts) not in (2, 3):
        return None
    try:
        major = int(parts[0])
        minor = int(parts[1])
        patch = int(parts[2]) if len(parts) == 3 else 0
    except ValueError:
        return None
    return (major, minor, patch)


def _sanitize_release_url(raw: str | None) -> str:
    fallback = "https://github.com/Artemedi/steam-deal-hunter/releases"
    if not raw or not isinstance(raw, str):
        return fallback
    p = urlsplit(raw.strip())
    if (
        p.scheme == "https"
        and (p.hostname or "").lower() == "github.com"
        and p.path.lower().startswith("/artemedi/steam-deal-hunter/")
    ):
        return raw.strip()
    return fallback


def create_app(
    db_path: Path | None = None,
    openrouter_client: OpenRouterClient | None = None,
    fx_converter: FxConverter | None = None,
    allowed_hosts: set[str] | None = None,
    log_dir: Path | None = None,
    enable_update_checker: bool = False,
) -> FastAPI:
    if log_dir is not None:
        setup_logging(log_dir=log_dir, attach_uvicorn=True)
    elif db_path is None and not any(
        isinstance(h, DailyDateFileHandler) for h in logging.getLogger("deal_hunter").handlers
    ):
        # Ensure reload worker processes also initialize daily file logging
        setup_logging(attach_uvicorn=True)

    app_version = "0.5.3"
    update_status: dict[str, Any] = {
        "current_version": app_version,
        "latest_version": None,
        "update_available": False,
        "release_url": None,
        "release_name": None,
        "checked_at": None,
    }

    async def _poll_github_releases_loop() -> None:
        import datetime as _dt
        import httpx as _httpx

        api_url = "https://api.github.com/repos/Artemedi/steam-deal-hunter/releases/latest"
        while True:
            try:
                async with _httpx.AsyncClient(
                    timeout=5.0,
                    headers={
                        "User-Agent": f"steam-deal-hunter/{app_version}",
                        "Accept": "application/vnd.github+json",
                    },
                ) as client:
                    resp = await client.get(api_url)
                    if resp.status_code == 200 and len(resp.content) <= 256 * 1024:
                        data = resp.json()
                        if not data.get("draft") and not data.get("prerelease"):
                            tag = str(data.get("tag_name") or "").strip()
                            cur_t = _parse_stable_semver(app_version)
                            lat_t = _parse_stable_semver(tag)
                            if tag and cur_t and lat_t:
                                avail = lat_t > cur_t
                                update_status.update(
                                    {
                                        "latest_version": tag.lstrip("vV"),
                                        "update_available": avail,
                                        "release_url": _sanitize_release_url(data.get("html_url")) if avail else None,
                                        "release_name": (str(data.get("name") or "").strip() or None),
                                        "checked_at": _dt.datetime.now(_dt.timezone.utc).isoformat(),
                                    }
                                )
            except Exception as exc:
                logger.debug("Update check skipped: %s", exc)
            await asyncio.sleep(3600)

    @contextlib.asynccontextmanager
    async def _lifespan(_app: FastAPI):
        ensure_uvicorn_file_logging()
        task = None
        if enable_update_checker:
            task = asyncio.create_task(_poll_github_releases_loop())
        try:
            yield
        finally:
            if task is not None:
                task.cancel()
                with contextlib.suppress(asyncio.CancelledError):
                    await task

    app = FastAPI(title="Steam Deal Hunter", version=app_version, lifespan=_lifespan)
    db = Database(db_path or DEFAULT_DB_PATH)
    or_client = openrouter_client or OpenRouterClient()
    fx = fx_converter or FxConverter()
    service = DealHunterService(db=db, openrouter=or_client, fx=fx)
    logger.debug("App initialized (db=%s)", db.db_path)

    app.state.db = db
    app.state.service = service
    app.state.openrouter = or_client

    trusted_hosts = {
        "127.0.0.1",
        "localhost",
        "::1",
        "[::1]",
        "test",
        "testserver",
    }
    env_hosts = os.environ.get("SDH_ALLOWED_HOSTS", "").strip()
    if env_hosts:
        for h in env_hosts.split(","):
            h_clean = h.strip().lower().strip("[]")
            if h_clean:
                trusted_hosts.add(h_clean)
    if allowed_hosts:
        trusted_hosts |= {h.strip().lower() for h in allowed_hosts if h.strip()}

    @app.middleware("http")
    async def localhost_security_guard(request: Request, call_next):
        req_t0 = time.perf_counter()
        # 1. Host header validation against DNS Rebinding
        raw_host = (request.headers.get("host") or "").strip().lower()
        if not raw_host and request.url.path.startswith("/api/"):
            logger.warning("Blocked %s %s: missing Host header", request.method, request.url.path)
            return JSONResponse(status_code=421, content={"detail": "Отсутствует заголовок Host."})
        try:
            _hp = urlparse(f"http://{raw_host}") if raw_host else None
            req_parsed_host = (_hp.hostname or "").lower().rstrip(".") if _hp else ""
            req_port = _hp.port if _hp else None
        except ValueError:
            logger.warning("Blocked %s %s: malformed Host header", request.method, request.url.path)
            return JSONResponse(status_code=421, content={"detail": "Некорректный заголовок Host."})
        if raw_host and "*" not in trusted_hosts and req_parsed_host not in trusted_hosts:
            logger.warning("Blocked %s %s: untrusted Host '%s'", request.method, request.url.path, req_parsed_host)
            return JSONResponse(
                status_code=421,
                content={"detail": f"Недоверенный заголовок Host ('{req_parsed_host}'). Доступ отклонён (защита от DNS Rebinding)."},
            )

        # 2. Cross-Origin / CSRF guard on /api/*
        if request.url.path.startswith("/api/"):
            sec_site = (request.headers.get("sec-fetch-site") or "").strip().lower()
            if sec_site == "cross-site":
                logger.warning("Blocked %s %s: Sec-Fetch-Site=cross-site", request.method, request.url.path)
                return JSONResponse(
                    status_code=403,
                    content={"detail": "Межсайтовый запрос к локальному API заблокирован (Sec-Fetch-Site)."},
                )
            origin = (request.headers.get("origin") or "").strip()
            if origin:
                if origin.lower() == "null":
                    logger.warning("Blocked %s %s: Origin=null", request.method, request.url.path)
                    return JSONResponse(status_code=403, content={"detail": "Запрос с Origin: null заблокирован."})
                try:
                    po = urlparse(origin)
                    origin_host = (po.hostname or "").lower().rstrip(".")
                    origin_port = po.port
                    origin_scheme = po.scheme.lower()
                except ValueError:
                    logger.warning("Blocked %s %s: malformed Origin", request.method, request.url.path)
                    return JSONResponse(status_code=403, content={"detail": "Некорректный заголовок Origin."})
                if "*" not in trusted_hosts and (
                    origin_host not in trusted_hosts
                    or (raw_host and (origin_host != req_parsed_host or origin_port != req_port))
                    or origin_scheme not in ("http", "https")
                ):
                    logger.warning("Blocked %s %s: external Origin '%s'", request.method, request.url.path, origin)
                    return JSONResponse(
                        status_code=403,
                        content={"detail": f"Запрос с внешнего Origin ('{origin}') заблокирован."},
                    )

            is_mutating = request.method.upper() in ("POST", "PUT", "DELETE", "PATCH")
            is_export = request.url.path == "/api/settings/export"
            if (is_mutating or is_export) and request.headers.get("x-sdh-client") != "1":
                logger.warning("Blocked %s %s: missing X-SDH-Client header", request.method, request.url.path)
                return JSONResponse(
                    status_code=403,
                    content={"detail": "Отсутствует обязательный защитный заголовок X-SDH-Client."},
                )

        try:
            response = await call_next(request)
        except Exception:
            elapsed_ms = (time.perf_counter() - req_t0) * 1000.0
            logger.exception("Unhandled exception on %s %s (%.1f ms)", request.method, request.url.path, elapsed_ms)
            raise

        elapsed_ms = (time.perf_counter() - req_t0) * 1000.0
        if request.url.path.startswith("/api/"):
            if response.status_code >= 500:
                logger.error("API %s %s -> %s (%.1f ms)", request.method, request.url.path, response.status_code, elapsed_ms)
            elif response.status_code >= 400:
                logger.warning("API %s %s -> %s (%.1f ms)", request.method, request.url.path, response.status_code, elapsed_ms)
            else:
                logger.debug("API %s %s -> %s (%.1f ms)", request.method, request.url.path, response.status_code, elapsed_ms)
        return response

    app.mount("/static", StaticFiles(directory=str(STATIC_DIR), check_dir=False), name="static")

    @app.get("/")
    async def index():
        idx = STATIC_DIR / "index.html"
        if not idx.exists():
            raise HTTPException(status_code=503, detail="Статический фронтенд не собран (выполните npm run build в frontend/).")
        return FileResponse(idx)

    @app.get("/api/bootstrap")
    async def bootstrap():
        rates, fx_source = await fx.get_rates()
        return {
            "version": app.version,
            "update_status": dict(update_status),
            "settings": db.get_public_settings().model_dump(),
            "accounts": [a.model_dump() for a in db.list_accounts()],
            "stores": [s.model_dump() for s in db.list_stores()],
            "wishlist": [w.model_dump() for w in db.list_wishlist()],
            "history": [h.model_dump() for h in db.list_history()],
            "llm_profiles": [p.model_dump() for p in db.list_llm_profiles()],
            "fx_rates": rates,
            "fx_source": fx_source,
        }

    @app.get("/api/update-status")
    async def get_update_status():
        return dict(update_status)

    # ---------- Settings & OpenRouter ----------
    @app.get("/api/settings")
    async def get_settings():
        return db.get_public_settings()

    @app.put("/api/settings")
    async def update_settings(upd: AppSettingsUpdate):
        try:
            return db.update_settings(upd)
        except ValueError as exc:
            raise HTTPException(status_code=400, detail=str(exc))

    @app.get("/api/settings/export")
    async def export_settings(include_keys: bool = Query(default=False)):
        data = db.export_config(include_keys=include_keys)
        filename = "steam-deal-hunter-config-with-keys.json" if include_keys else "steam-deal-hunter-config.json"
        return JSONResponse(
            content=data,
            headers={
                "Content-Disposition": f'attachment; filename="{filename}"',
                "Cache-Control": "no-store",
            },
        )

    @app.post("/api/settings/import")
    async def import_settings(req: ConfigImportRequest):
        try:
            summary = db.import_config(req.config, import_keys=req.import_keys)
        except ValueError as exc:
            raise HTTPException(status_code=400, detail=str(exc))
        except Exception as exc:
            raise HTTPException(status_code=400, detail=f"Ошибка разбора конфигурации: {exc}")
        return {
            **summary,
            "settings": db.get_public_settings().model_dump(),
            "accounts": [a.model_dump() for a in db.list_accounts()],
            "stores": [s.model_dump() for s in db.list_stores()],
            "llm_profiles": [p.model_dump() for p in db.list_llm_profiles()],
        }

    # ---------- LLM Profiles ----------
    @app.get("/api/llm/profiles")
    async def list_llm_profiles():
        return [p.model_dump() for p in db.list_llm_profiles()]

    @app.post("/api/llm/profiles")
    async def save_llm_profile(prof: LlmProfileCreate):
        try:
            saved = db.save_llm_profile(prof)
            logger.info("Saved LLM profile %r (provider=%s, model=%s)", saved.name, saved.api_provider, saved.model)
            return saved.model_dump()
        except (UnsafeStoreUrlError, ValueError) as exc:
            raise HTTPException(status_code=400, detail=str(exc))

    @app.post("/api/llm/profiles/{profile_id}/activate")
    async def activate_llm_profile(profile_id: int):
        updated = db.activate_llm_profile(profile_id)
        if not updated:
            raise HTTPException(status_code=404, detail="Профиль LLM не найден.")
        logger.info("Activated LLM profile id=%s (provider=%s, model=%s)", profile_id, updated.api_provider, updated.model)
        return updated.model_dump()

    @app.delete("/api/llm/profiles/{profile_id}")
    async def delete_llm_profile(profile_id: int):
        if not db.delete_llm_profile(profile_id):
            raise HTTPException(status_code=404, detail="Профиль LLM не найден.")
        logger.info("Deleted LLM profile id=%s", profile_id)
        return {"ok": True}

    @app.get("/api/openrouter/models")
    async def list_openrouter_models(
        free_only: bool = Query(default=True),
    ):
        raw = db.get_raw_settings()
        eff_base = raw["api_base_url"].strip()
        try:
            models = await or_client.list_models(
                free_only=free_only,
                base_url=eff_base,
                api_key=raw["api_key"],
            )
            return {"models": models, "count": len(models), "base_url": eff_base}
        except Exception as exc:
            raise HTTPException(status_code=502, detail=f"Не удалось загрузить модели ({eff_base}): {type(exc).__name__}")

    @app.post("/api/llm/models")
    async def list_llm_models_post(req: LlmModelsRequest):
        raw = db.get_raw_settings()
        eff_base = (req.api_base_url or raw["api_base_url"]).strip()
        try:
            eff_base = Database._validate_llm_base_url(eff_base)
        except (UnsafeStoreUrlError, ValueError) as exc:
            raise HTTPException(status_code=400, detail=str(exc))
        except Exception:
            raise HTTPException(status_code=400, detail="Некорректный Base URL провайдера LLM.")

        if req.api_key and req.api_key.strip():
            eff_key = req.api_key.strip()
        elif _same_url_origin(eff_base, raw["api_base_url"]):
            eff_key = raw["api_key"]
        else:
            eff_key = ""

        eff_free = req.free_only if req.free_only is not None else raw["free_only"]
        try:
            models = await or_client.list_models(
                free_only=eff_free,
                base_url=eff_base,
                api_key=eff_key,
            )
            return {"models": models, "count": len(models), "base_url": eff_base}
        except Exception as exc:
            raise HTTPException(status_code=502, detail=f"Не удалось загрузить модели ({eff_base}): {type(exc).__name__}")

    @app.post("/api/openrouter/test")
    async def test_openrouter(req: OpenRouterTestRequest):
        raw = db.get_raw_settings()
        base_url = req.api_base_url.strip() if req.api_base_url and req.api_base_url.strip() else raw["api_base_url"]
        try:
            base_url = Database._validate_llm_base_url(base_url)
        except (UnsafeStoreUrlError, ValueError) as exc:
            return {"ok": False, "error": str(exc)}
        except Exception:
            return {"ok": False, "error": "Некорректный Base URL провайдера LLM."}
        if req.api_key and req.api_key.strip():
            api_key = req.api_key.strip()
        elif _same_url_origin(base_url, raw["api_base_url"]):
            api_key = raw["api_key"]
        else:
            api_key = ""
        model = req.model.strip() if req.model and req.model.strip() else raw["model"]
        free_only = req.free_only if req.free_only is not None else raw["free_only"]
        return await or_client.test_connection(api_key=api_key, model=model, free_only=free_only, base_url=base_url)

    # ---------- Steam Accounts ----------
    @app.get("/api/accounts")
    async def list_accounts():
        return [a.model_dump() for a in db.list_accounts()]

    @app.post("/api/accounts")
    async def create_account(acc: SteamAccount):
        if not acc.name.strip():
            raise HTTPException(status_code=400, detail="Название аккаунта не может быть пустым.")
        return db.create_account(acc)

    @app.put("/api/accounts/{account_id}")
    async def update_account(account_id: int, acc: SteamAccount):
        if not acc.name.strip():
            raise HTTPException(status_code=400, detail="Название аккаунта не может быть пустым.")
        updated = db.update_account(account_id, acc)
        if not updated:
            raise HTTPException(status_code=404, detail="Аккаунт не найден.")
        return updated

    @app.delete("/api/accounts/{account_id}")
    async def delete_account(account_id: int):
        try:
            deleted = db.delete_account(account_id)
        except ValueError as exc:
            raise HTTPException(status_code=400, detail=str(exc))
        if not deleted:
            raise HTTPException(status_code=404, detail="Аккаунт не найден.")
        return {"ok": True}

    @app.post("/api/accounts/{account_id}/sync-library")
    async def sync_account_library(account_id: int):
        try:
            return await service.sync_account_library(account_id)
        except SteamProfileError as exc:
            raise HTTPException(status_code=400, detail=str(exc))
        except Exception as exc:
            raise HTTPException(status_code=502, detail=f"Ошибка синхронизации библиотеки Steam: {exc}")

    @app.post("/api/accounts/{account_id}/import-wishlist")
    async def import_account_wishlist(account_id: int):
        try:
            return await service.import_steam_wishlist(account_id)
        except SteamProfileError as exc:
            raise HTTPException(status_code=400, detail=str(exc))
        except Exception as exc:
            raise HTTPException(status_code=502, detail=f"Ошибка импорта вишлиста Steam: {exc}")

    # ---------- Stores ----------
    @app.get("/api/stores")
    async def list_stores():
        return [s.model_dump() for s in db.list_stores()]

    @app.post("/api/stores")
    async def create_store(store: StoreConfig):
        if not store.name.strip():
            raise HTTPException(status_code=400, detail="Название площадки обязательно.")
        store.is_builtin = False
        if store.kind not in ("custom_html", "custom_json"):
            store.kind = "custom_html"
        if not store.url_template.strip():
            raise HTTPException(status_code=400, detail="Для своей площадки нужен URL-шаблон поиска с {query}.")
        try:
            validate_public_http_url(store.url_template.replace("{query}", "Terraria"), resolve_dns=False)
        except (UnsafeStoreUrlError, ValueError) as exc:
            raise HTTPException(status_code=400, detail=str(exc))

        explicit_id = bool(store.id and store.id.strip())
        base_slug = slugify_store_id(store.id if explicit_id else store.name)
        existing = db.get_store(base_slug)
        builtin_ids = {s["id"] for s in SEED_STORES if s.get("is_builtin")}
        reserved = base_slug in builtin_ids
        if existing and existing.is_builtin:
            raise HTTPException(
                status_code=409,
                detail=f"Идентификатор '{base_slug}' зарезервирован встроенной площадкой '{existing.name}'.",
            )
        if reserved and explicit_id:
            raise HTTPException(
                status_code=409,
                detail=f"Идентификатор '{base_slug}' зарезервирован встроенной площадкой.",
            )
        if (existing or reserved) and not explicit_id:
            suffix = 2
            while (
                db.get_store(f"{base_slug}_{suffix}") is not None
                or f"{base_slug}_{suffix}" in builtin_ids
            ):
                suffix += 1
            base_slug = f"{base_slug}_{suffix}"
        elif existing and explicit_id:
            raise HTTPException(
                status_code=409,
                detail=f"Площадка с идентификатором '{base_slug}' уже существует.",
            )
        store.id = base_slug
        return db.upsert_store(store)

    @app.put("/api/stores/{store_id}")
    async def update_store(store_id: str, store: StoreConfig):
        existing = db.get_store(store_id)
        if not existing:
            raise HTTPException(status_code=404, detail="Площадка не найдена.")
        store.id = existing.id
        store.is_builtin = existing.is_builtin
        if existing.is_builtin:
            store.kind = existing.kind
        else:
            if store.kind not in ("custom_html", "custom_json"):
                raise HTTPException(
                    status_code=400,
                    detail="Для пользовательской площадки допустимы только типы custom_html или custom_json.",
                )
            if not store.url_template.strip():
                raise HTTPException(status_code=400, detail="Для своей площадки нужен URL-шаблон поиска с {query}.")
            try:
                validate_public_http_url(store.url_template.replace("{query}", "Terraria"), resolve_dns=False)
            except (UnsafeStoreUrlError, ValueError) as exc:
                raise HTTPException(status_code=400, detail=str(exc))
        return db.upsert_store(store)

    @app.delete("/api/stores/{store_id}")
    async def delete_store(store_id: str):
        try:
            deleted = db.delete_store(store_id)
        except ValueError as exc:
            raise HTTPException(status_code=400, detail=str(exc))
        if not deleted:
            raise HTTPException(status_code=404, detail="Площадка не найдена.")
        return {"ok": True}

    @app.post("/api/stores/restore-builtins")
    async def restore_builtin_stores():
        restored, stores = db.restore_builtin_stores()
        return {
            "ok": True,
            "restored": restored,
            "stores": [s.model_dump() for s in stores],
        }

    @app.post("/api/stores/test")
    async def test_store(req: StoreTestRequest):
        if req.store.kind in ("custom_html", "custom_json"):
            if not req.store.url_template.strip():
                raise HTTPException(status_code=400, detail="Укажите URL-шаблон с {query}.")
            try:
                validate_public_http_url(req.store.url_template.replace("{query}", "Terraria"), resolve_dns=False)
            except (UnsafeStoreUrlError, ValueError) as exc:
                raise HTTPException(status_code=400, detail=str(exc))
        return await service.test_store(req.store, query=req.query or "Terraria")

    @app.post("/api/stores/analyze")
    async def analyze_store(req: StoreAnalyzeRequest):
        if not (req.url and req.url.strip()) and not (req.raw_content and req.raw_content.strip()):
            raise HTTPException(status_code=400, detail="Укажите URL поиска площадки или вставьте HTML/JSON-код.")
        return await service.analyze_store_page(
            url=req.url,
            query=req.query or "Terraria",
            raw_content=req.raw_content,
            use_reader_fallback=req.use_reader_fallback,
        )

    # ---------- Search ----------
    @app.post("/api/search")
    async def run_search(req: SearchRequest):
        if not req.query.strip():
            raise HTTPException(status_code=400, detail="Введите название игры.")
        return await service.search(req)

    # ---------- History ----------
    @app.get("/api/history")
    async def list_history(limit: int | None = Query(default=None, ge=1, le=500)):
        return [h.model_dump() for h in db.list_history(limit=limit)]

    @app.get("/api/history/{search_id}")
    async def get_history_detail(search_id: int):
        res = db.get_history_detail(search_id)
        if not res:
            raise HTTPException(status_code=404, detail="Запись истории не найдена.")
        return res

    # ---------- Wishlist ----------
    @app.get("/api/wishlist")
    async def list_wishlist():
        return [w.model_dump() for w in db.list_wishlist()]

    @app.post("/api/wishlist")
    async def add_wishlist(item: WishlistItem):
        if not item.query.strip():
            raise HTTPException(status_code=400, detail="Введите название игры.")
        return db.add_wishlist(item)

    @app.delete("/api/wishlist")
    async def clear_wishlist(account_id: int | None = Query(default=None)):
        deleted = db.clear_wishlist(account_id=account_id)
        return {"ok": True, "deleted": deleted, "account_id": account_id}

    @app.delete("/api/wishlist/{item_id}")
    async def delete_wishlist(item_id: int):
        if not db.delete_wishlist(item_id):
            raise HTTPException(status_code=404, detail="Позиция вишлиста не найдена.")
        return {"ok": True}

    @app.post("/api/wishlist/{item_id}/check")
    async def check_wishlist_item(item_id: int, matcher_mode: str | None = Query(default=None)):
        target = db.get_wishlist_item(item_id)
        if not target:
            raise HTTPException(status_code=404, detail="Позиция вишлиста не найдена.")
        raw = db.get_raw_settings()
        eff_matcher = matcher_mode if matcher_mode in ("hybrid_all", "openrouter_full", "deterministic") else raw["default_matcher_mode"]
        resp = await service.search(
            SearchRequest(
                query=target.query,
                account_id=target.account_id,
                search_mode="compare_all",
                matcher_mode=eff_matcher,
                save_history=False,
            )
        )
        candidates = [x for x in (resp.best_standard, resp.best_expanded) if x and x.offer.price_rub is not None]
        best = min(candidates, key=lambda x: float(x.offer.price_rub)) if candidates else None
        acc_steam = resp.steam_baseline.account_region_price if resp.steam_baseline else None
        used_fallback = (
            "fallback" in str(resp.effective_matcher or "")
            or (eff_matcher != "deterministic" and bool(resp.notice))
        )
        db.update_wishlist_price(
            item_id=item_id,
            best_price=best.offer.price_rub if best else None,
            store=best.offer.source_name if best else "",
            url=best.offer.url if best else "",
            region=best.verdict.region_tag if best else "",
            steam_price_rub=acc_steam.price_rub if acc_steam else None,
            steam_discount_pct=acc_steam.discount_percent if acc_steam else None,
            steam_app_id=resp.steam_app_id,
            seller=(best.offer.seller or "") if best else "",
            delivery=best.verdict.delivery_type if best else "",
            check_fallback=used_fallback,
        )
        updated = db.get_wishlist_item(item_id)
        return {"item": updated.model_dump() if updated else None, "search": resp.model_dump()}

    @app.post("/api/wishlist/check-batch")
    async def check_wishlist_batch(body: WishlistBatchCheckRequest):
        ids = list(body.item_ids)[:8]
        if not ids:
            return {"results": []}
        raw = db.get_raw_settings()
        eff_matcher = (
            body.matcher_mode
            if body.matcher_mode in ("hybrid_all", "openrouter_full", "deterministic")
            else raw["default_matcher_mode"]
        )
        targets = []
        for iid in ids:
            t = db.get_wishlist_item(iid)
            if t:
                targets.append(t)
        if not targets:
            return {"results": []}
        reqs = [
            SearchRequest(
                query=t.query,
                account_id=t.account_id,
                search_mode="compare_all",
                matcher_mode=eff_matcher,
                save_history=False,
            )
            for t in targets
        ]
        responses = await service.search_batch(reqs)
        results = []
        for target, resp in zip(targets, responses):
            if target.id is None:
                continue
            candidates = [x for x in (resp.best_standard, resp.best_expanded) if x and x.offer.price_rub is not None]
            best = min(candidates, key=lambda x: float(x.offer.price_rub)) if candidates else None
            acc_steam = resp.steam_baseline.account_region_price if resp.steam_baseline else None
            used_fallback = (
                "fallback" in str(resp.effective_matcher or "")
                or (eff_matcher != "deterministic" and bool(resp.notice))
            )
            db.update_wishlist_price(
                item_id=target.id,
                best_price=best.offer.price_rub if best else None,
                store=best.offer.source_name if best else "",
                url=best.offer.url if best else "",
                region=best.verdict.region_tag if best else "",
                steam_price_rub=acc_steam.price_rub if acc_steam else None,
                steam_discount_pct=acc_steam.discount_percent if acc_steam else None,
                steam_app_id=resp.steam_app_id,
                seller=(best.offer.seller or "") if best else "",
                delivery=best.verdict.delivery_type if best else "",
                check_fallback=used_fallback,
            )
            updated = db.get_wishlist_item(target.id)
            results.append(
                {
                    "item_id": target.id,
                    "item": updated.model_dump() if updated else None,
                    "search": resp.model_dump(),
                }
            )
        return {"results": results}

    return app
