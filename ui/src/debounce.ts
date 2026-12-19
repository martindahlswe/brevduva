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
