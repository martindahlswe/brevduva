import type { MenuBarState } from "./embed.ts";
import { meetingIn } from "./meetingLink.ts";
import { type Bases, talkLinkIn } from "./talkLink.ts";
import { t } from "./i18n.ts";

/**
 * What a desktop app's menu-bar (tray) icon shows: each account's Inbox unread count and the timed events from now to the end
 * of tomorrow. Built here from what the page already has, without the browser (so it can be tested on its own); the feed that
 * sends it is in menuBar.ts.
 */

/** The parts of an account, an Inbox and an event the menu bar needs. */
export interface BarAccount { id: string; name: string; email: string }
export interface BarFolder { accountId: string; specialUse: string | null; unseen: number }
export interface BarEvent { id: string; title: string; start: string; end: string; allDay: boolean; location: string; description: string; status: string }

const MAX_EVENTS = 20;
/** Longer than this, an event is more of a day than a meeting (a trip, a conference): not in the menu bar. */
const LONGEST = 20 * 3_600_000;

/** The time range to ask the calendar for: early enough for an event still going on now, until the end of tomorrow. */
export function menuBarRange(now: Date) {
  const to = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 2);
  return { from: new Date(+now - LONGEST), to };
}

/** The meeting an event can be joined at: Talk first (as in the calendar, when an event has both), then Teams or Meet. */
export function joinable(e: Pick<BarEvent, "location" | "description">, ncBase: Bases): { talk: string } | { url: string; name: string } | null {
  const talk = talkLinkIn(ncBase, e.location, e.description);
  if (talk) return { talk };
  const m = meetingIn(e.location, e.description);
  return m ? { url: m.url, name: m.name } : null;
}

/** An ISO time with the local offset ("2026-12-08T09:30:00+01:00"). */
export function isoLocal(d: Date) {
  const p = (n: number) => String(Math.trunc(Math.abs(n))).padStart(2, "0");
  const off = -d.getTimezoneOffset();
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}${off >= 0 ? "+" : "-"}${p(off / 60)}:${p(off % 60)}`;
}

export function menuBarState(accounts: BarAccount[], inboxes: BarFolder[], events: BarEvent[], ncBase: Bases, now: Date): MenuBarState {
  const mail = accounts.map((a) => ({
    accountId: a.id,
    name: a.name || a.email, // as the folder list heads it
    unread: inboxes.find((f) => f.accountId === a.id && f.specialUse === "\\Inbox")?.unseen ?? 0,
  }));
  const end = menuBarRange(now).to;
  const seen = new Set<string>();
  const list = events
    .map((e) => ({ e, s: new Date(e.start), en: new Date(e.end) }))
    .filter(({ e, s, en }) => !e.allDay && e.status !== "CANCELLED" && !Number.isNaN(+s) && !Number.isNaN(+en)
      && +en - +s < LONGEST && +en > +now && +s < +end && !seen.has(e.id) && !!seen.add(e.id))
    .sort((a, b) => +a.s - +b.s || +a.en - +b.en)
    .slice(0, MAX_EVENTS)
    .map(({ e, s, en }) => {
      const j = joinable(e, ncBase);
      const place = e.location.replace(/\s+/g, " ").trim();
      const where = j ? ("talk" in j ? "Nextcloud Talk" : t(j.name)) : place;
      return { id: e.id, title: e.title.trim() || t("(no title)"), start: isoLocal(s), end: isoLocal(en), ...(where ? { where } : {}), joinable: !!j };
    });
  return { mail, events: list };
}
