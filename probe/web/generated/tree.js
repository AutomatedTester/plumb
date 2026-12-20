// Generated from probe/web/src/tree.ts by `npm run bundle -w probe/web`. Do not edit.
// The semantic tree builder (workstream W4). Runs in the page; must stay a
// single module with no imports so it can be injected as one script.
//
// The tree holds what a user can perceive and do: elements with a role
// (explicit or implied by HTML), and text that no named element absorbs.
// Generic containers are flattened away. Names follow the accessible name
// computation (aria-labelledby, aria-label, native labels, content, title,
// placeholder). States and actions use the vocabulary documented in
// crates/plumb-semantic: a node that is rendered but cannot really be seen
// (zero size, fully transparent, or covered at its centre) is "hidden";
// what is not rendered at all, or is aria-hidden, is left out.

                         
            
            
                
                 
 

/** One node of the semantic tree; mirrors Node in spec/protocol.schema.json. */
                           
             
               
               
                 
                   
                    
                 
                 
                       
 

                             
                
                
                 
                    
                     
                  
 

                    
                                                                
                                
                                                     

                           
                       
                     
                
 

                                                                 

                            
                                                  
                                               
               
 


const STATE_ORDER = [
  "hidden",
  "disabled",
  "focusable",
  "focused",
  "checked",
  "selected",
  "expanded",
  "modal",
  "readonly",
  "required",
  "invalid",
];

/** Roles named by their content; their text is absorbed into the name. */
const NAME_FROM_CONTENT = new Set([
  "button",
  "cell",
  "checkbox",
  "columnheader",
  "gridcell",
  "heading",
  "link",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "option",
  "radio",
  "row",
  "rowheader",
  "switch",
  "tab",
  "tooltip",
  "treeitem",
]);

/** Roles whose children are not part of the tree. */
const LEAF = new Set(["textbox", "searchbox", "spinbutton", "slider", "progressbar", "meter", "combobox", "img", "separator"]);

const PRESS = new Set([
  "button",
  "link",
  "checkbox",
  "radio",
  "switch",
  "option",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "tab",
  "treeitem",
]);
const TYPE = new Set(["textbox", "searchbox", "spinbutton"]);

const GENERIC = "generic";

function collapse(s        )         {
  return s.replace(/\s+/g, " ").trim();
}

function isElement(n      )               {
  return n.nodeType === 1;
}

function isText(n      )            {
  return n.nodeType === 3;
}

function tag(el         )         {
  return el.localName;
}

/**
 * Children in the flat tree: shadow roots replace light children, slots show
 * what is assigned, and a closed <details> shows only its summary.
 */
function flatChildren(n      )         {
  if (isElement(n) && n.shadowRoot) return [...n.shadowRoot.childNodes];
  if (isElement(n) && tag(n) === "details" && !(n                      ).open) {
    const summary = [...n.children].find((c) => tag(c) === "summary");
    return summary ? [summary] : [];
  }
  if (isElement(n) && tag(n) === "slot") {
    const assigned = (n                   ).assignedNodes();
    return assigned.length ? assigned : [...n.childNodes];
  }
  return [...n.childNodes];
}

/** The parent in the flat tree. */
function flatParent(n      )              {
  const slot = (n                  ).assignedSlot;
  if (slot) return slot;
  const p = n.parentNode;
  if (p && p.nodeType === 11) return (p              ).host;
  return p;
}

function contains(outer      , inner             )          {
  for (let n = inner; n; n = flatParent(n)) if (n === outer) return true;
  return false;
}

function hasName(el         )          {
  return !!(el.getAttribute("aria-label")?.trim() || el.getAttribute("aria-labelledby")?.trim());
}

function inputRole(el                  )         {
  switch (el.type) {
    case "button":
    case "submit":
    case "reset":
    case "image":
      return "button";
    case "checkbox":
      return "checkbox";
    case "radio":
      return "radio";
    case "range":
      return "slider";
    case "number":
      return "spinbutton";
    case "search":
      return "searchbox";
    case "hidden":
      return GENERIC;
    case "file":
      return "button";
    default:
      return el.hasAttribute("list") ? "combobox" : "textbox";
  }
}

