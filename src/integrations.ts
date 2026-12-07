import { useEffect, useState } from "react";
import { api } from "./api.ts";

/** What the Nextcloud offers, asked once per visit: task lists (Tasks), calendars (Calendar), Talk. */
export interface Integrations { connected: boolean; tasks: boolean; calendar: boolean; talk: boolean; talkOptions?: TalkOptions | null }
/** What this Talk can do for a meeting: passwords it forces, one at creation, the lobby, event conversations, a description up to n characters. */
export interface TalkOptions { forcePasswords: boolean; createWithPassword: boolean; lobby: boolean; eventRooms: boolean; description: number }
let cached: Promise<Integrations> | null = null;
export function useIntegrations(enabled: boolean): Integrations | null {
  const [v, setV] = useState<Integrations | null>(null);
  useEffect(() => {
    if (!enabled) return;
    cached ??= api<Integrations>("/nextcloud/integrations").catch(() => { cached = null; return { connected: false, tasks: false, calendar: false, talk: false, talkOptions: null }; });
    cached.then(setV);
  }, [enabled]);
  return v;
}

export type ToKind = "task" | "event" | "talk";
