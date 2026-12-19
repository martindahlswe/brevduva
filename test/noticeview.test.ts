// The update notice drawn in the window (src-tauri/notice/view.ts): its words in Swedish when the page speaks Swedish, a card
// in the corner or a button in the page's header that drops the card down, and what the buttons and Escape do. The page
// here is a small stand-in with just what the notice uses.
import { test, mock } from "node:test";
import assert from "node:assert/strict";
import { HEADER_SLOT, noticeContent, showNotice, type NoticeAction } from "../src-tauri/notice/view.ts";
import type { Notice } from "../src-tauri/notice/state.ts";

type Listener = (e: any) => void;
class El {
  children: El[] = []; parentNode: El | null = null; shadowRoot: El | null = null;
  attrs: Record<string, string> = {}; listeners: Record<string, Listener[]> = {};
  style: Record<string, string> & { setProperty?: (k: string, v: string) => void } = {};
  className = ""; id = ""; textContent = ""; innerHTML = ""; hidden = false; type = ""; title = "";
  activeElement: El | null = null;
  tagName: string; doc: FakeDoc;
  constructor(tagName: string, doc: FakeDoc) { this.tagName = tagName; this.doc = doc; this.style.setProperty = (k, v) => { this.style[k] = v; }; }
  append(...nodes: El[]) { for (const n of nodes) { n.parentNode?.children.splice(n.parentNode.children.indexOf(n), 1); n.parentNode = this; this.children.push(n); } }
  remove() { if (this.parentNode) { this.parentNode.children.splice(this.parentNode.children.indexOf(this), 1); this.parentNode = null; } }
  setAttribute(k: string, v: string) { this.attrs[k] = v; }
  getAttribute(k: string) { return this.attrs[k] ?? null; }
  addEventListener(t: string, f: Listener) { (this.listeners[t] ??= []).push(f); }
  removeEventListener(t: string, f: Listener) { this.listeners[t] = (this.listeners[t] ?? []).filter((l) => l !== f); }
  fire(t: string, e: any = {}) { for (const l of this.listeners[t] ?? []) l({ preventDefault() {}, stopPropagation() {}, ...e }); }
  all(): El[] { return [...this.children, ...(this.shadowRoot ? [this.shadowRoot] : [])].flatMap((c) => [c, ...c.all()]); }
  matches(sel: string) { return sel.startsWith(".") ? this.className.split(" ").includes(sel.slice(1)) : sel.startsWith("[") ? this.attrs["data-ncmail-slot"] === "header-end" : this.tagName === sel; }
  querySelector(sel: string) { return this.all().find((e) => e.matches(sel)) ?? null; }
  querySelectorAll(sel: string) { return this.all().filter((e) => e.matches(sel)); }
  contains(n: El | null) { return !!n && (n === this || this.all().includes(n)); }
  attachShadow() { this.shadowRoot = new El("#shadow", this.doc); return this.shadowRoot; }
  focus() { this.doc.focused = this; let root: El = this; while (root.parentNode) root = root.parentNode; if (root.tagName === "#shadow") root.activeElement = this; }
  get isConnected() { return this.doc.body.contains(this); }
  getBoundingClientRect() { return this.className.includes("pill") ? { left: 900, top: 8, bottom: 34, width: 120 } : { left: Number.parseFloat(this.style.left ?? "0"), top: Number.parseFloat(this.style.top ?? "0") }; }
}
class FakeDoc {
  body = new El("body", this); focused: El | null = null;
  documentElement = { lang: "en" };
  listeners: Record<string, Listener[]> = {};
  defaultView = { innerWidth: 1200, listeners: {} as Record<string, Listener[]>, addEventListener(t: string, f: Listener) { (this.listeners[t] ??= []).push(f); }, removeEventListener(t: string, f: Listener) { this.listeners[t] = (this.listeners[t] ?? []).filter((l) => l !== f); } };
  createElement(tag: string) { return new El(tag, this); }
  getElementById(id: string) { return this.body.all().find((e) => e.id === id) ?? null; }
  querySelector(sel: string) { return this.body.querySelector(sel); }
  addEventListener(t: string, f: Listener) { (this.listeners[t] ??= []).push(f); }
  removeEventListener(t: string, f: Listener) { this.listeners[t] = (this.listeners[t] ?? []).filter((l) => l !== f); }
}

const available: Notice = { kind: "available", version: "1.7.0", current: "1.6.0" };
const ready: Notice = { kind: "ready", version: "1.7.0" };
const updated: Notice = { kind: "updated", version: "1.7.0", highlights: ["Faster search", "Calendar sharing"] };
const labels = (root: El) => root.querySelectorAll("button").filter((b) => b.parentNode?.className === "actions").map((b) => b.textContent);

test("when the page speaks Swedish, so does the notice", () => {
  (globalThis as any).document = { documentElement: { lang: "sv" } };
  try {
    const a = noticeContent(available);
    assert.deepEqual([a.pill, a.title, a.text], ["Uppdatera till 1.7.0", "Brevduva 1.7.0 finns.", "Du har 1.6.0."]);
    assert.deepEqual(a.buttons.map((b) => b.label), ["Ladda ner", "Versionsinformation", "Senare"]);
    const r = noticeContent(ready);
    assert.deepEqual([r.pill, r.title], ["Starta om och uppdatera", "Brevduva 1.7.0 är klar."]);
    assert.deepEqual(r.buttons.map((b) => [b.action, b.label]), [["restart", "Starta om nu"], ["later", "Senare"]]);
    const u = noticeContent(updated);
    assert.deepEqual([u.pill, u.title, u.list, u.dismiss], ["Nytt i 1.7.0", "Uppdaterad till 1.7.0", updated.highlights, "close"]);
    assert.deepEqual(u.buttons.map((b) => b.label), ["Alla ändringar"]);
  } finally {
    delete (globalThis as any).document;
  }
  assert.equal(noticeContent(updated).title, "Updated to 1.7.0");
});

