import { useEffect, useState, type CSSProperties } from "react";
import { api } from "./api.ts";

export interface Label { slug: string; name: string; color: string }
export interface Saved { id: string; name: string; query: string }
const labels = new Map<string, Label[]>(), saved = new Map<string, Saved[]>();
const listeners = new Set<() => void>();
const bump = () => listeners.forEach((l) => l());

export async function refreshLabels(accountId: string) {
  try {
    const [l, s] = await Promise.all([api<Label[]>(`/accounts/${accountId}/labels`), api<Saved[]>(`/accounts/${accountId}/saved-searches`)]);
    labels.set(accountId, l); saved.set(accountId, s);
  } catch { /* keep what we had */ }
  bump();
}
/** The first load: the sidebar, list and reader ask at the same moment, and share one. */
const firstLoad = new Map<string, Promise<void>>();
const ensureLabels = (accountId: string) => { if (!firstLoad.has(accountId)) firstLoad.set(accountId, refreshLabels(accountId).finally(() => firstLoad.delete(accountId))); };
/** An account's labels and saved searches (shared across the sidebar, list, reader and settings). */
const NONE: never[] = []; // (one empty list, so memoized users see the same value every time)
export function useLabels(accountId: string | null | undefined): { labels: Label[]; saved: Saved[] } {
  const [, setN] = useState(0);
  useEffect(() => {
    if (!accountId) return;
    const l = () => setN((n) => n + 1);
    listeners.add(l);
    if (!labels.has(accountId)) ensureLabels(accountId);
    return () => { listeners.delete(l); };
  }, [accountId]);
  return { labels: (accountId && labels.get(accountId)) || NONE, saved: (accountId && saved.get(accountId)) || NONE };
}

/** A label chip: a soft wash of its own colour with text to match (styles.css); an unknown label keeps the theme's neutral chip. */
export const labelChip = (l: Label | undefined): { className: string; style?: CSSProperties } =>
  l?.color ? { className: "label-chip tinted", style: { "--label": l.color } as CSSProperties } : { className: "label-chip" };
