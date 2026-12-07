// Draws the update notice inside the window, from the preload script, without anything from NCMail: a card in a shadow
// root at the end of the page, so the page's styles do not reach in. The page's look still does: its colours are CSS
// variables on the root element (--color-main-background, --color-primary-element and the rest, light or dark, with the
// system's accent colour when the theme follows it), and variables are inherited into a shadow root. Before the page has
// set them (or in another page) the system's light or dark colours are used.
import type { Notice } from "./notice.ts";

export type NoticeAction = "download" | "notes" | "restart" | "later" | "changes" | "close";

const CSS = `
:host { all: initial; }
.card {
  position: fixed; right: 16px; bottom: 16px; z-index: 2147483647; box-sizing: border-box;
  width: min(380px, calc(100vw - 32px)); max-height: calc(100vh - 32px); overflow: auto;
  padding: 14px 14px 12px 16px; border-radius: var(--border-radius-large, 10px);
  background: var(--color-main-background, Canvas); color: var(--color-main-text, CanvasText);
  border: 1px solid color-mix(in srgb, currentColor 16%, transparent);
  box-shadow: 0 8px 28px rgb(0 0 0 / .22), 0 1px 3px rgb(0 0 0 / .12);
  font: 13px/1.45 var(--font-face, system-ui, -apple-system, "Segoe UI", sans-serif);
  color-scheme: inherit;
}
.head { display: flex; align-items: flex-start; gap: 8px; }
h2 { flex: 1; margin: 2px 0 0; font-size: 14px; font-weight: 600; line-height: 1.35; }
p, ul { margin: 6px 0 0; }
.muted { color: var(--color-text-maxcontrast, GrayText); }
ul { padding-left: 18px; }
li + li { margin-top: 3px; }
.actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; margin-top: 12px; }
button { font: inherit; font-weight: 500; cursor: pointer; border-radius: var(--border-radius-element, 6px); padding: 5px 12px; min-height: 30px;
  color: inherit; background: transparent; border: 1px solid color-mix(in srgb, currentColor 28%, transparent); }
button:hover { background: color-mix(in srgb, currentColor 8%, transparent); }
button.primary { background: var(--color-primary-element, AccentColor); color: var(--color-primary-element-text, AccentColorText); border-color: transparent; }
button.primary:hover { background: color-mix(in srgb, var(--color-primary-element, AccentColor) 88%, black); }
button.close { border: 0; padding: 0; width: 28px; min-height: 28px; margin: -4px -4px 0 0; font-size: 18px; line-height: 1; color: var(--color-text-maxcontrast, GrayText); }
button:focus-visible { outline: 2px solid var(--color-primary-element, AccentColor); outline-offset: 2px; }
.sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
@media (prefers-reduced-motion: no-preference) { .card { animation: in .18s ease-out; } @keyframes in { from { opacity: 0; transform: translateY(8px); } } }
@media (forced-colors: active) { .card { border-color: CanvasText; } button.primary { border: 1px solid ButtonText; } }
`;

/** The words and buttons of each notice. */
export function noticeContent(n: Notice): { title: string; text?: string; list?: string[]; buttons: { action: NoticeAction; label: string; primary?: boolean }[]; dismiss: NoticeAction } {
  if (n.kind === "available") return {
    title: `Brevduva ${n.version} is available.`, text: `You have ${n.current}.`,
    buttons: [{ action: "download", label: "Download", primary: true }, { action: "notes", label: "Release notes" }, { action: "later", label: "Later" }], dismiss: "later",
  };
  if (n.kind === "ready") return {
    title: `Brevduva ${n.version} is ready.`, text: "Restart to update, or it installs when you quit.",
    buttons: [{ action: "restart", label: "Restart now", primary: true }, { action: "later", label: "Later" }], dismiss: "later",
  };
  return {
    title: `Updated to ${n.version}`, list: n.highlights,
    buttons: [{ action: "changes", label: "All changes" }], dismiss: "close",
  };
}

/**
 * Shows `n` (or nothing for null), replacing what was shown. `act` is called with what the user chose. The notice never
 * takes the focus by itself: it is the last stop of Tab and a landmark ("Brevduva update"), screen readers announce it,
 * and Escape inside it does what Later (or Close) does. Focus moves back to where it came from when it goes away.
 */
export function showNotice(doc: Document, n: Notice | null, act: (a: NoticeAction) => void) {
  let host = doc.getElementById("brevduva-update-notice");
  if (!n) {
    if (host) { const back = (host as any).__returnFocus as HTMLElement | undefined; const had = host.shadowRoot?.activeElement; host.remove(); if (had && back?.isConnected) back.focus(); }
    return;
  }
  if (!doc.body) return;
  if (!host) {
    host = doc.createElement("div");
    host.id = "brevduva-update-notice";
    const root = host.attachShadow({ mode: "open" });
    const style = doc.createElement("style");
    style.textContent = CSS;
    root.append(style);
    host.addEventListener("focusin", (e) => { const from = (e as FocusEvent).relatedTarget as HTMLElement | null; if (from && !host!.contains(from)) (host as any).__returnFocus = from; });
    doc.body.append(host);
  }
  const root = host.shadowRoot!;
  const c = noticeContent(n);
  const hadFocus = !!root.activeElement;
  root.querySelector(".card")?.remove();

  const card = doc.createElement("section");
  card.className = "card";
  card.setAttribute("role", "region");
  card.setAttribute("aria-label", "Brevduva update");
  card.addEventListener("keydown", (e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); act(c.dismiss); } });

  const head = doc.createElement("div");
  head.className = "head";
  const h = doc.createElement("h2");
  h.id = "brevduva-notice-title";
  h.textContent = c.title;
  const close = doc.createElement("button");
  close.className = "close";
  close.type = "button";
  close.setAttribute("aria-label", "Close");
  close.title = "Close";
  close.textContent = "×";
  close.addEventListener("click", () => act(c.dismiss));
  head.append(h, close);
  card.append(head);

  if (c.text) { const p = doc.createElement("p"); p.className = "muted"; p.textContent = c.text; card.append(p); }
  if (c.list?.length) {
    const ul = doc.createElement("ul");
    for (const t of c.list) { const li = doc.createElement("li"); li.textContent = t; ul.append(li); }
    card.append(ul);
  }
  const actions = doc.createElement("div");
  actions.className = "actions";
  for (const b of c.buttons) {
    const el = doc.createElement("button");
    el.type = "button";
    el.textContent = b.label;
    if (b.primary) el.className = "primary";
    el.addEventListener("click", () => act(b.action));
    actions.append(el);
  }
  card.append(actions);

  // read out once when it appears or changes, without moving the focus
  const live = doc.createElement("div");
  live.className = "sr";
  live.setAttribute("role", "status");
  card.append(live);
  root.append(card);
  setTimeout(() => { live.textContent = [c.title, c.text, ...(c.list ?? [])].filter(Boolean).join(" "); }, 50);
  if (hadFocus) (actions.querySelector("button") as HTMLElement | null)?.focus();
}