function implicitRole(el         )         {
  switch (tag(el)) {
    case "a":
    case "area":
      return el.hasAttribute("href") ? "link" : GENERIC;
    case "button":
      return "button";
    case "input":
      return inputRole(el                    );
    case "select": {
      const s = el                     ;
      return s.multiple || s.size > 1 ? "listbox" : "combobox";
    }
    case "option":
      return "option";
    case "textarea":
      return "textbox";
    case "h1":
    case "h2":
    case "h3":
    case "h4":
    case "h5":
    case "h6":
      return "heading";
    case "ul":
    case "ol":
    case "menu":
      return "list";
    case "li":
      return "listitem";
    case "nav":
      return "navigation";
    case "main":
      return "main";
    case "aside":
      return "complementary";
    case "header":
      return el.parentElement?.closest("article, aside, main, nav, section") ? GENERIC : "banner";
    case "footer":
      return el.parentElement?.closest("article, aside, main, nav, section") ? GENERIC : "contentinfo";
    case "section":
      return hasName(el) ? "region" : GENERIC;
    case "form":
      return hasName(el) ? "form" : GENERIC;
    case "article":
      return "article";
    case "dialog":
      return "dialog";
    case "img":
      return el.getAttribute("alt") === "" ? GENERIC : "img";
    case "table":
      return "table";
    case "tr":
      return "row";
    case "td":
      return "cell";
    case "th":
      return el.getAttribute("scope") === "row" ? "rowheader" : "columnheader";
    case "p":
      return "paragraph";
    case "fieldset":
    case "details":
      return "group";
    case "summary":
      return el.parentElement && tag(el.parentElement) === "details" ? "button" : GENERIC;
    case "progress":
      return "progressbar";
    case "meter":
      return "meter";
    case "hr":
      return "separator";
    case "output":
      return "status";
    case "figure":
      return "figure";
  }
  if (isEditableRoot(el)) return "textbox";
  return GENERIC;
}

function isEditableRoot(el         )          {
  const h = el               ;
  return h.isContentEditable === true && !(h.parentElement?.isContentEditable ?? false);
}

function roleOf(el         )         {
  const explicit = el.getAttribute("role")?.trim().split(/\s+/)[0];
  if (explicit) return explicit === "none" || explicit === "presentation" ? GENERIC : explicit;
  return implicitRole(el);
}

function rootOf(el      )                        {
  return el.getRootNode()                         ;
}

/** Whether an element and its subtree are left out: not rendered, or aria-hidden. */
function excluded(el         )          {
  if (el.getAttribute("aria-hidden") === "true") return true;
  const style = getComputedStyle(el);
  return style.display === "none" || style.contentVisibility === "hidden";
}

/** What a control shows as its value; passwords are masked as browsers do. */
function controlValue(el                                        )         {
  return el.type === "password" ? "•".repeat(el.value.length) : el.value;
}

/** The text an element contributes to a name computed from content, leaving out `skip`. */
function contentText(n      , top         , skip       )         {
  if (n === skip) return "";
  if (isText(n)) return n.data;
  if (!isElement(n)) return "";
  if (!top) {
    if (excluded(n)) return "";
    if (getComputedStyle(n).visibility !== "visible") return "";
    const label = n.getAttribute("aria-label")?.trim();
    if (label) return label;
    const t = tag(n);
    if (t === "img") return n.getAttribute("alt") ?? "";
    if (t === "input" || t === "textarea") return controlValue(n                    );
    if (t === "select") return (n                     ).selectedOptions[0]?.text ?? "";
  }
  const inner = flatChildren(n)
    .map((c) => contentText(c, false, skip))
    .join("");
  const display = getComputedStyle(n).display;
  return display.startsWith("inline") || top ? inner : ` ${inner} `;
}

function labelledBy(el         )                     {
  const ids = el.getAttribute("aria-labelledby")?.trim();
  if (!ids) return undefined;
  const root = rootOf(el);
  const parts = ids
    .split(/\s+/)
    .map((id) => root.getElementById(id))
    .filter((e)                   => e !== null)
    .map((e) => collapse(e.getAttribute("aria-label")?.trim() || contentText(e, true)));
  const name = collapse(parts.join(" "));
  return name || undefined;
}

