import { useEffect, useState } from "react";
import { api } from "./api.ts";

/** valid: false when Nextcloud no longer accepts the saved app password (revoked there); null when not known. */
export interface NcState { available: boolean; connected: boolean; valid?: boolean | null; user: string; baseUrl: string }
let state: NcState = { available: false, connected: false, valid: null, user: "", baseUrl: "" };
/** Connected, but Nextcloud stopped accepting the connection: it has to be made again. */
export const needsRelink = (s: NcState) => s.available && (!s.connected || s.valid === false);
let loaded = false;
let inflight: Promise<NcState> | null = null;
const listeners = new Set<(s: NcState) => void>();
/** Ask the server again (several callers at once share one request). */
export function refreshNc(): Promise<NcState> {
  return (inflight ??= (async () => {
    try { state = await api<NcState>("/nextcloud"); } catch { /* signed out or offline: keep what we knew */ }
    loaded = true; inflight = null; listeners.forEach((l) => l(state));
    return state;
  })());
}
/** The Nextcloud's address as last heard from the server ("" when there is none, or not known yet). */
export const ncBaseUrl = () => state.baseUrl;
/** What we know, asking the server only the first time. */
export const loadNc = () => (loaded ? Promise.resolve(state) : refreshNc());
/** The user's Nextcloud connection (for Contacts and Files features). */
export function useNc(): NcState {
  const [s, setS] = useState(state);
  useEffect(() => { listeners.add(setS); if (!loaded) refreshNc(); else setS(state); return () => { listeners.delete(setS); }; }, []);
  return s;
}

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
