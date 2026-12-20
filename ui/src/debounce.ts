/**
 * Debounces by key: a new call for one key replaces that key's waiting one only, so changes to two things made close
 * together (two calendars' colours) are both kept. Pure, tested in ui/test/debounce.test.ts.
 */
export function keyedDebounce(wait: number) {
  const pending = new Map<string, ReturnType<typeof setTimeout>>();
  return {
    run(key: string, fn: () => void) {
      clearTimeout(pending.get(key));
      pending.set(key, setTimeout(() => { pending.delete(key); fn(); }, wait));
    },
    /** Drops whatever is still waiting (the view went away). */
    cancel() { for (const t of pending.values()) clearTimeout(t); pending.clear(); },
  };
}

/**
 * One call put off again on each change (the composer's draft save), that stays off once its view is closed: a change
 * that arrives late, such as an upload finishing after the composer went away, starts nothing. `open()` when the view
 * comes (again), `close()` when it goes. Pure, tested in ui/test/debounce.test.ts.
 */
export function closableTimer(wait: number) {
  let pending: ReturnType<typeof setTimeout> | undefined;
  let closed = false;
  return {
    run(fn: () => void) {
      clearTimeout(pending);
      if (!closed) pending = setTimeout(fn, wait);
    },
    cancel() { clearTimeout(pending); },
    open() { closed = false; },
    close() { closed = true; clearTimeout(pending); },
  };
}

/**
 * For answers that can arrive out of order (a contact opened, then another before the first came): `start()` before
 * each request, and `isLatest(n)` with its number when the answer comes; only the newest request's answer is shown.
 * Pure, tested in ui/test/debounce.test.ts.
 */
export function latestOnly() {
  let n = 0;
  return { start: () => ++n, isLatest: (k: number) => k === n };
}