function nativeName(el         )                     {
  const t = tag(el);
  if (t === "input") {
    const i = el                    ;
    if (i.type === "submit") return i.value || "Submit";
    if (i.type === "reset") return i.value || "Reset";
    if (i.type === "button") return i.value || undefined;
    if (i.type === "image") return i.alt || undefined;
  }
  if (t === "input" || t === "select" || t === "textarea") {
    const labels = [...((el                    ).labels ?? [])];
    const name = collapse(labels.map((l) => contentText(l, true, el)).join(" "));
    if (name) return name;
  }
  if (t === "img") return el.getAttribute("alt") || undefined;
  const firstChild = (selector        ) =>
    [...el.children].find((c) => c.matches(selector))                       ;
  if (t === "fieldset") {
    const legend = firstChild("legend");
    return legend ? collapse(contentText(legend, true)) || undefined : undefined;
  }
  if (t === "table") {
    const caption = firstChild("caption");
    return caption ? collapse(contentText(caption, true)) || undefined : undefined;
  }
  if (t === "figure") {
    const cap = firstChild("figcaption");
    return cap ? collapse(contentText(cap, true)) || undefined : undefined;
  }
  return undefined;
}

function nameOf(el         , role        )         {
  const byRef = labelledBy(el);
  if (byRef) return byRef;
  const label = el.getAttribute("aria-label")?.trim();
  if (label) return collapse(label);
  const native = nativeName(el);
  if (native) return collapse(native);
  if (NAME_FROM_CONTENT.has(role)) {
    const fromContent = collapse(contentText(el, true));
    if (fromContent) return fromContent;
  }
  const title = el.getAttribute("title")?.trim();
  if (title) return collapse(title);
  const placeholder = el.getAttribute("placeholder")?.trim();
  if (placeholder) return collapse(placeholder);
  return "";
}

function valueOf(el         , role        )                     {
  const t = tag(el);
  if (role === "combobox" && t === "select") {
    return collapse((el                     ).selectedOptions[0]?.text ?? "");
  }
  if (t === "input" || t === "textarea") {
    if (["textbox", "searchbox", "spinbutton", "slider", "combobox"].includes(role)) {
      return controlValue(el                    );
    }
    return undefined;
  }
  if (t === "progress") return String((el                       ).value);
  if (t === "meter") return String((el                    ).value);
  if (role === "textbox" && isEditableRoot(el)) return collapse((el               ).innerText);
  const text = el.getAttribute("aria-valuetext") ?? el.getAttribute("aria-valuenow");
  return text ?? undefined;
}

function deepActive(doc          )                 {
  let a = doc.activeElement;
  while (a?.shadowRoot?.activeElement) a = a.shadowRoot.activeElement;
  return a;
}

function aria(el         , attr        )          {
  return el.getAttribute(attr) === "true";
}

function statesOf(el         , role        , hidden         , focused                )           {
  const s = new Set        ();
  if (hidden) s.add("hidden");
  const disabled = el.matches(":disabled") || aria(el, "aria-disabled");
  const inert = el.closest("[inert]") !== null;
  if (disabled) s.add("disabled");
  const h = el               ;
  if (!disabled && !inert && (h.tabIndex >= 0 || el.hasAttribute("tabindex") || isEditableRoot(el))) {
    s.add("focusable");
  }
  if (el === focused) s.add("focused");
  const t = tag(el);
  if (t === "input" && ["checkbox", "radio"].includes((el                    ).type)) {
    if ((el                    ).checked) s.add("checked");
  } else if (aria(el, "aria-checked")) s.add("checked");
  if (t === "option" ? (el                     ).selected : aria(el, "aria-selected")) s.add("selected");
  const details = el.parentElement;
  if (
    aria(el, "aria-expanded") ||
    (t === "summary" && details && tag(details) === "details" && (details                      ).open)
  ) {
    s.add("expanded");
  }
  if ((role === "dialog" || role === "alertdialog") && (el.matches(":modal") || aria(el, "aria-modal"))) {
    s.add("modal");
  }
  if (((t === "input" || t === "textarea") && (el                    ).readOnly) || aria(el, "aria-readonly")) {
    s.add("readonly");
  }
  if ((el                    ).required === true || aria(el, "aria-required")) s.add("required");
  if (aria(el, "aria-invalid") || matchesSafe(el, ":user-invalid")) s.add("invalid");
  return STATE_ORDER.filter((x) => s.has(x));
}

