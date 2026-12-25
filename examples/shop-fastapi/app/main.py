from fastapi import APIRouter, FastAPI
from sqlmodel import select

from app.api import carts, customers, orders, products
from app.config import settings
from app.db import SessionDep
from app.refusals import Refused, add_refusals

app = FastAPI(title="Slow Morning Coffee", openapi_url="/api/openapi.json", docs_url="/api/docs", redoc_url=None)
add_refusals(app)

api = APIRouter(prefix="/api")
for module in (products, customers, carts, orders):
    api.include_router(module.router)


@api.api_route("/{path:path}", methods=["GET", "POST", "PUT", "DELETE"], include_in_schema=False)
def not_found(path: str) -> None:
    """Here, or the pages below would answer for it."""
    raise Refused(404, "not_found")


app.include_router(api)


@app.get("/healthz", include_in_schema=False)
def health(session: SessionDep) -> dict[str, bool]:
    session.exec(select(1)).one()
    return {"ok": True}


# The React build. It has a page for any address, and says when there is nothing at it.
app.frontend("/", directory=settings.web_dir, fallback="index.html")
