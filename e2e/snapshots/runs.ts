// Setup functions for the snapshots the e2e suite's tests start from. Each
// builds browser state through the live view, as a person would, in the
// session it is given; the harness then saves it with snapshot.save. The
// root plumb.toml names them in [world.snapshots], and the build graph
// hashes this module and what it imports into each snapshot's inputs.
import { expect, type Session } from "../../client/ts/src/index.ts";
import { LiveView } from "../src/liveview.ts";

/** The live view, opened at `base`, with the failing checkout run chosen:
 * the view remembers it as the run chosen last. */
export async function choseCheckoutFail(session: Session, base: string): Promise<void> {
  await session.open(base);
  const view = new LiveView(session);
  await view.run("checkout-fail").tap();
  await expect(view.runHeading("checkout-fail")).toBeVisible();
}
