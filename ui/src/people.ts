// People on the user's Nextcloud (1.6): whether an address has an account there (for "Message in Talk") and, when
// Settings › Nextcloud allows it, their status (the dot on their picture). Asked in batches: everything asked for within
// a moment goes in one request (core: cloud/people.rs), and the answers are kept a while.
import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { ncParam, useNc, type NcConn } from "./nc.ts";
import { usePref } from "./prefs.ts";

export type NcStatus = "online" | "away" | "dnd" | "busy" | "offline";
export interface NcPerson { user: string; name: string; status?: { status: NcStatus; message: string | null; icon: string | null; clearAt: number | null } }

const WHO_FOR = 30 * 60_000, STATUS_FOR = 60_000, MAX = 50, WAIT = 30;
interface Kept { at: number; status: boolean; person: NcPerson | null }
const kept = new Map<string, Kept>();
const listeners = new Set<() => void>();
const queued = new Map<string, { conn: NcConn | null; status: boolean; emails: Set<string> }>();
const inFlight = new Set<string>();
let timer: ReturnType<typeof setTimeout> | null = null;

const key = (conn: NcConn | null, email: string) => `${conn?.id ?? ""}\n${email}`;
const fresh = (k: Kept | undefined, status: boolean) => !!k && (!status || k.status) && Date.now() - k.at < (status && k.person ? STATUS_FOR : WHO_FOR);

/** What is known now (undefined: not yet asked). */
export function personNow(email: string, conn: NcConn | null, status = false): NcPerson | null | undefined {
  const k = kept.get(key(conn, email.toLowerCase()));
  return k && (!status || k.status) ? k.person : undefined;
}

async function flush() {
  timer = null;
  const batches = [...queued.values()]; queued.clear();
  for (const b of batches) {
    const emails = [...b.emails];
    for (let i = 0; i < emails.length; i += MAX) {
      const part = emails.slice(i, i + MAX);
      const q = `?emails=${encodeURIComponent(part.join(","))}${b.status ? "&status=1" : ""}${ncParam(b.conn, "&")}`;
      try {
        const r = await api<{ people: Record<string, NcPerson> }>(`/nextcloud/people${q}`);
        const at = Date.now();
        for (const e of part) {
          const k = key(b.conn, e), had = kept.get(k);
          if (!b.status && had?.status && fresh(had, true)) continue; // keep the fresher answer that has the status
          kept.set(k, { at, status: b.status, person: r.people[e] ?? null });
        }
      } catch { /* Nextcloud couldn't be asked: nothing is shown, asked again next time */ }
      finally { part.forEach((e) => inFlight.delete(`${key(b.conn, e)}\n${b.status ? 1 : 0}`)); }
      listeners.forEach((l) => l());
    }
  }
}

function ask(email: string, conn: NcConn | null, status: boolean) {
  const k = key(conn, email);
  // a lookup without status in flight doesn't stand in for one with it
  const fk = `${k}\n${status ? 1 : 0}`;
  if (fresh(kept.get(k), status) || inFlight.has(fk)) return;
  inFlight.add(fk);
  const qk = `${conn?.id ?? ""}\n${status ? 1 : 0}`;
  const b = queued.get(qk) ?? { conn, status, emails: new Set<string>() };
  b.emails.add(email); queued.set(qk, b);
  if (!timer) timer = setTimeout(flush, WAIT);
}

/**
 * The person at `email` on `conn` (null: the main Nextcloud): null when they have no account there, undefined while
 * not known. `status`: their status too, if Settings › Nextcloud shows statuses. `when`: ask only once true (a row that
 * has scrolled into view). Statuses are asked again each minute while shown.
 */
export function usePerson(email: string | null | undefined, conn: NcConn | null, opts: { status?: boolean; when?: boolean } = {}): NcPerson | null | undefined {
  const nc = useNc();
  const [showStatus] = usePref("ncStatus");
  const status = !!opts.status && showStatus;
  const e = email?.trim().toLowerCase() || "";
  const on = !!e && nc.connected && (opts.when ?? true);
  const [, bump] = useState(0);
  useEffect(() => {
    if (!on) return;
    const l = () => bump((n) => n + 1);
    listeners.add(l);
    ask(e, conn, status);
    const again = status ? setInterval(() => ask(e, conn, true), STATUS_FOR) : null;
    return () => { listeners.delete(l); if (again) clearInterval(again); };
  }, [on, e, conn?.id, status]);
  if (!on) return undefined;
  const p = personNow(e, conn, status);
  return p && !status ? { user: p.user, name: p.name } : p;
}

/** Asks about these addresses ahead (a message's sender and recipients), so their menus know at once. */
export function askPeople(emails: string[], conn: NcConn | null, status = false) {
  for (const e of emails.slice(0, MAX)) if (e?.trim()) ask(e.trim().toLowerCase(), conn, status);
}

/** Only for tests: forget everything. */
export function forgetPeople() { kept.clear(); queued.clear(); inFlight.clear(); }
