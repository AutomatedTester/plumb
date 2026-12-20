// The semantic tree the in-page probe builds, checked in real Chromium
// against a fixture per common pattern.

import { after, before, describe, test } from "node:test";
import assert from "node:assert/strict";
import type { Browser } from "playwright-core";
import { find, launch, messages, open, outline, snapshot, tree } from "./browser.ts";
import type { TreeDiff, TreeNode } from "../src/tree.ts";

let browser: Browser;
before(async () => {
  browser = await launch();
});
after(async () => {
  await browser?.close();
});

/** Checks a fixture's tree outline, ignoring indentation of the template. */
async function expectTree(html: string, expected: string): Promise<void> {
  const want = expected
    .replace(/^\n/, "")
    .replace(/\n\s*$/, "")
    .split("\n");
  const indent = Math.min(...want.filter((l) => l.trim()).map((l) => l.match(/^ */)![0].length));
  assert.equal(await tree(browser, html), want.map((l) => l.slice(indent)).join("\n"));
}

describe("the root", () => {
  test("is the document, named by its title, covering the viewport", async () => {
    const page = await open(browser, "<title>Checkout</title><p>Hi</p>");
    const { version, root } = await snapshot(page);
    assert.equal(version, 1);
    assert.equal(root.id, "n0");
    assert.equal(root.role, "document");
    assert.equal(root.name, "Checkout");
    assert.equal(root.owner, "page");
    assert.deepEqual(root.bounds, { x: 0, y: 0, width: 800, height: 600 });
    await page.close();
  });

  test("bounds are CSS pixels in viewport coordinates", async () => {
    const page = await open(
      browser,
      `<button style="position:absolute;left:10px;top:20px;width:100px;height:30px">B</button>`,
    );
    const { root } = await snapshot(page);
    assert.deepEqual(find(root, "button", "B")?.bounds, { x: 10, y: 20, width: 100, height: 30 });
    await page.close();
  });
});

describe("structure and text", () => {
  test("headings, paragraphs and links", async () => {
    await expectTree(
      `<h1>Shop</h1><p>Hello <a href="#x">world</a></p>`,
      `
      heading "Shop"
      paragraph ""
        text "Hello"
        link "world" [focusable] {press}
      `,
    );
  });

  test("generic containers are flattened away", async () => {
    await expectTree(
      `<div><div><span>Hi</span></div><div><button>Go</button></div></div>`,
      `
      text "Hi"
      button "Go" [focusable] {press}
      `,
    );
  });

  test("whitespace in text collapses", async () => {
    await expectTree(
      `<p>  Lots   of\n  space </p>`,
      `
      paragraph ""
        text "Lots of space"
      `,
    );
  });

  test("an anchor without href is just text", async () => {
    await expectTree(
      `<a href="/a">Home</a><a>Not a link</a>`,
      `
      link "Home" [focusable] {press}
      text "Not a link"
      `,
    );
  });

  test("images are named by alt; empty alt is decoration", async () => {
    await expectTree(
      `<img alt="Logo" width="10" height="10"><img alt="" width="10" height="10">`,
      `img "Logo"`,
    );
  });

  test("lists", async () => {
    await expectTree(
      `<ul><li>Socks</li><li>Shoes <button>Delete</button></li></ul>`,
      `
      list ""
        listitem ""
          text "Socks"
        listitem ""
          text "Shoes"
          button "Delete" [focusable] {press}
      `,
    );
  });

  test("landmarks", async () => {
    await expectTree(
      `<header>Top</header><nav aria-label="Main"><a href="#">Home</a></nav>
       <main><h1>Hi</h1><section>Plain</section><section aria-label="Deals">Cheap</section></main>
       <aside>Side</aside><footer>Bottom</footer>`,
      `
      banner ""
        text "Top"
      navigation "Main"
        link "Home" [focusable] {press}
      main ""
        heading "Hi"
        text "Plain"
        region "Deals"
          text "Cheap"
      complementary ""
        text "Side"
      contentinfo ""
        text "Bottom"
      `,
    );
  });

  test("tables", async () => {
    await expectTree(
      `<table><caption>Prices</caption>
        <tr><th>Item</th><th>Cost</th></tr>
        <tr><td>Socks</td><td>£3</td></tr></table>`,
      `
      table "Prices"
        text "Prices"
        row "Item Cost"
          columnheader "Item"
          columnheader "Cost"
        row "Socks £3"
          cell "Socks"
          cell "£3"
      `,
    );
  });
});