function matchesSafe(el         , selector        )          {
  try {
    return el.matches(selector);
  } catch {
    return false;
  }
}

function actionsOf(el         , role        )           {
  if (role === "combobox") return tag(el) === "select" ? ["press"] : ["type"];
  if (PRESS.has(role)) return ["press"];
  if (TYPE.has(role)) return ["type"];
  return [];
}

/** Where in a box the visibility check hit-tests: centre first, then inset corners. */
const SAMPLES                     = [
  [0.5, 0.5],
  [0.25, 0.25],
  [0.75, 0.25],
  [0.25, 0.75],
  [0.75, 0.75],
];

function union(boxes           )          {
  const left = Math.min(...boxes.map((b) => b.left));
  const top = Math.min(...boxes.map((b) => b.top));
  const right = Math.max(...boxes.map((b) => b.right));
  const bottom = Math.max(...boxes.map((b) => b.bottom));
  return new DOMRect(left, top, right - left, bottom - top);
}

function boundsOf(r         )         {
  return { x: r.x, y: r.y, width: r.width, height: r.height };
}

/** The deepest element at a point, looking into open shadow roots. */
function deepElementFromPoint(doc          , x        , y        )                 {
  let e = doc.elementFromPoint(x, y);
  while (e?.shadowRoot) {
    const inner = e.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === e) break;
    e = inner;
  }
  return e;
}

class Builder {
          ids                       ;
          next               ;
          doc          ;
          focused                ;
          opacity = new Map                  ();
  emitted = new Map              ();
  shadowRoots               = [];

  constructor(doc          , ids                       , next               ) {
    this.doc = doc;
    this.ids = ids;
    this.next = next;
    this.focused = deepActive(doc);
  }

          id(n      )         {
    let id = this.ids.get(n);
    if (!id) {
      id = `n${this.next.n++}`;
      this.ids.set(n, id);
    }
    return id;
  }

  build()           {
    const win = this.doc.defaultView ;
    const root           = {
      id: "n0",
      role: "document",
      name: collapse(this.doc.title),
      states: [],
      actions: [],
      bounds: { x: 0, y: 0, width: win.innerWidth, height: win.innerHeight },
      owner: "page",
      children: [],
    };
    this.ids.set(this.doc, "n0");
    this.emitted.set(this.doc, "n0");
    if (this.doc.documentElement) this.visit(this.doc.documentElement, root.children, false);
    return root;
  }

  /** Whether the element or a flat-tree ancestor is fully transparent. */
          transparent(el                )          {
    if (!el) return false;
    const cached = this.opacity.get(el);
    if (cached !== undefined) return cached;
    const parent = flatParent(el);
    const t =
      parseFloat(getComputedStyle(el).opacity) === 0 || (parent !== null && isElement(parent) && this.transparent(parent));
    this.opacity.set(el, t);
    return t;
  }

  /**
   * Rendered but not really visible: zero size, transparent, inert, placed
   * off the page, clipped away by an overflow container, or covered at every
   * sample point. `boxes` are the element's client rects (several when
   * inline content wraps); `self` is what a hit-test must land in.
   */
          hiddenAt(el         , boxes           , self        )          {
    const sized = boxes.filter((b) => b.width > 0 && b.height > 0);
    if (sized.length === 0) return true;
    if (this.transparent(el)) return true;
    if (el.closest("[inert]")) return true;
    const win = this.doc.defaultView ;
    const r = union(sized);
    if (r.right + win.scrollX <= 0 || r.bottom + win.scrollY <= 0) return true;
    if (this.clipped(el, r)) return true;
    if (getComputedStyle(el).pointerEvents === "none") return false;
    let inView = false;
    for (const b of sized) {
      for (const [fx, fy] of SAMPLES) {
        const x = b.x + b.width * fx;
        const y = b.y + b.height * fy;
        if (x < 0 || y < 0 || x >= win.innerWidth || y >= win.innerHeight) continue;
        inView = true;
        const hit = deepElementFromPoint(this.doc, x, y);
        if (self.some((s) => contains(s, hit))) return false;
      }
    }
    // Out of the viewport entirely: scrolling can bring it into view.
    return inView;
  }

