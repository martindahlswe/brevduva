// The menu bar icon (a Mac) and the tray icon (Windows, Linux): what they show, worked out from what the page tells the
// app (NCMail 0.11.2 and later: window.brevduvaDesktop.setMenuBar). The page sends each Inbox's unread count and the
// meetings from now to the end of tomorrow; the countdown is worked out here every minute, so the page needs no timer.
// Nothing here uses Electron, so it can be tested on its own (test/menubar.test.ts); src/main.ts draws it.

export type MenuBarState = {
  mail: { accountId: string; name: string; unread: number }[];
  events: { id: string; title: string; start: string; end: string; where?: string; joinable: boolean }[];
};
export type MenuBarAction =
  | { kind: "event"; id: string }
  | { kind: "join"; id: string }
  | { kind: "inbox"; accountId: string }
  | { kind: "compose" }
  | { kind: "new-event" };

/** A line of the menu: a heading (not clickable), an action for the page, or a separator. */
export type MenuLine = { label: string; action?: MenuBarAction; bold?: boolean } | { separator: true };

export type MenuBarView = {
  /** Next to the icon in a Mac's menu bar ("" for none): "4 · Standup in 12 min". */
  title: string;
  /** The tray icon's tooltip: "Brevduva · 4 unread · Standup in 12 min". */
  tooltip: string;
  /** Unread mail in all the Inboxes, for the count on the icon. */
  unread: number;
  /** The menu's lines about mail and meetings (the app adds its own: Open, updates, Quit). */
  lines: MenuLine[];
  /** When the view changes by itself (a meeting starts or ends, a minute passes in a countdown): the time to work it out again. */
  refreshAt: number | null;
};

/** The state as sent by the page, or null when it is not one (anything from the page is checked). */
export function parseMenuBarState(v: unknown): MenuBarState | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  if (!Array.isArray(o.mail) || !Array.isArray(o.events)) return null;
  const str = (x: unknown, max = 200) => (typeof x === "string" ? x.replace(/\s+/g, " ").trim().slice(0, max) : "");
  const mail = o.mail.slice(0, 20).flatMap((m) => {
    const a = m as Record<string, unknown>;
    const unread = Number(a?.unread);
    return a && str(a.accountId) && Number.isFinite(unread) ? [{ accountId: str(a.accountId), name: str(a.name, 80) || "Mail", unread: Math.max(0, Math.floor(unread)) }] : [];
  });
  const events = o.events.slice(0, 20).flatMap((x) => {
    const e = x as Record<string, unknown>;
    if (!e || !str(e.id) || Number.isNaN(Date.parse(str(e.start))) || Number.isNaN(Date.parse(str(e.end)))) return [];
    const where = str(e.where, 80);
    return [{ id: str(e.id), title: str(e.title, 120) || "(No title)", start: str(e.start), end: str(e.end), ...(where ? { where } : {}), joinable: e.joinable === true }];
  });
  return { mail, events };
}

const MIN = 60_000;
const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
/** Cut a meeting's name for the menu bar, at a word when one is near. */
const short = (t: string, max = 22) => {
  if (t.length <= max) return t;
  const cut = t.slice(0, max - 1);
  const at = cut.lastIndexOf(" ");
  return `${(at > max / 2 ? cut.slice(0, at) : cut).replace(/[\s,;:.(-]+$/, "")}…`;
};

/**
 * What the icon and its menu show at `now`. `clock` writes a time of day ("10:00"); the app passes one in the system's
 * format (tests pass a fixed one). `total` is the unread count to show, when the app knows it from elsewhere.
 */
export function menuBarView(state: MenuBarState | null, now: number, clock: (t: number) => string, total?: number): MenuBarView {
  // the service's own count when the app has one (it is there before the page has said anything)
  const unread = total ?? (state?.mail ?? []).reduce((n, m) => n + m.unread, 0);
  const today = new Date(now);
  const events = (state?.events ?? [])
    .map((e) => ({ ...e, s: Date.parse(e.start), e: Date.parse(e.end) }))
    .filter((e) => e.e > now)
    .sort((a, b) => a.s - b.s);
  const next = events[0];
  const lines: MenuLine[] = [];
  let soon = ""; // for the title and the tooltip: "Standup in 12 min"
  let refreshAt: number | null = null;
  const later = (t: number) => { if (t > now && (refreshAt === null || t < refreshAt)) refreshAt = t; };

  if (next) {
    const going = next.s <= now;
    const mins = Math.ceil((next.s - now) / MIN);
    const onToday = sameDay(new Date(next.s), today);
    const span = `${clock(next.s)}–${clock(next.e)}`;
    const when = going ? `Now · until ${clock(next.e)}`
      : mins <= 60 ? `In ${mins} min · ${span}`
      : onToday ? `Today · ${span}`
      : `Tomorrow · ${span}`;
    if (onToday || going) soon = going ? `${short(next.title)} now` : mins <= 60 ? `${short(next.title)} in ${mins} min` : `${short(next.title)} at ${clock(next.s)}`;
    lines.push({ label: when }, { label: next.title, action: { kind: "event", id: next.id } });
    if (next.where) lines.push({ label: next.where });
    if (next.joinable) lines.push({ label: "Join Meeting", action: { kind: "join", id: next.id }, bold: true });
    // the countdown moves each minute in the last hour; otherwise the view changes when the meeting starts or ends
    if (going) later(next.e);
    else if (mins <= 60) later(next.s - (mins - 1) * MIN);
    else later(next.s - 60 * MIN);
    const rest = events.slice(1).filter((e) => sameDay(new Date(e.s), new Date(onToday || going ? now : next.s))).slice(0, 5);
    if (rest.length) {
      lines.push({ separator: true }, { label: onToday || going ? "Later Today" : "Later Tomorrow" });
      for (const e of rest) lines.push({ label: `${clock(e.s)}   ${e.title}`, action: { kind: "event", id: e.id } });
    }
    for (const e of events.slice(1)) later(e.s - 60 * MIN);
  } else lines.push({ label: "No more meetings today" });
  // at midnight "today" and "tomorrow" move on
  const midnight = new Date(today); midnight.setHours(24, 0, 0, 0);
  later(midnight.getTime());

  lines.push({ separator: true }, { label: "Mail" });
  for (const m of state?.mail ?? []) lines.push({ label: m.unread ? `${m.name} — ${m.unread} unread` : m.name, action: { kind: "inbox", accountId: m.accountId } });
  lines.push({ label: "New Message", action: { kind: "compose" } }, { label: "New Event", action: { kind: "new-event" } });

  const parts = [unread ? `${unread} unread` : "", soon].filter(Boolean);
  return {
    title: [unread ? String(unread) : "", soon].filter(Boolean).join(" · "),
    tooltip: ["Brevduva", ...parts].join(" · "),
    unread,
    lines,
    refreshAt,
  };
}

/** The name of the count image for `n` unread (build/tray/tray-<name>.png), or null for none. */
export const countName = (n: number) => (n <= 0 ? null : n > 9 ? "9plus" : String(n));