describe("names", () => {
  test("label for", async () => {
    await expectTree(
      `<label for="e">Email</label><input id="e" type="email">`,
      `
      text "Email"
      textbox "Email" = "" [focusable] {type}
      `,
    );
  });

  test("a wrapping label", async () => {
    await expectTree(
      `<label>Name <input></label>`,
      `
      text "Name"
      textbox "Name" = "" [focusable] {type}
      `,
    );
  });

  test("aria-labelledby", async () => {
    await expectTree(
      `<span id="l">Search the shop</span><input type="search" aria-labelledby="l">`,
      `
      text "Search the shop"
      searchbox "Search the shop" = "" [focusable] {type}
      `,
    );
  });

  test("aria-label wins over content", async () => {
    await expectTree(`<button aria-label="Close">×</button>`, `button "Close" [focusable] {press}`);
  });

  test("placeholder and title are last resorts", async () => {
    await expectTree(
      `<input placeholder="Postcode"><button title="Help"></button>`,
      `
      textbox "Postcode" = "" [focusable] {type}
      button "Help" [focusable] {press}
      `,
    );
  });

  test("names from content include nested elements' names", async () => {
    await expectTree(
      `<button><img alt="Cart" width="8" height="8"> (3)</button>`,
      `
      button "Cart (3)" [focusable] {press}
        img "Cart"
      `,
    );
  });
});

describe("forms", () => {
  test("checkboxes and radios", async () => {
    await expectTree(
      `<label><input type="checkbox" checked> Gift wrap</label>
       <label><input type="radio" name="s"> Fast</label>
       <label><input type="radio" name="s" checked> Free</label>`,
      `
      checkbox "Gift wrap" [focusable checked] {press}
      text "Gift wrap"
      radio "Fast" [focusable] {press}
      text "Fast"
      radio "Free" [focusable checked] {press}
      text "Free"
      `,
    );
  });

  test("a select is a combobox whose value is the chosen option", async () => {
    await expectTree(
      `<label for="c">Country</label>
       <select id="c"><option>France</option><option selected>Spain</option></select>`,
      `
      text "Country"
      combobox "Country" = "Spain" [focusable] {press}
      `,
    );
  });

  test("a multi-select is a listbox of options", async () => {
    await expectTree(
      `<select multiple aria-label="Sizes"><option selected>S</option><option>M</option></select>`,
      `
      listbox "Sizes" [focusable]
        option "S" [selected] {press}
        option "M" {press}
      `,
    );
  });

  test("textarea, readonly and required", async () => {
    await expectTree(
      `<label>Notes <textarea required readonly>hi</textarea></label>`,
      `
      text "Notes"
      textbox "Notes" = "hi" [focusable readonly required] {type}
      `,
    );
  });

  test("a disabled fieldset disables what it holds", async () => {
    await expectTree(
      `<fieldset disabled><legend>Card</legend><input aria-label="Number"><button>Pay</button></fieldset>`,
      `
      group "Card" [disabled]
        text "Card"
        textbox "Number" = "" [disabled] {type}
        button "Pay" [disabled] {press}
      `,
    );
  });

  test("aria-invalid", async () => {
    await expectTree(
      `<input aria-label="Email" aria-invalid="true">`,
      `textbox "Email" = "" [focusable invalid] {type}`,
    );
  });

  test("input buttons", async () => {
    await expectTree(
      `<form aria-label="Login"><input type="submit"><input type="reset"><input type="button" value="Help"></form>`,
      `
      form "Login"
        button "Submit" [focusable] {press}
        button "Reset" [focusable] {press}
        button "Help" [focusable] {press}
      `,
    );
  });

  test("number inputs, sliders and progress", async () => {
    await expectTree(
      `<input type="number" aria-label="Qty" value="2">
       <input type="range" aria-label="Volume" min="0" max="10" value="7">
       <progress aria-label="Upload" value="30" max="100"></progress>`,
      `
      spinbutton "Qty" = "2" [focusable] {type}
      slider "Volume" = "7" [focusable]
      progressbar "Upload" = "30"
      `,
    );
  });

  test("contenteditable is a textbox", async () => {
    await expectTree(
      `<div contenteditable="true" aria-label="Editor">Hi</div>`,
      `textbox "Editor" = "Hi" [focusable] {type}`,
    );
  });

  test("the focused element", async () => {
    await expectTree(
      `<input aria-label="A"><script>document.querySelector("input").focus()</script>`,
      `textbox "A" = "" [focusable focused] {type}`,
    );
  });
});

