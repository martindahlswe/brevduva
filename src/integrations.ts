import { useEffect, useState } from "react";
import { api } from "./api.ts";

/** What the Nextcloud offers, asked once per visit: task lists (Tasks), calendars (Calendar), Talk. */
export interface Integrations { connected: boolean; tasks: boolean; calendar: boolean; talk: boolean }
let cached: Promise<Integrations> | null = null;
export function useIntegrations(enabled: boolean): Integrations | null {
  const [v, setV] = useState<Integrations | null>(null);
  useEffect(() => {
    if (!enabled) return;
    cached ??= api<Integrations>("/nextcloud/integrations").catch(() => { cached = null; return { connected: false, tasks: false, calendar: false, talk: false }; });
    cached.then(setV);
  }, [enabled]);
  return v;
}

export type ToKind = "task" | "event" | "talk";