  /** Whether an overflow-clipping ancestor cuts the box away entirely. */
          clipped(el         , r         )          {
    const scroller = this.doc.scrollingElement;
    for (let p = flatParent(el); p && isElement(p); p = flatParent(p)) {
      if (p === scroller || p === this.doc.body) continue;
      const st = getComputedStyle(p);
      if (st.overflowX === "visible" && st.overflowY === "visible") continue;
      const c = p.getBoundingClientRect();
      const outX = st.overflowX !== "visible" && (r.right <= c.left || r.left >= c.right);
      const outY = st.overflowY !== "visible" && (r.bottom <= c.top || r.top >= c.bottom);
      if (outX || outY) return true;
    }
    return false;
  }

          visit(n      , out            , absorbText         )       {
    if (isText(n)) {
      if (!absorbText) this.text(n, out);
      return;
    }
    if (!isElement(n)) return;
    if (excluded(n)) return;
    const style = getComputedStyle(n);
    if (n.shadowRoot) this.shadowRoots.push(n.shadowRoot);
    const role = roleOf(n);
    const contents = style.display === "contents";
    const rendered = contents || n.checkVisibility({ visibilityProperty: true });
    if (role === GENERIC || !rendered) {
      for (const c of flatChildren(n)) this.visit(c, out, absorbText);
      return;
    }
    // display: contents has no box of its own; use the box of what it holds.
    let boxes           ;
    if (contents) {
      const range = this.doc.createRange();
      range.selectNodeContents(n);
      boxes = [...range.getClientRects()];
    } else {
      boxes = [...n.getClientRects()];
    }
    const r = boxes.length ? union(boxes) : n.getBoundingClientRect();
    const node           = {
      id: this.id(n),
      role,
      name: nameOf(n, role),
      states: statesOf(n, role, this.hiddenAt(n, boxes, [n]), this.focused),
      actions: actionsOf(n, role),
      bounds: boundsOf(r),
      children: [],
    };
    const value = valueOf(n, role);
    if (value !== undefined) node.value = value;
    this.emitted.set(n, node.id);
    out.push(node);
    if (LEAF.has(role)) return;
    const absorb = NAME_FROM_CONTENT.has(role);
    for (const c of flatChildren(n)) this.visit(c, node.children, absorb);
  }

          text(t      , out            )       {
    const name = collapse(t.data);
    if (!name) return;
    const parent = flatParent(t);
    if (!parent || !isElement(parent)) return;
    if (getComputedStyle(parent).visibility !== "visible") return;
    const range = this.doc.createRange();
    range.selectNodeContents(t);
    const boxes = [...range.getClientRects()];
    if (boxes.length === 0) return;
    const r = range.getBoundingClientRect();
    // The hit-test lands on the light-DOM parent even when the text is slotted.
    const self = t.parentElement && t.parentElement !== parent ? [parent, t.parentElement] : [parent];
    const node           = {
      id: this.id(t),
      role: "text",
      name,
      states: this.hiddenAt(parent, boxes, self) ? ["hidden"] : [],
      actions: [],
      bounds: boundsOf(r),
      children: [],
    };
    this.emitted.set(t, node.id);
    out.push(node);
  }
}

/**
 * Starts the tree probe on a document: builds the tree (version 1), watches
 * for changes, and sends a versioned diff whenever what a user can perceive
 * changes.
 */