describe("widgets", () => {
  test("a modal dialog hides what is behind it", async () => {
    await expectTree(
      `<button>Behind</button><dialog><button>Pay</button></dialog>
       <script>document.querySelector("dialog").showModal()</script>`,
      `
      button "Behind" [hidden focusable] {press}
      dialog "" [modal]
        button "Pay" [focusable focused] {press}
      `,
    );
  });

  test("an ARIA dialog named by its heading", async () => {
    await expectTree(
      `<div role="dialog" aria-modal="true" aria-labelledby="t"><h2 id="t">Payment</h2><button>Pay</button></div>`,
      `
      dialog "Payment" [modal]
        heading "Payment"
        button "Pay" [focusable] {press}
      `,
    );
  });

  test("menus", async () => {
    await expectTree(
      `<button aria-haspopup="menu" aria-expanded="true">File</button>
       <ul role="menu"><li role="menuitem">Open</li><li role="menuitem" aria-disabled="true">Save</li></ul>`,
      `
      button "File" [focusable expanded] {press}
      menu ""
        menuitem "Open" {press}
        menuitem "Save" [disabled] {press}
      `,
    );
  });

  test("tabs", async () => {
    await expectTree(
      `<div role="tablist"><button role="tab" aria-selected="true">One</button>
       <button role="tab" aria-selected="false">Two</button></div>
       <div role="tabpanel" aria-label="One">Body</div>`,
      `
      tablist ""
        tab "One" [focusable selected] {press}
        tab "Two" [focusable] {press}
      tabpanel "One"
        text "Body"
      `,
    );
  });

  test("details and summary", async () => {
    await expectTree(
      `<details open><summary>More</summary>Shown</details><details><summary>Less</summary>Folded</details>`,
      `
      group ""
        button "More" [focusable expanded] {press}
        text "Shown"
      group ""
        button "Less" [focusable] {press}
      `,
    );
  });
});

describe("visibility", () => {
  test("what is not rendered or is aria-hidden is left out", async () => {
    await expectTree(
      `<button style="display:none">A</button><button style="visibility:hidden">B</button>
       <div aria-hidden="true"><button>C</button></div><button hidden>D</button>
       <div style="visibility:hidden"><button style="visibility:visible">E</button></div>`,
      `button "E" [focusable] {press}`,
    );
  });

  test("transparent and zero-size elements are hidden", async () => {
    await expectTree(
      `<button style="opacity:0">Ghost</button>
       <div style="opacity:0"><button>Deep ghost</button></div>
       <button style="width:0;height:0;padding:0;border:0;overflow:hidden">Tiny</button>`,
      `
      button "Ghost" [hidden focusable] {press}
      button "Deep ghost" [hidden focusable] {press}
      button "Tiny" [hidden focusable] {press}
      `,
    );
  });

  test("an element covered by another is hidden", async () => {
    await expectTree(
      `<button>Under</button><div style="position:fixed;inset:0;background:white"></div>`,
      `button "Under" [hidden focusable] {press}`,
    );
  });

  test("an element scrolled out of view is not hidden", async () => {
    await expectTree(
      `<div style="height:2000px"></div><button>Far</button>`,
      `button "Far" [focusable] {press}`,
    );
  });
});

