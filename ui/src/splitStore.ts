/**
 * Whether the split inbox is on, as this window knows it (screener.ts). The server keeps the switch; each window learns it
 * from the server once, and every answer is also remembered in a setting (`remembered`, kept in localStorage), for two things:
 * another window (Settings is a window of its own in the desktop app) sees the change at once through the storage event,
 * and a window that starts knows what the answer probably is before the server says.
 * Pure (no DOM), so it is tested on its own (ui/test/splitInbox.test.ts).
 */
export interface Remembered { get(): boolean; set(on: boolean): void }

export function splitStore(remembered: Remembered) {
  let on: boolean | null = null;
  let seen = remembered.get();
  const subs = new Set<(on: boolean) => void>();
  const notify = (v: boolean) => { on = v; subs.forEach((f) => f(v)); };
  return {
    /** What the server last said here, or null before it said anything. */
    get: () => on,
    /** What was last known, in any window (false when it never was on). */
    lastKnown: () => remembered.get(),
    subscribe(f: (on: boolean) => void) { subs.add(f); return () => { subs.delete(f); }; },
    /** The server's answer (to a question or a change made here). */
    tell(v: boolean) {
      seen = v;
      if (remembered.get() !== v) remembered.set(v);
      notify(v);
    },
    /** The remembered setting may have changed (another window, or any other setting): follow a real change of it. */
    stored() {
      const v = remembered.get();
      if (v === seen) return;
      seen = v;
      notify(v);
    },
  };
}

/**
 * Whether an Inbox's list should wait (show the loading rows) instead of loading: the split inbox's state is not known yet
 * and was on last time, so the list would otherwise show all mail for a moment before the tabs. Someone who never turned it
 * on gets the classic Inbox at once.
 */
export const listWaitsForSplit = (known: boolean, lastKnownOn: boolean, isInbox: boolean, searching: boolean) =>
  !known && lastKnownOn && isInbox && !searching;
