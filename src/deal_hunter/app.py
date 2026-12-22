from __future__ import annotations

import re
import sys
from pathlib import Path

from fastapi import FastAPI, HTTPException, Query
from fastapi.responses import FileResponse
from fastapi.staticfiles import StaticFiles
from pydantic import BaseModel

from deal_hunter.collectors.steam_profile import SteamProfileError
from deal_hunter.db import Database
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.openrouter import OpenRouterClient
from deal_hunter.models import (
    AppSettingsUpdate,
    SearchRequest,
    SteamAccount,
    StoreConfig,
    WishlistItem,
)
from deal_hunter.service import DealHunterService

IS_FROZEN = getattr(sys, "frozen", False)
PACKAGE_DIR = Path(__file__).resolve().parent
PROJECT_ROOT = PACKAGE_DIR.parent.parent

if IS_FROZEN:
    BUNDLE_DIR = Path(getattr(sys, "_MEIPASS"))
    STATIC_DIR = BUNDLE_DIR / "deal_hunter" / "static"
    DEFAULT_DB_PATH = Path(sys.executable).resolve().parent / "data" / "deal_hunter.db"
else:
    STATIC_DIR = PACKAGE_DIR / "static"
    DEFAULT_DB_PATH = PROJECT_ROOT / "data" / "deal_hunter.db"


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


def create_app(
    db_path: Path | None = None,
    openrouter_client: OpenRouterClient | None = None,
    fx_converter: FxConverter | None = None,
) -> FastAPI:
    app = FastAPI(title="Steam Deal Hunter", version="0.1.0")
    db = Database(db_path or DEFAULT_DB_PATH)
    or_client = openrouter_client or OpenRouterClient()
    fx = fx_converter or FxConverter()
    service = DealHunterService(db=db, openrouter=or_client, fx=fx)

    app.state.db = db
    app.state.service = service
    app.state.openrouter = or_client

    if STATIC_DIR.exists():
        app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")

    @app.get("/")
    async def index():
        return FileResponse(STATIC_DIR / "index.html")

    @app.get("/api/bootstrap")
    async def bootstrap():
        rates, fx_source = await fx.get_rates()
        return {
            "settings": db.get_public_settings().model_dump(),
            "accounts": [a.model_dump() for a in db.list_accounts()],
            "stores": [s.model_dump() for s in db.list_stores()],
            "wishlist": [w.model_dump() for w in db.list_wishlist()],
            "history": [h.model_dump() for h in db.list_history(limit=20)],
            "fx_rates": rates,
            "fx_source": fx_source,
        }

    # ---------- Settings & OpenRouter ----------
    @app.get("/api/settings")
    async def get_settings():
        return db.get_public_settings()

    @app.put("/api/settings")
    async def update_settings(upd: AppSettingsUpdate):
        return db.update_settings(upd)

    @app.get("/api/openrouter/models")
    async def list_openrouter_models(
        free_only: bool = Query(default=True),
        base_url: str | None = Query(default=None),
    ):
        raw = db.get_raw_settings()
        eff_base = (base_url or raw["api_base_url"]).strip()
        try:
            models = await or_client.list_models(
                free_only=free_only,
                base_url=eff_base,
                api_key=raw["api_key"],
            )
            return {"models": models, "count": len(models), "base_url": eff_base}
        except Exception as exc:
            raise HTTPException(status_code=502, detail=f"Не удалось загрузить модели ({eff_base}): {exc}")

    @app.post("/api/llm/models")
    async def list_llm_models_post(req: LlmModelsRequest):
        raw = db.get_raw_settings()
        eff_base = (req.api_base_url or raw["api_base_url"]).strip()
        eff_key = req.api_key.strip() if req.api_key and req.api_key.strip() else raw["api_key"]
        eff_free = req.free_only if req.free_only is not None else raw["free_only"]
        try:
            models = await or_client.list_models(
                free_only=eff_free,
                base_url=eff_base,
                api_key=eff_key,
            )
            return {"models": models, "count": len(models), "base_url": eff_base}
        except Exception as exc:
            raise HTTPException(status_code=502, detail=f"Не удалось загрузить модели ({eff_base}): {exc}")

    @app.post("/api/openrouter/test")
    async def test_openrouter(req: OpenRouterTestRequest):
        raw = db.get_raw_settings()
        api_key = req.api_key.strip() if req.api_key and req.api_key.strip() else raw["api_key"]
        base_url = req.api_base_url.strip() if req.api_base_url and req.api_base_url.strip() else raw["api_base_url"]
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
        updated = db.update_account(account_id, acc)
        if not updated:
            raise HTTPException(status_code=404, detail="Аккаунт не найден.")
        return updated

    @app.delete("/api/accounts/{account_id}")
    async def delete_account(account_id: int):
        if not db.delete_account(account_id):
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
        if store.kind in ("custom_html", "custom_json") and not store.url_template.strip():
            raise HTTPException(status_code=400, detail="Для своей площадки нужен URL-шаблон поиска с {query}.")
        slug = re.sub(r"[^a-z0-9_]+", "_", (store.id or store.name).lower()).strip("_")
        if not slug:
            slug = "custom_store"
        store.id = slug
        if not store.is_builtin and store.kind not in ("custom_html", "custom_json"):
            store.kind = "custom_html"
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
        return db.upsert_store(store)

    @app.delete("/api/stores/{store_id}")
    async def delete_store(store_id: str):
        if not db.delete_store(store_id):
            raise HTTPException(status_code=400, detail="Нельзя удалить встроенную площадку или площадка не найдена.")
        return {"ok": True}

    @app.post("/api/stores/test")
    async def test_store(req: StoreTestRequest):
        if req.store.kind in ("custom_html", "custom_json") and not req.store.url_template.strip():
            raise HTTPException(status_code=400, detail="Укажите URL-шаблон с {query}.")
        return await service.test_store(req.store, query=req.query or "Terraria")

    # ---------- Search ----------
    @app.post("/api/search")
    async def run_search(req: SearchRequest):
        if not req.query.strip():
            raise HTTPException(status_code=400, detail="Введите название игры.")
        return await service.search(req)

    # ---------- History ----------
    @app.get("/api/history")
    async def list_history(limit: int = Query(default=25, ge=1, le=100)):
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
        items = db.list_wishlist()
        target = next((i for i in items if i.id == item_id), None)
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
            )
        )
        best = resp.best_standard or resp.best_expanded
        acc_steam = resp.steam_baseline.account_region_price if resp.steam_baseline else None
        db.update_wishlist_price(
            item_id=item_id,
            best_price=best.offer.price_rub if best else None,
            store=best.offer.source_name if best else "",
            url=best.offer.url if best else "",
            region=best.verdict.region_tag if best else "",
            steam_price_rub=acc_steam.price_rub if acc_steam else None,
            steam_discount_pct=acc_steam.discount_percent if acc_steam else None,
            steam_app_id=resp.steam_app_id,
        )
        updated = next((i for i in db.list_wishlist() if i.id == item_id), None)
        return {"item": updated.model_dump() if updated else None, "search": resp.model_dump()}

    return app


app = create_app()
