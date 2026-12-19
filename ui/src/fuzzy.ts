/**
 * The command palette's matching: the letters typed, in order, anywhere in a name ("arc" finds Archive, "mvt" Move to…).
 * Letters at the start of words and letters next to each other count more, gaps less; accents and case do not matter.
 * Several words must each match. Pure, so it is tested on its own (ui/test/fuzzy.test.ts).
 */

export interface FuzzyMatch { score: number; indices: number[] }

/** A character for comparing: lower case, without its accent ("É" → "e"); one character for one, so positions stay. */
const fold = (ch: string) => (ch.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase()[0] ?? ch.toLowerCase());
const foldAll = (s: string) => Array.from(s, fold);
const isWordStart = (text: string[], raw: string[], j: number) => {
  if (j === 0) return true;
  const p = text[j - 1]!;
  if (!/[\p{L}\p{N}]/u.test(p)) return true; // after a space, "/", "›", "-", "."
  return raw[j - 1] === raw[j - 1]!.toLowerCase() && raw[j] !== raw[j]!.toLowerCase(); // camelCase
};

/** One word of the query in `text` (already folded): the best way to place its letters, or null when they are not all there. */
function matchToken(q: string[], text: string[], raw: string[]): FuzzyMatch | null {
  const m = q.length, n = text.length;
  if (!m) return { score: 0, indices: [] };
  if (m > n) return null;
  // best[i][j]: the best score with letter i of the query at position j of the text
  const best: number[][] = Array.from({ length: m }, () => new Array<number>(n).fill(-Infinity));
  const from: number[][] = Array.from({ length: m }, () => new Array<number>(n).fill(-1));
  const charScore = (j: number) => 1 + (j === 0 ? 8 : isWordStart(text, raw, j) ? 6 : 0);
  for (let j = 0; j < n; j++) if (text[j] === q[0]) best[0]![j] = charScore(j) - Math.min(2, j * 0.2);
  for (let i = 1; i < m; i++) {
    for (let j = i; j < n; j++) {
      if (text[j] !== q[i]) continue;
      let top = -Infinity, arg = -1;
      for (let k = i - 1; k < j; k++) {
        const prev = best[i - 1]![k]!;
        if (prev === -Infinity) continue;
        const gap = j - k - 1;
        const s = prev + (gap === 0 ? 5 : -Math.min(3, gap * 0.5));
        if (s > top) { top = s; arg = k; }
      }
      if (arg >= 0) { best[i]![j] = top + charScore(j); from[i]![j] = arg; }
    }
  }
  let end = -1, score = -Infinity;
  for (let j = 0; j < n; j++) if (best[m - 1]![j]! > score) { score = best[m - 1]![j]!; end = j; }
  if (end < 0) return null;
  const indices: number[] = [];
  for (let i = m - 1, j = end; i >= 0; j = from[i]![j]!, i--) indices.unshift(j);
  return { score, indices };
}

/** How well `query` matches `text`: null when it does not; every word of the query must be found. */
export function fuzzyMatch(query: string, text: string): FuzzyMatch | null {
  const words = query.trim().split(/\s+/).filter(Boolean);
  if (!words.length) return { score: 0, indices: [] };
  const raw = Array.from(text), folded = raw.map(fold);
  let score = 0;
  const indices = new Set<number>();
  for (const w of words) {
    const r = matchToken(foldAll(w), folded, raw);
    if (!r) return null;
    score += r.score;
    r.indices.forEach((i) => indices.add(i));
  }
  const whole = foldAll(query.trim()).join("");
  if (folded.join("").startsWith(whole)) score += 4; // the name starts with what was typed
  return { score: score - raw.length * 0.02, indices: [...indices].sort((a, b) => a - b) };
}

/** The other words a thing is found by: each word typed must start one of them (looser letters would find too much). */
function wordsMatch(query: string, words: string): FuzzyMatch | null {
  const list = foldAll(words).join("").split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  let score = 0;
  for (const q of query.trim().split(/\s+/)) {
    const f = foldAll(q).join("");
    if (!list.some((w) => w.startsWith(f))) return null;
    score += 1 + f.length * 2;
  }
  return { score, indices: [] };
}

export interface Rankable { key: string; title: string; words?: string }
export interface Ranked<T> { item: T; score: number; indices: number[] }
/** How much a recent choice is ahead: the latest most. */
const RECENT_BONUS = 12;

/**
 * The items that match, best first. Recent choices (`recent`, latest first) come first: with nothing typed they lead in that
 * order, with a query they are moved up. A match only in the other words (`words`) counts less than one in the title.
 */
export function rank<T extends Rankable>(items: T[], query: string, recent: string[] = []): Ranked<T>[] {
  const at = new Map(recent.map((k, i) => [k, i]));
  const bonus = (k: string) => { const i = at.get(k); return i === undefined ? 0 : RECENT_BONUS - Math.min(i, 10) * 0.5; };
  if (!query.trim()) {
    const out = items.map((item, i) => ({ item, score: bonus(item.key), indices: [] as number[], i }));
    return out.sort((a, b) => b.score - a.score || a.i - b.i).map(({ item, score, indices }) => ({ item, score, indices }));
  }
  const out: (Ranked<T> & { i: number })[] = [];
  items.forEach((item, i) => {
    const t = fuzzyMatch(query, item.title);
    const w = !t && item.words ? wordsMatch(query, item.words) : null;
    if (!t && !w) return;
    out.push({ item, score: (t ? t.score : w!.score * 0.6) + bonus(item.key), indices: t ? t.indices : [], i });
  });
  return out.sort((a, b) => b.score - a.score || a.i - b.i).map(({ item, score, indices }) => ({ item, score, indices }));
}

/** Remember a choice: it goes first, the list stays short. */
export function remember(recent: string[], key: string, max = 20): string[] {
  return [key, ...recent.filter((k) => k !== key)].slice(0, max);
}
