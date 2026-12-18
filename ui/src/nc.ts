import { useEffect, useState } from "react";
import { api } from "./api.ts";

/** A connection to a Nextcloud. `label` "" until the user names it; `valid` as for the main one. */
export interface NcConn { id: string; label: string; baseUrl: string; host: string; user: string; email: string; valid?: boolean | null; main: boolean }
/**
 * The main Nextcloud (the one at the address under Settings): valid false when it no longer accepts the saved app
 * password (revoked there), null when not known. `connections`: every connected Nextcloud, the main one first;
 * `accounts`: the mail accounts set to another one than the main one (a connection's id) or to none ("none").
 */
export interface NcState { available: boolean; connected: boolean; valid?: boolean | null; user: string; baseUrl: string; connections: NcConn[]; accounts: Record<string, string> }
let state: NcState = { available: false, connected: false, valid: null, user: "", baseUrl: "", connections: [], accounts: {} };
/** Connected, but Nextcloud stopped accepting the connection: it has to be made again. */
export const needsRelink = (s: NcState) => s.available && (!s.connected || s.valid === false);
let loaded = false;
let inflight: Promise<NcState> | null = null;
const listeners = new Set<(s: NcState) => void>();
/** Ask the server again (several callers at once share one request). */
export function refreshNc(): Promise<NcState> {
  return (inflight ??= (async () => {
    try { const s = await api<NcState>("/nextcloud"); state = { ...s, connections: s.connections ?? [], accounts: s.accounts ?? {} }; } catch { /* signed out or offline: keep what we knew */ }
    loaded = true; inflight = null; listeners.forEach((l) => l(state));
    return state;
  })());
}
/** Takes a status the server answered with (after a change), without asking again. */
export function setNc(s: NcState) { state = { ...s, connections: s.connections ?? [], accounts: s.accounts ?? {} }; loaded = true; listeners.forEach((l) => l(state)); }
/** The main Nextcloud's address as last heard from the server ("" when there is none, or not known yet). */
export const ncBaseUrl = () => state.baseUrl;
/** Every connected Nextcloud's address (Talk links on any of them are the user's own). */
export const ncBaseUrls = (s: NcState = state): string[] => s.connections.length ? s.connections.map((c) => c.baseUrl) : s.baseUrl ? [s.baseUrl] : [];
/** What we know, asking the server only the first time. */
export const loadNc = () => (loaded ? Promise.resolve(state) : refreshNc());
/** The user's Nextcloud connections (for Contacts and Files features). */
export function useNc(): NcState {
  const [s, setS] = useState(state);
  useEffect(() => { listeners.add(setS); if (!loaded) refreshNc(); else setS(state); return () => { listeners.delete(setS); }; }, []);
  return s;
}

/** What a connection is called: its name, else "Nextcloud" for the main one and its host for another. */
export const ncName = (c: NcConn) => c.label || (c.main ? "Nextcloud" : c.host);
/**
 * The Nextcloud a mail account uses: the one it is set to, else the main one (also when the one it was set to is gone);
 * null when it is set to none or nothing is connected.
 */
export function ncOfAccount(s: NcState, accountId: string | null | undefined): NcConn | null {
  const set = accountId ? s.accounts[accountId] : undefined;
  if (set === "none") return null;
  return s.connections.find((c) => c.id === set) ?? s.connections.find((c) => c.main) ?? null;
}
/** The connection whose Nextcloud an address (a Talk link, a calendar) is on. */
export function ncAt(s: NcState, url: string): NcConn | null {
  let u: URL;
  try { u = new URL(url); } catch { return null; }
  return s.connections.find((c) => {
    try { const b = new URL(c.baseUrl); const root = b.pathname.replace(/\/+$/, ""); return u.origin === b.origin && (u.pathname === root || u.pathname.startsWith(`${root}/`)); } catch { return false; }
  }) ?? null;
}
/** `nc=<id>` for a request about this connection: nothing for the main one, so one Nextcloud asks as before. */
export const ncParam = (c: NcConn | null | undefined, sep: "?" | "&" = "?") => (c && !c.main ? `${sep}nc=${encodeURIComponent(c.id)}` : "");
/** The same in a request's body. */
export const ncField = (c: NcConn | null | undefined): { nc?: string } => (c && !c.main ? { nc: c.id } : {});

/** Whether an address is in the user's contacts, asked once per address for the session (adding one from here updates it). */
const known = new Map<string, Promise<boolean>>();
export function isKnownContact(email: string): Promise<boolean> {
  const k = email.toLowerCase();
  let p = known.get(k);
  if (!p) {
    p = api<{ known: boolean }>(`/nextcloud/contacts/known?email=${encodeURIComponent(email)}`).then((r) => r.known);
    p.catch(() => known.delete(k)); // a failed check is asked again next time
    known.set(k, p);
  }
  return p;
}
export const setKnownContact = (email: string, v = true) => { known.set(email.toLowerCase(), Promise.resolve(v)); };