describe("shadow DOM", () => {
  const card = `<script>customElements.define("x-card", class extends HTMLElement {
    constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML =
      '<h2>Card</h2><slot></slot><label for="q">Qty</label><input id="q" type="number"><button>Buy</button>'; }
  });</script>`;

  test("open shadow roots and slotted content are in the tree", async () => {
    await expectTree(
      `${card}<x-card><span>Slotted</span></x-card>`,
      `
      heading "Card"
      text "Slotted"
      text "Qty"
      spinbutton "Qty" = "" [focusable] {type}
      button "Buy" [focusable] {press}
      `,
    );
  });

  test("hit-testing reaches into shadow roots", async () => {
    const page = await open(browser, `${card}<x-card></x-card>`);
    const { root } = await snapshot(page);
    const buy = find(root, "button", "Buy")!;
    const { x, y, width, height } = buy.bounds;
    const hit = await page.evaluate(([x, y]) => window.__probe.hitTest(x!, y!), [x + width / 2, y + height / 2]);
    assert.equal(hit, buy.id);
    await page.close();
  });
});

describe("ids and hit-testing", () => {
  test("ids are stable while the element lives", async () => {
    const page = await open(browser, `<button>A</button><button>B</button>`);
    const first = await snapshot(page);
    const again = await snapshot(page);
    assert.equal(outline(first.root), outline(again.root));
    assert.deepEqual(
      first.root.children.map((c) => c.id),
      again.root.children.map((c) => c.id),
    );
    await page.close();
  });

  test("hit-testing returns the deepest node at the point", async () => {
    const page = await open(
      browser,
      `<button style="position:absolute;left:0;top:0;width:100px;height:40px"><span>Pay</span></button>`,
    );
    const { root } = await snapshot(page);
    const pay = find(root, "button", "Pay")!;
    assert.equal(await page.evaluate(() => window.__probe.hitTest(50, 20)), pay.id);
    assert.equal(await page.evaluate(() => window.__probe.hitTest(400, 400)), root.id);
    assert.equal(await page.evaluate(() => window.__probe.hitTest(-5, 9000)), null);
    await page.close();
  });
});

