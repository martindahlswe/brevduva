import { useEffect, useState } from "react";
import { api } from "./api.ts";

/**
 * Whether mail can reach its servers: the browser's own online state, and the live (IDLE) connection of each account, which
 * reports an error while the mail server cannot be reached. While it cannot, the lists show what was synced last instead of
 * "syncing…", so nothing looks lost.
 */
export type Reach = "ok" | "offline" | "unreachable";
let state: { online: boolean; failing: Set<string>; pending: number } = { online: navigator.onLine, failing: new Set(), pending: 0 };
/** Changes made offline that the server would not take (shown once, as toasts, by whoever listens). */
const failedListeners = new Set<(f: { action: string; error: string }[]) => void>();
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());
let timer: ReturnType<typeof setInterval> | null = null;
const CONNECTION_ERROR = /greeting|timed? ?out|ECONN|ENOTFOUND|EHOSTUNREACH|ENETUNREACH|EAI_AGAIN|socket|closed|connect/i;
async function poll() {
  try {
    const [list, pending] = await Promise.all([
      api<{ accountId: string; state: string }[]>("/idle"),
      api<{ mail: number; failed: { action: string; error: string }[] }>("/pending").catch(() => ({ mail: 0, failed: [] })),
    ]);
    state = { ...state, failing: new Set(list.filter((w) => w.state.startsWith("error") && CONNECTION_ERROR.test(w.state)).map((w) => w.accountId)), pending: pending.mail };
    if (pending.failed.length) failedListeners.forEach((l) => l(pending.failed));
    emit();
  } catch { /* the service itself did not answer: leave it */ }
}
function start() {
  if (timer) return;
  poll();
  timer = setInterval(poll, 15_000);
  const on = () => { state = { ...state, online: navigator.onLine }; emit(); poll(); };
  window.addEventListener("online", on);
  window.addEventListener("offline", on);
  window.addEventListener("brevduva:refresh", () => { setTimeout(poll, 500); }); // after an action: is it waiting?
}

export function useReach(accountId: string | null | undefined, accountIds: string[] = []): Reach {
  const [, tick] = useState(0);
  useEffect(() => { start(); const l = () => tick((n) => n + 1); listeners.add(l); return () => { listeners.delete(l); }; }, []);
  if (!state.online) return "offline";
  const ids = accountId && accountId !== "unified" && !accountId.startsWith("unified:") ? [accountId] : accountIds;
  return ids.length && ids.every((id) => state.failing.has(id)) ? "unreachable" : "ok";
}

/** How many mail changes made offline are waiting to be made on the server. */
export function usePendingChanges(onFailed?: (f: { action: string; error: string }[]) => void): number {
  const [, tick] = useState(0);
  useEffect(() => {
    start();
    const l = () => tick((n) => n + 1);
    listeners.add(l);
    if (onFailed) failedListeners.add(onFailed);
    return () => { listeners.delete(l); if (onFailed) failedListeners.delete(onFailed); };
  }, [onFailed]);
  return state.pending;
}
/** Look again soon (after an action that may have been queued). */
export const recheckPending = () => { setTimeout(poll, 300); };
