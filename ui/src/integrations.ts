import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { ncParam, type NcConn } from "./nc.ts";

/** What a Nextcloud offers, asked once per visit and Nextcloud: task lists (Tasks), calendars (Calendar), Talk. */
export interface Integrations { connected: boolean; tasks: boolean; calendar: boolean; talk: boolean; talkOptions?: TalkOptions | null }
/** What this Talk can do for a meeting: passwords it forces, one at creation, the lobby, event conversations, a description up to n characters. */
export interface TalkOptions { forcePasswords: boolean; createWithPassword: boolean; lobby: boolean; eventRooms: boolean; description: number }
const cached = new Map<string, Promise<Integrations>>();
/** What `conn` offers (the main Nextcloud when none is given). */
export function useIntegrations(enabled: boolean, conn?: NcConn | null): Integrations | null {
  const [v, setV] = useState<Integrations | null>(null);
  const q = ncParam(conn);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    let p = cached.get(q);
    if (!p) {
      p = api<Integrations>(`/nextcloud/integrations${q}`).catch(() => { cached.delete(q); return { connected: false, tasks: false, calendar: false, talk: false, talkOptions: null }; });
      cached.set(q, p);
    }
    p.then((x) => live && setV(x));
    return () => { live = false; };
  }, [enabled, q]);
  return v;
}

export type ToKind = "task" | "event" | "talk";