describe("change notifications", () => {
  function diffs(sent: { type: string }[]): TreeDiff[] {
    return sent.filter((m) => m.type === "tree.diff").map((m) => (m as unknown as { diff: TreeDiff }).diff);
  }

  test("an added element sends an add op with the next version", async () => {
    const page = await open(browser, `<ul><li>Socks</li></ul>`);
    const before = await snapshot(page);
    await page.evaluate(() => {
      const li = document.createElement("li");
      li.textContent = "Shoes";
      document.querySelector("ul")!.append(li);
    });
    const [d] = diffs(await messages(page, 1));
    assert.equal(d!.from_version, before.version);
    assert.equal(d!.to_version, before.version + 1);
    assert.equal(d!.ops.filter((o) => o.op === "add").length, 1);
    assert.ok(d!.ops.every((o) => o.op !== "remove"));
    assert.equal((await snapshot(page)).version, before.version + 1);
    await page.close();
  });

  test("a changed attribute sends a change op", async () => {
    const page = await open(browser, `<button>Pay</button>`);
    await page.evaluate(() => document.querySelector("button")!.setAttribute("disabled", ""));
    const [d] = diffs(await messages(page, 1));
    assert.deepEqual(d!.ops, [
      { op: "change", id: d!.ops[0]!.op === "change" ? d!.ops[0]!.id : "", fields: { states: ["disabled"] } },
    ]);
    await page.close();
  });

  test("typing sends the new value", async () => {
    const page = await open(browser, `<input aria-label="Name">`);
    await page.fill("input", "Ada");
    const sent = diffs(await messages(page, 1));
    const last = sent.at(-1)!;
    assert.ok(
      last.ops.some((o) => o.op === "change" && o.fields.value === "Ada"),
      JSON.stringify(sent),
    );
    await page.close();
  });

  test("a removed element sends a remove op", async () => {
    const page = await open(browser, `<p>Keep</p><button>Gone</button>`);
    const { root } = await snapshot(page);
    const gone = find(root, "button", "Gone")!;
    await page.evaluate(() => document.querySelector("button")!.remove());
    const [d] = diffs(await messages(page, 1));
    assert.deepEqual(d!.ops, [{ op: "remove", id: gone.id }]);
    await page.close();
  });

  test("late content arrives as a diff", async () => {
    const page = await open(
      browser,
      `<main></main><script>setTimeout(() => {
        document.querySelector("main").innerHTML = "<h1>Order confirmed</h1>";
      }, 200)</script>`,
    );
    const [d] = diffs(await messages(page, 1));
    const add = d!.ops.find((o) => o.op === "add");
    assert.equal((add as { node: TreeNode }).node.name, "Order confirmed");
    await page.close();
  });

  test("a change nobody can perceive sends nothing", async () => {
    const page = await open(browser, `<button>Pay</button>`);
    await page.evaluate(() => document.querySelector("button")!.setAttribute("data-x", "1"));
    await page.evaluate(() => new Promise((r) => setTimeout(r, 200)));
    assert.deepEqual(await page.evaluate(() => window.__sent), []);
    assert.equal((await snapshot(page)).version, 1);
    await page.close();
  });

  test("diffs applied in order rebuild the latest tree", async () => {
    const page = await open(browser, `<ul><li>A</li><li>B</li><li>C</li></ul><button>Go</button>`);
    const first = await snapshot(page);
    await page.evaluate(async () => {
      const tick = () => new Promise((r) => setTimeout(r, 30));
      const ul = document.querySelector("ul")!;
      ul.append(ul.firstElementChild!);
      await tick();
      document.querySelector("button")!.textContent = "Stop";
      await tick();
      ul.insertAdjacentHTML("afterbegin", "<li>Z <button>x</button></li>");
      await tick();
      ul.children[2]!.remove();
    });
    const sent = await messages(page, 4);
    const last = await snapshot(page);
    const rebuilt = await page.evaluate(
      ([root, sent]) => {
        const apply = window.__lib["applyDiff"] as (r: TreeNode, d: TreeDiff) => TreeNode;
        let r = root as TreeNode;
        for (const m of sent) if (m.type === "tree.diff") r = apply(r, m.diff);
        return r;
      },
      [first.root, sent] as const,
    );
    assert.deepEqual(rebuilt, last.root);
    await page.close();
  });
});