function createTreeProbe(doc          , send                           )            {
  const win = doc.defaultView ;
  const ids = new WeakMap              ();
  const counter = { n: 1 };
  const observed = new WeakSet      ();
  const observer = new win.MutationObserver(schedule);
  const options                       = { subtree: true, childList: true, attributes: true, characterData: true };

  let emitted = new Map              ();
  let version = 1;
  let current = build();
  let pending                    ;

  function build()           {
    const b = new Builder(doc, ids, counter);
    const root = b.build();
    emitted = b.emitted;
    for (const sr of b.shadowRoots) {
      if (!observed.has(sr)) {
        observed.add(sr);
        observer.observe(sr, options);
        // Scroll does not cross shadow boundaries, so listen in each root.
        sr.addEventListener("scroll", schedule, true);
      }
    }
    return root;
  }

  function flush()       {
    if (pending !== undefined) {
      win.clearTimeout(pending);
      pending = undefined;
    }
    const next = build();
    const diff = diffTrees(version, version + 1, current, next);
    current = next;
    if (diff.ops.length) {
      version += 1;
      send({ type: "tree.diff", diff });
    }
  }

  function schedule()       {
    if (pending === undefined) pending = win.setTimeout(flush, 0);
  }

  observer.observe(doc, options);
  // Changes that mutate nothing in the DOM. Property writes from script
  // (input.value = ...) and late custom-element upgrades raise no event at
  // all; snapshot() and hitTest() always rebuild, so they still see them.
  const docEvents = [
    "input",
    "change",
    "focusin",
    "focusout",
    "scroll",
    "toggle",
    "pointerover",
    "pointerout",
    "transitionstart",
    "transitionend",
    "animationstart",
    "animationend",
    "load",
  ];
  for (const e of docEvents) doc.addEventListener(e, schedule, true);
  win.addEventListener("resize", schedule);
  doc.fonts?.addEventListener("loadingdone", schedule);

  return {
    snapshot() {
      flush();
      return { version, root: structuredClone(current) };
    },
    hitTest(x, y) {
      flush();
      let n              = deepElementFromPoint(doc, x, y);
      if (!n) return null;
      for (; n; n = flatParent(n)) {
        const id = emitted.get(n);
        if (id) return id;
      }
      return current.id;
    },
    stop() {
      observer.disconnect();
      for (const e of docEvents) doc.removeEventListener(e, schedule, true);
      win.removeEventListener("resize", schedule);
      doc.fonts?.removeEventListener("loadingdone", schedule);
      if (pending !== undefined) win.clearTimeout(pending);
    },
  };
}

// ---------------------------------------------------------------------------
// Diffing: the same rules as crates/plumb-semantic/src/diff.rs.

function walk(n          , out             = [])             {
  out.push(n);
  for (const c of n.children) walk(c, out);
  return out;
}

function uniqueIds(root          )              {
  const ids = new Set        ();
  for (const n of walk(root)) {
    if (ids.has(n.id)) throw new Error(`node id ${n.id} appears more than once in the tree`);
    ids.add(n.id);
  }
  return ids;
}

function parents(root          )                             {
  const out = new Map                       ();
  const go = (n          , p               ) => {
    out.set(n.id, p);
    for (const c of n.children) go(c, n.id);
  };
  go(root, null);
  return out;
}

