/**
 * The service's own words in Swedish (i18n.ts serverText): errors, refusals, sync problems and notes the core writes in
 * English. Whole texts first (EXACT), then texts with something of their own in them (PATTERNS: a server name, a count),
 * then each sentence on its own; what is not known stays English.
 */
export const EXACT: Record<string, string> = {
};

/** A pattern and its Swedish, `$1`… for what it caught. Anchored: each matches a whole sentence or text. */
export const PATTERNS: [RegExp, string][] = [
];

const one = (s: string): string | null => {
  const e = EXACT[s];
  if (e !== undefined) return e;
  for (const [re, sv] of PATTERNS) if (re.test(s)) return s.replace(re, sv);
  return null;
};

/** The text in Swedish, as far as it is known. */
export function serverSv(text: string): string {
  const whole = one(text.trim());
  if (whole !== null) return whole;
  // sentence by sentence: "The SMTP server x did not confirm the message in time. It may have been delivered: …"
  const sentences = text.trim().split(/(?<=[.!?])\s+/);
  if (sentences.length < 2) return text;
  return sentences.map((s) => one(s) ?? s).join(" ");
}