describe("review fixes", () => {
  test("a link that wraps across lines is not hidden", async () => {
    await expectTree(
      `<p style="width:200px;font:20px/30px monospace;margin:0">aaaaaaaaaaaaa <a href="#">go home</a> bbbbbbbbbbbbbbbbbbbbbbbbbbbb</p>`,
      `
      paragraph ""
        text "aaaaaaaaaaaaa"
        link "go home" [focusable] {press}
        text "bbbbbbbbbbbbbbbbbbbbbbbbbbbb"
      `,
    );
  });

  test("pointer-events: none does not hide", async () => {
    await expectTree(
      `<button style="pointer-events:none">Save</button><p><span style="pointer-events:none">Label text</span></p>`,
      `
      button "Save" [focusable] {press}
      paragraph ""
        text "Label text"
      `,
    );
  });

  test("text slotted into a shadow root is not hidden", async () => {
    await expectTree(
      `<my-el>Slotted text</my-el><script>customElements.define("my-el", class extends HTMLElement {
        constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML = "<slot></slot>"; } });</script>`,
      `text "Slotted text"`,
    );
  });

  test("password values are masked", async () => {
    await expectTree(
      `<input type="password" aria-label="Password" value="s3cret">`,
      `textbox "Password" = "••••••" [focusable] {type}`,
    );
  });

  test("labels name controls from images, aria-label and blocks", async () => {
    await expectTree(
      `<label><img alt="Search" width="8" height="8"> <input></label>
       <label><div>First</div><div>Name</div><input></label>`,
      `
      img "Search"
      textbox "Search" = "" [focusable] {type}
      text "First"
      text "Name"
      textbox "First Name" = "" [focusable] {type}
      `,
    );
  });

  test("aria-labelledby skips an empty aria-label on the referenced element", async () => {
    await expectTree(
      `<span id="l" aria-label="">Quantity</span><input aria-labelledby="l">`,
      `
      text "Quantity"
      textbox "Quantity" = "" [focusable] {type}
      `,
    );
  });

  test("display: contents keeps an element's role", async () => {
    await expectTree(
      `<ul style="display:contents"><li>One</li></ul><button style="display:contents">Go</button>`,
      `
      list ""
        listitem ""
          text "One"
      button "Go" [focusable] {press}
      `,
    );
  });

  test("content clipped by an overflow container is hidden", async () => {
    await expectTree(
      `<div style="width:400px;overflow:hidden"><div style="display:flex;width:1200px">
        <button style="width:400px;flex:none">Slide1</button>
        <button style="width:400px;flex:none">Slide2</button>
        <button style="width:400px;flex:none">Slide3</button></div></div>`,
      `
      button "Slide1" [focusable] {press}
      button "Slide2" [hidden focusable] {press}
      button "Slide3" [hidden focusable] {press}
      `,
    );
  });

  test("content placed off the page is hidden", async () => {
    await expectTree(
      `<a href="#main" style="position:absolute;left:-10000px">Skip</a>`,
      `link "Skip" [hidden focusable] {press}`,
    );
  });

  test("hidden=until-found content is left out", async () => {
    await expectTree(`<div hidden="until-found"><button>Btn</button></div><p>Seen</p>`, `paragraph ""\n  text "Seen"`);
  });

  test("inert content is hidden and cannot take focus", async () => {
    await expectTree(`<div inert><button>Off</button></div>`, `button "Off" [hidden] {press}`);
  });

  test("file and list inputs", async () => {
    await expectTree(
      `<input type="file" aria-label="Upload"><input list="d" aria-label="City"><datalist id="d"><option>Paris</option></datalist>`,
      `
      button "Upload" [focusable] {press}
      combobox "City" = "" [focusable] {type}
      `,
    );
  });

  test("a container whose centre is covered is not hidden", async () => {
    await expectTree(
      `<main style="height:400px"><h1>Top</h1></main>
       <div style="position:fixed;left:0;right:0;top:150px;height:100px;background:white"></div>`,
      `
      main ""
        heading "Top"
      `,
    );
  });

  test("hovering that reveals content sends a diff", async () => {
    const page = await open(
      browser,
      `<style>#m{display:none} #h:hover #m{display:block}</style>
       <div id="h" style="width:200px;height:50px"><button>Menu</button><a id="m" href="#">Open</a></div>`,
    );
    await page.mouse.move(20, 20);
    const sent = await messages(page, 1);
    assert.ok(JSON.stringify(sent).includes('"Open"'));
    await page.close();
  });

  test("scrolling inside a shadow root sends a diff", async () => {
    const page = await open(
      browser,
      `<x-s></x-s><script>customElements.define("x-s", class extends HTMLElement {
        constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML =
          '<div id="s" style="height:50px;overflow:auto"><button style="display:block;height:50px">A</button><button style="display:block;height:50px">B</button></div>'; } });</script>`,
    );
    await snapshot(page);
    await page.evaluate(() => {
      document.querySelector("x-s")!.shadowRoot!.getElementById("s")!.scrollTop = 50;
    });
    const sent = await messages(page, 1);
    assert.ok(sent.length >= 1);
    await page.close();
  });
});
