// The whole checkout running for real, for recording tapes: a fresh
// Postgres with both databases, the pricing service and the cart service,
// which also serves the built web client.
import { findPostgres, startPostgres } from "../scripts/postgres.ts";
import { venvPython } from "../scripts/pricing.ts";
import { startCart, startPricing } from "../scripts/services.ts";

export interface App {
  /** The web client's URL, on the cart service. */
  url: string;
  stop(): Promise<void>;
}

export async function startApp(): Promise<App> {
  const found = findPostgres();
  if ("missing" in found) throw new Error(`recording needs Postgres: ${found.missing}`);
  venvPython();
  const pg = await startPostgres(found.bin);
  try {
    pg.createDatabase("pricing");
    pg.createDatabase("cart");
    const pricing = await startPricing(pg.url("pricing"));
    const cart = await startCart(pg.url("cart"), pricing.url).catch(async (error: unknown) => {
      await pricing.stop();
      throw error;
    });
    return {
      url: `${cart.url}/`,
      async stop() {
        await cart.stop();
        await pricing.stop();
        pg.stop();
      },
    };
  } catch (error) {
    pg.stop();
    throw error;
  }
}
