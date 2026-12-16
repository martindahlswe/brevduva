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
/* in the page's header: a button there, and the card dropping down from it */
.pill, .card { -webkit-app-region: no-drag; }
.pill { display: inline-flex; align-items: center; gap: 6px; height: 26px; min-height: 26px; padding: 0 11px 0 9px; border: 0; border-radius: 13px;
  white-space: nowrap; font: 500 12px/1 var(--font-face, system-ui, -apple-system, "Segoe UI", sans-serif);
  background: color-mix(in srgb, var(--color-primary-element, AccentColor) 16%, transparent); color: var(--color-primary-element, AccentColor); }
.pill:hover { background: color-mix(in srgb, var(--color-primary-element, AccentColor) 24%, transparent); }
.pill[aria-expanded="true"] { background: var(--color-primary-element, AccentColor); color: var(--color-primary-element-text, AccentColorText); }
.pill svg { flex: none; }
.card.drop { right: auto; bottom: auto; overflow: visible; max-height: none; }
.card.drop::before { content: ""; position: absolute; top: -6px; left: var(--arrow, 50%); width: 10px; height: 10px; transform: rotate(45deg);
  background: inherit; border-left: inherit; border-top: inherit; }
.card[hidden] { display: none; }
@media (prefers-reduced-motion: no-preference) { .card.drop { animation: drop .14s ease-out; } @keyframes drop { from { opacity: 0; transform: translateY(-6px); } } }
`;

/** Where the page keeps a place for Brevduva in its header (NCMail 0.11.1 and later). Without one the notice is a card in the corner. */
export const HEADER_SLOT = '[data-ncmail-slot="header-end"]';
const ICONS: Record<Notice["kind"], string> = {
  available: '<path d="M12 3v12"/><path d="m7 10 5 5 5-5"/><path d="M5 21h14"/>',
  ready: '<path d="M21 12a9 9 0 1 1-3-6.7"/><path d="M21 3v6h-6"/>',
  updated: '<path d="M12 3l2.6 5.6 6.1.7-4.5 4.2 1.2 6L12 16.6 6.6 19.5l1.2-6L3.3 9.3l6.1-.7z"/>',
  appimage: '<circle cx="12" cy="12" r="9"/><path d="M12 8v5"/><path d="M12 16.5v.01"/>',
};

/** Whether the page speaks Swedish (the app's Settings → Language sets the page's lang: ui/src/main.tsx). */
const swedish = () => typeof document !== "undefined" && document.documentElement.lang === "sv";

/** The words and buttons of each notice. */
export function noticeContent(n: Notice): { pill: string; title: string; text?: string; list?: string[]; buttons: { action: NoticeAction; label: string; primary?: boolean }[]; dismiss: NoticeAction } {
  if (swedish()) return noticeSv(n);
  if (n.kind === "available") return {
    pill: `Update to ${n.version}`, title: `Brevduva ${n.version} is available.`, text: `You have ${n.current}.`,
    buttons: [{ action: "download", label: "Download", primary: true }, { action: "notes", label: "Release notes" }, { action: "later", label: "Later" }], dismiss: "later",
  };
  if (n.kind === "ready") return {
    pill: `Restart to update`, title: `Brevduva ${n.version} is ready.`, text: "Restart to update, or it installs when you quit.",
    buttons: [{ action: "restart", label: "Restart now", primary: true }, { action: "later", label: "Later" }], dismiss: "later",
  };
  if (n.kind === "appimage") return {
    pill: "AppImage: no more updates", title: "Brevduva no longer updates the AppImage.",
    text: "To keep getting updates, install the .deb (Debian, Ubuntu) or the .rpm (Fedora) from the downloads page, or use the Nix package. Your accounts, mail and settings stay as they are.",
    buttons: [{ action: "download", label: "Downloads", primary: true }, { action: "close", label: "Close" }], dismiss: "close",
  };
  return {
    pill: `What's new in ${n.version}`, title: `Updated to ${n.version}`, list: n.highlights,
    buttons: [{ action: "changes", label: "All changes" }], dismiss: "close",
  };
}

/** The same in Swedish. */
function noticeSv(n: Notice): ReturnType<typeof noticeContent> {
  if (n.kind === "available") return {
    pill: `Uppdatera till ${n.version}`, title: `Brevduva ${n.version} finns.`, text: `Du har ${n.current}.`,
    buttons: [{ action: "download", label: "Ladda ner", primary: true }, { action: "notes", label: "Versionsinformation" }, { action: "later", label: "Senare" }], dismiss: "later",
  };
  if (n.kind === "ready") return {
    pill: "Starta om och uppdatera", title: `Brevduva ${n.version} är klar.`, text: "Starta om för att uppdatera, annars installeras den när du avslutar.",
    buttons: [{ action: "restart", label: "Starta om nu", primary: true }, { action: "later", label: "Senare" }], dismiss: "later",
  };
  if (n.kind === "appimage") return {
    pill: "AppImage: inga fler uppdateringar", title: "Brevduva uppdaterar inte längre AppImage-filen.",
    text: "Installera .deb-paketet (Debian, Ubuntu) eller .rpm-paketet (Fedora) från nedladdningssidan, eller använd Nix-paketet, för att fortsätta få uppdateringar. Dina konton, din e-post och dina inställningar finns kvar.",
    buttons: [{ action: "download", label: "Nedladdningar", primary: true }, { action: "close", label: "Stäng" }], dismiss: "close",
  };
  return {
    pill: `Nytt i ${n.version}`, title: `Uppdaterad till ${n.version}`, list: n.highlights,
    buttons: [{ action: "changes", label: "Alla ändringar" }], dismiss: "close",
  };
}

