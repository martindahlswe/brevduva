/**
 * Which message to open after the open one leaves the list (deleted, moved, archived, snoozed, reported as spam).
 * Returns the first remaining row below it, or the nearest remaining row above it when nothing is left below.
 * Returns null when the open row isn't among the removed ones, or when nothing is left.
 */
export function nextAfter<T>(rows: readonly T[], keyOf: (row: T) => string, openKey: string | null | undefined, removed: ReadonlySet<string>): T | null {
  if (!openKey || !removed.has(openKey)) return null;
  const at = rows.findIndex((r) => keyOf(r) === openKey);
  if (at < 0) return null;
  for (let i = at + 1; i < rows.length; i++) if (!removed.has(keyOf(rows[i]!))) return rows[i]!;
  for (let i = at - 1; i >= 0; i--) if (!removed.has(keyOf(rows[i]!))) return rows[i]!;
  return null;
}
