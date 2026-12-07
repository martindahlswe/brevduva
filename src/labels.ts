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

/** Dark or light text on a label's colour, whichever has more contrast (the colour is the person's free choice). */
export function textOn(color: string): string {
  const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(color.trim());
  if (!m) return "#fff";
  const hex = m[1]!.length === 3 ? m[1]!.split("").map((c) => c + c).join("") : m[1]!;
  const lin = (i: number) => { const v = parseInt(hex.slice(i, i + 2), 16) / 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
  const lum = 0.2126 * lin(0) + 0.7152 * lin(2) + 0.0722 * lin(4);
  const dark = 0.0103; // #1a1a1a
  return 1.05 / (lum + 0.05) >= (lum + 0.05) / (dark + 0.05) ? "#fff" : "#1a1a1a";
}
/** A label chip's colours: its own colour with readable text; an unknown label keeps the theme's neutral chip (styles.css). */
export const labelChipStyle = (l: Label | undefined): CSSProperties | undefined => (l?.color ? { background: l.color, color: textOn(l.color) } : undefined);
