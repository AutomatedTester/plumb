"""Runs the pricing service: `python -m pricing`.

Reads PORT (0 picks a free one) and DATABASE_URL, and prints
"pricing listening on <url>" once it accepts connections.
"""

import asyncio
import os

import asyncpg
from aiohttp import web

from .app import make_app
from .store import Store


async def main():
    port = int(os.environ.get("PORT", "4002"))
    pool = await asyncpg.create_pool(os.environ["DATABASE_URL"], min_size=1, max_size=4)
    runner = web.AppRunner(make_app(Store(pool)), access_log=None)
    await runner.setup()
    site = web.TCPSite(runner, "127.0.0.1", port)
    await site.start()
    bound = runner.addresses[0][1]
    print(f"pricing listening on http://127.0.0.1:{bound}", flush=True)
    try:
        await asyncio.Event().wait()
    finally:
        await runner.cleanup()
        await pool.close()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