function sameBounds(a        , b        )          {
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

function sameList(a          , b          )          {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

/** The indices of one longest strictly increasing subsequence of xs. */
function longestIncreasing(xs          )              {
  const tails           = [];
  const prev                         = [];
  xs.forEach((x, i) => {
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (xs[tails[mid] ]  < x) lo = mid + 1;
      else hi = mid;
    }
    prev[i] = lo > 0 ? tails[lo - 1] : undefined;
    tails[lo] = i;
  });
  const keep = new Set        ();
  for (let at = tails.at(-1); at !== undefined; at = prev[at]) keep.add(at);
  return keep;
}

function changed(o          , n          )                         {
  const f             = {};
  if (o.role !== n.role) f.role = n.role;
  if (o.name !== n.name) f.name = n.name;
  if (o.value !== n.value && n.value !== undefined) f.value = n.value;
  if (!sameList(o.states, n.states)) f.states = [...n.states];
  if (!sameList(o.actions, n.actions)) f.actions = [...n.actions];
  if (!sameBounds(o.bounds, n.bounds)) f.bounds = { ...n.bounds };
  return Object.keys(f).length ? f : undefined;
}

/**
 * The ops that turn `old` into `next`. Removes come first, then adds and
 * changes in document order of `next`, each add at its final index. Nodes
 * that changed parent, fell out of the longest run of siblings still in
 * order, lost their value or changed owner are removed and added again.
 */
function diffTrees(from        , to        , old          , next          )           {
  if (old.id !== next.id) throw new Error(`cannot diff trees with different roots (${old.id} and ${next.id})`);
  uniqueIds(old);
  uniqueIds(next);
  const oldParents = parents(old);
  const newParents = parents(next);
  const oldNodes = new Map(walk(old).map((n) => [n.id, n]));

  const replaced = new Set        ();
  const mark = (n          ) => {
    const o = oldNodes.get(n.id);
    if (o) {
      if (
        (o.value !== undefined && n.value === undefined) ||
        o.owner !== n.owner ||
        oldParents.get(n.id) !== newParents.get(n.id)
      ) {
        replaced.add(n.id);
      }
      const kept = n.children.map((c) => c.id).filter((id) => oldParents.get(id) === n.id);
      const oldPos = new Map(o.children.map((c, i) => [c.id, i]));
      const stay = longestIncreasing(kept.map((id) => oldPos.get(id) ));
      kept.forEach((id, i) => {
        if (!stay.has(i)) replaced.add(id);
      });
    }
    n.children.forEach(mark);
  };
  mark(next);
  if (replaced.has(next.id)) throw new Error(`the root ${next.id} changed in a way a diff cannot say`);

  const ops           = [];
  const removes = (o          ) => {
    for (const c of o.children) {
      if (!newParents.has(c.id) || replaced.has(c.id)) ops.push({ op: "remove", id: c.id });
      else removes(c);
    }
  };
  const addsAndChanges = (n          ) => {
    const o = oldNodes.get(n.id);
    const fields = o && changed(o, n);
    if (fields) ops.push({ op: "change", id: n.id, fields });
    n.children.forEach((c, index) => {
      if (!oldNodes.has(c.id) || replaced.has(c.id)) {
        ops.push({ op: "add", parent: n.id, index, node: structuredClone(c) });
      } else addsAndChanges(c);
    });
  };
  removes(old);
  addsAndChanges(next);
  return { from_version: from, to_version: to, ops };
}

function findIn(n          , id        )                       {
  if (n.id === id) return n;
  for (const c of n.children) {
    const f = findIn(c, id);
    if (f) return f;
  }
  return undefined;
}

/** A copy of `root` with the diff's ops applied in order. Throws on a bad op. */
function applyDiff(root          , diff          )           {
  const r = structuredClone(root);
  const ids = uniqueIds(r);
  for (const op of diff.ops) {
    if (op.op === "add") {
      const p = findIn(r, op.parent);
      if (!p) throw new Error(`add: no parent ${op.parent}`);
      if (op.index > p.children.length) throw new Error(`add: index ${op.index} is past the end of ${op.parent}`);
      for (const n of walk(op.node)) {
        if (ids.has(n.id)) throw new Error(`add: node id ${n.id} is already in the tree`);
        ids.add(n.id);
      }
      p.children.splice(op.index, 0, structuredClone(op.node));
    } else if (op.op === "remove") {
      if (op.id === r.id) throw new Error("remove: the root cannot be removed");
      const take = (n          )                       => {
        const i = n.children.findIndex((c) => c.id === op.id);
        if (i >= 0) return n.children.splice(i, 1)[0];
        for (const c of n.children) {
          const t = take(c);
          if (t) return t;
        }
        return undefined;
      };
      const gone = take(r);
      if (!gone) throw new Error(`remove: no node ${op.id}`);
      for (const n of walk(gone)) ids.delete(n.id);
    } else {
      const n = findIn(r, op.id);
      if (!n) throw new Error(`change: no node ${op.id}`);
      Object.assign(n, structuredClone(op.fields));
    }
  }
  return r;
}