test("without a place in the header, the notice is a card in the corner", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const doc = new FakeDoc();
    const acts: NoticeAction[] = [];
    showNotice(doc as any, available, (a) => acts.push(a));
    const host = doc.getElementById("brevduva-update-notice")!;
    assert.equal(host.parentNode, doc.body);
    const root = host.shadowRoot!;
    const card = root.querySelector(".card")!;
    assert.equal(card.attrs.role, "region");
    assert.equal(card.attrs["aria-label"], "Brevduva update");
    assert.equal(root.querySelector("h2")!.textContent, "Brevduva 1.7.0 is available.");
    assert.equal(root.querySelector(".muted")!.textContent, "You have 1.6.0.");
    assert.deepEqual(labels(root), ["Download", "Release notes", "Later"]);
    assert.equal(root.querySelector(".pill"), null);
    root.querySelector(".primary")!.fire("click");
    root.querySelector(".close")!.fire("click");
    card.fire("keydown", { key: "Escape" });
    card.fire("keydown", { key: "Enter" });
    assert.deepEqual(acts, ["download", "later", "later"]);
    assert.equal(doc.focused, null); // never takes the focus by itself
    // read out once, a moment after it appears
    assert.equal(root.querySelector(".sr")!.textContent, "");
    mock.timers.tick(50);
    assert.equal(root.querySelector(".sr")!.textContent, "Brevduva 1.7.0 is available. You have 1.6.0.");

    // replaced: one card, the new words, and the focus stays in it if it was there
    root.querySelector(".primary")!.focus();
    showNotice(doc as any, updated, (a) => acts.push(a));
    assert.equal(root.querySelectorAll(".card").length, 1);
    assert.deepEqual(root.querySelectorAll("li").map((l) => l.textContent), updated.highlights);
    assert.deepEqual(labels(root), ["All changes"]);
    assert.equal((doc.focused as El | null)?.textContent, "All changes");
    root.querySelector(".close")!.fire("click");
    assert.equal(acts.at(-1), "close");

    // put away: gone, and the focus goes back where it came from
    const before = doc.createElement("button");
    doc.body.append(before);
    host.fire("focusin", { relatedTarget: before });
    showNotice(doc as any, null, () => {});
    assert.equal(doc.getElementById("brevduva-update-notice"), null);
    assert.equal(doc.focused, before);
    showNotice(doc as any, null, () => {}); // nothing shown: nothing to do
  } finally {
    mock.timers.reset();
  }
});

test("with a place in the header, the notice is a button there that drops the card down", () => {
  const doc = new FakeDoc();
  const slot = doc.createElement("div");
  slot.setAttribute("data-ncmail-slot", "header-end");
  doc.body.append(slot);
  assert.equal(doc.querySelector(HEADER_SLOT), slot);
  const acts: NoticeAction[] = [];
  showNotice(doc as any, ready, (a) => acts.push(a));
  const host = doc.getElementById("brevduva-update-notice")!;
  assert.equal(host.parentNode, slot);
  assert.equal(host.style.display, "contents");
  const root = host.shadowRoot!;
  const pill = root.querySelector(".pill")!;
  const card = root.querySelector(".card")!;
  assert.equal(card.className, "card drop");
  assert.equal(pill.querySelector("span")!.textContent, "Restart to update");
  assert.equal(pill.title, "Brevduva 1.7.0 is ready.");
  assert.equal(pill.attrs["aria-controls"], "brevduva-notice-card");
  assert.equal(card.hidden, true);
  assert.equal(pill.attrs["aria-expanded"], "false");

  pill.fire("click");
  assert.equal(card.hidden, false);
  assert.equal(pill.attrs["aria-expanded"], "true");
  // under the button, inside the window, with the arrow pointing at it
  assert.equal(card.style.top, "44px");
  assert.equal(card.style.left, "640px");
  assert.equal(card.style["--arrow"], "314px");

  // Escape folds it back and returns to the button; a click elsewhere folds it too
  card.fire("keydown", { key: "Escape" });
  assert.equal(card.hidden, true);
  assert.equal(doc.focused, pill);
  pill.fire("click");
  doc.listeners.pointerdown!.forEach((l) => l({ composedPath: () => [doc.body] }));
  assert.equal(card.hidden, true);
  pill.fire("click");
  doc.listeners.pointerdown!.forEach((l) => l({ composedPath: () => [host] })); // inside: stays open
  assert.equal(card.hidden, false);
  doc.defaultView.innerWidth = 800;
  doc.defaultView.listeners.resize!.forEach((l) => l({}));
  assert.equal(card.style.left, "408px");

  root.querySelector(".primary")!.fire("click");
  assert.deepEqual(acts, ["restart"]);

  // the same notice again keeps the card open; another one replaces it, and the old listeners go
  showNotice(doc as any, ready, (a) => acts.push(a));
  assert.equal(root.querySelector(".card")!.hidden, false);
  assert.equal(doc.listeners.pointerdown!.length, 1);
  showNotice(doc as any, available, (a) => acts.push(a));
  assert.equal(root.querySelector(".card")!.hidden, true);
  assert.equal(root.querySelectorAll(".pill").length, 1);
  showNotice(doc as any, null, () => {});
  assert.equal(doc.listeners.pointerdown!.length, 0);
  assert.equal(doc.defaultView.listeners.resize!.length, 0);
});

test("a page without a body yet shows nothing", () => {
  const doc = new FakeDoc();
  (doc as any).body = null;
  (doc as any).getElementById = () => null;
  showNotice(doc as any, available, () => {});
});