/**
 * Shows `n` (or nothing for null), replacing what was shown. `act` is called with what the user chose.
 *
 * Where the page keeps a place in its header (HEADER_SLOT), the notice is a button there ("Update to 0.12.0") that drops the
 * card down under it; Escape or a click elsewhere folds it away again, and Later or Close puts the notice away. Otherwise it
 * is a card in the window's corner. Either way it never takes the focus by itself: screen readers announce it, the card is
 * a landmark ("Brevduva update"), Escape in the corner card does what Later (or Close) does, and the focus moves back to
 * where it came from when the notice goes away.
 */
export function showNotice(doc: Document, n: Notice | null, act: (a: NoticeAction) => void) {
  let host = doc.getElementById("brevduva-update-notice");
  if (!n) {
    if (host) { const back = (host as any).__returnFocus as HTMLElement | undefined; const had = host.shadowRoot?.activeElement; (host as any).__cleanup?.(); host.remove(); if (had && back?.isConnected) back.focus(); }
    return;
  }
  if (!doc.body) return;
  const slot = doc.querySelector<HTMLElement>(HEADER_SLOT);
  if (!host) {
    host = doc.createElement("div");
    host.id = "brevduva-update-notice";
    const root = host.attachShadow({ mode: "open" });
    const style = doc.createElement("style");
    style.textContent = CSS;
    root.append(style);
    host.addEventListener("focusin", (e) => { const from = (e as FocusEvent).relatedTarget as HTMLElement | null; if (from && !host!.contains(from)) (host as any).__returnFocus = from; });
  }
  const parent = slot ?? doc.body;
  if (host.parentNode !== parent) parent.append(host);
  host.style.display = slot ? "contents" : "";
  const root = host.shadowRoot!;
  const c = noticeContent(n);
  const hadFocus = !!root.activeElement;
  const same = (host as any).__key === `${n.kind}:${n.version}` && (host as any).__inSlot === !!slot;
  (host as any).__key = `${n.kind}:${n.version}`;
  (host as any).__inSlot = !!slot;
  (host as any).__cleanup?.();
  (host as any).__cleanup = undefined;
  const wasOpen = same && !!(host as any).__open;
  root.querySelector(".pill")?.remove();
  root.querySelector(".card")?.remove();
  root.querySelector(".sr")?.remove();

  const card = doc.createElement("section");
  card.className = slot ? "card drop" : "card";
  card.id = "brevduva-notice-card";
  card.setAttribute("role", "region");
  card.setAttribute("aria-label", swedish() ? "Uppdatering av Brevduva" : "Brevduva update");

  const head = doc.createElement("div");
  head.className = "head";
  const h = doc.createElement("h2");
  h.id = "brevduva-notice-title";
  h.textContent = c.title;
  const close = doc.createElement("button");
  close.className = "close";
  close.type = "button";
  close.setAttribute("aria-label", swedish() ? "Stäng" : "Close");
  close.title = swedish() ? "Stäng" : "Close";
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

  if (!slot) {
    card.addEventListener("keydown", (e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); act(c.dismiss); } });
    card.append(live);
    root.append(card);
    if (hadFocus) (actions.querySelector("button") as HTMLElement | null)?.focus();
  } else {
    const pill = doc.createElement("button");
    pill.type = "button";
    pill.className = "pill";
    pill.setAttribute("aria-expanded", "false");
    pill.setAttribute("aria-controls", card.id);
    pill.title = c.title;
    pill.innerHTML = `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[n.kind]}</svg>`;
    const label = doc.createElement("span");
    label.textContent = c.pill;
    pill.append(label);
    const win = doc.defaultView!;
    const place = () => {
      const r = pill.getBoundingClientRect();
      const width = Math.min(380, win.innerWidth - 24);
      const left = Math.max(12, Math.min(win.innerWidth - 12 - width, r.left + r.width / 2 - width + 60));
      const top = r.bottom + 10;
      card.style.top = `${Math.round(top)}px`;
      card.style.left = `${Math.round(left)}px`;
      // a header with a backdrop filter is where a fixed box is placed from: correct by what that moved
      const at = card.getBoundingClientRect();
      if (Math.abs(at.top - top) > 1 || Math.abs(at.left - left) > 1) {
        card.style.top = `${Math.round(2 * top - at.top)}px`;
        card.style.left = `${Math.round(2 * left - at.left)}px`;
      }
      card.style.setProperty("--arrow", `${Math.round(r.left + r.width / 2 - left - 6)}px`);
    };
    const setOpen = (open: boolean, focus?: "card" | "pill") => {
      (host as any).__open = open;
      card.hidden = !open;
      pill.setAttribute("aria-expanded", String(open));
      if (open) place();
      if (focus === "card") (actions.querySelector("button") as HTMLElement | null)?.focus();
      if (focus === "pill") pill.focus();
    };
    pill.addEventListener("click", () => setOpen(card.hidden));
    card.addEventListener("keydown", (e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setOpen(false, "pill"); } });
    const outside = (e: Event) => { if (!card.hidden && !e.composedPath().includes(host!)) setOpen(false); };
    const resize = () => { if (!card.hidden) place(); };
    doc.addEventListener("pointerdown", outside, true);
    win.addEventListener("resize", resize);
    (host as any).__cleanup = () => { doc.removeEventListener("pointerdown", outside, true); win.removeEventListener("resize", resize); };
    root.append(pill, card, live);
    setOpen(wasOpen);
    if (hadFocus) (wasOpen ? (actions.querySelector("button") as HTMLElement | null) : pill)?.focus();
  }
  setTimeout(() => { live.textContent = [c.title, c.text, ...(c.list ?? [])].filter(Boolean).join(" "); }, 50);
}
