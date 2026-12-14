import { N_ } from "./i18n.ts";
/**
 * Online meetings of other services in an event or an invitation: Microsoft Teams and Google Meet. Only their real links count
 * (https, the service's own host, its meeting paths), so a "Join meeting" button never leads anywhere else, and what it opens is
 * shown next to it. The invitation's standard text (how to join, dial-in numbers, help links) is read for the meeting's
 * details and taken out of the notes, leaving the organizer's own text; text in a layout this does not know is left as it is.
 * Talk meetings are in talkLink.ts and come first. (Only the i18n marker is imported, so it can be tested on its own; another service, such as Zoom,
 * is one more entry in SERVICES.)
 */

export interface DialIn { number: string; label: "Conference ID" | "PIN"; code: string }
export interface OnlineMeeting {
  service: "teams" | "meet";
  /** "Microsoft Teams meeting", "Google Meet": the section's heading */
  name: string;
  /** what the event list calls it ("Teams meeting") */
  short: string;
  /** the link that is opened */
  url: string;
  /** where it goes, as shown: "teams.microsoft.com", "meet.google.com/abc-defg-hij" */
  shown: string;
  meetingId?: string;
  passcode?: string;
  dialIn?: DialIn;
}

/**
 * Event text comes from anyone who sends an invitation, so every pattern here takes time in proportion to the text (no
 * part of one can match the same characters as the part after it), and only the first {@link MAX_SCAN} characters of
 * a location or description are looked at.
 */
const MAX_SCAN = 32_000;
const END = `(?=$|[\\s"'<>)\\]])`;
// the path may hold escaped JSON (%7b%22Tid%22…); it ends at a space, a quote or an angle bracket (where it really
// ends is worked out by teamsLink)
const TEAMS_START = `https://(?:teams\\.microsoft\\.com/(?:l/meetup-join/|meet/)|teams\\.live\\.com/meet/)`;
const TEAMS = `${TEAMS_START}[^\\s"'<>]+`;
const MEET = `https://meet\\.google\\.com/([a-z]{3}-[a-z]{4}-[a-z]{3})(?:\\?[^\\s"'<>]*)?${END}`;
const re = (src: string) => new RegExp(src, "i");

const SERVICES: { service: OnlineMeeting["service"]; name: string; short: string; find: (t: string) => { url: string; shown: string } | null }[] = [
  { service: "teams", name: N_("Microsoft Teams meeting"), short: N_("Teams meeting"), find: (t) => {
    const found = re(`(${TEAMS_START})[^\\s"'<>]+`).exec(t);
    const m = found && teamsLink(found[0], found[1]!.length);
    return m ? { url: m, shown: new URL(m).host } : null;
  } },
  { service: "meet", name: "Google Meet", short: "Google Meet", find: (t) => {
    const m = re(MEET).exec(t);
    return m ? { url: `https://meet.google.com/${m[1]!.toLowerCase()}`, shown: `meet.google.com/${m[1]!.toLowerCase()}` } : null;
  } },
];

/**
 * A Teams link as written up to a space, a quote or an angle bracket (`path` is where its path starts): up to the first
 * ")" or "]" after the path's first character, without the punctuation that ends a sentence (but one character of path
 * is kept). Worked out here rather than with a lazy pattern, which took time growing with the square of the text.
 */
function teamsLink(m: string, path: number): string {
  let end = m.length;
  for (let i = path + 1; i < m.length; i++) if (m[i] === ")" || m[i] === "]") { end = i; break; }
  while (end > path + 1 && ".,;:!?".includes(m[end - 1]!)) end--;
  return m.slice(0, end);
}

const one = (re: RegExp, t: string) => re.exec(t)?.[1]?.trim() || undefined;
/** A phone number: "+", a digit, then groups of digits and ()./- with one space between them. */
const PHONE = `\\+\\d[\\d()./-]*(?: [\\d()./-]+)*`;
/** The first number of a dial-in line: "+46 8 123 456 78,,123456789#  Sweden" -> "+46 8 123 456 78". */
const number = (s: string) => {
  const t = s.replace(/,,.*$/, "").replace(/<[^>]*>/g, "");
  let end = t.length;
  while (end > 0 && /[\s().-]/.test(t[end - 1]!)) end--;
  return t.slice(0, end).trim();
};

/** The Teams or Meet meeting in an event's location and description (or an invitation's), or null. */
export function meetingIn(location: string | null | undefined, description: string | null | undefined): OnlineMeeting | null {
  const texts = [(location ?? "").slice(0, MAX_SCAN), (description ?? "").slice(0, MAX_SCAN)];
  for (const s of SERVICES) {
    const found = texts.map(s.find).find(Boolean);
    if (!found) continue;
    const d = texts[1]!;
    const m: OnlineMeeting = { service: s.service, name: s.name, short: s.short, ...found };
    if (s.service === "teams") {
      m.meetingId = one(/^[ \t]*Meeting ID:[ \t]*((?=[\d ]{6})\d+(?: \d+)*)[ \t]*$/im, d);
      m.passcode = one(/^[ \t]*Passcode:[ \t]*(\S+)[ \t]*$/im, d);
      const tel = new RegExp(`^[ \\t]*((?=\\+\\d[\\d ()./-]{5})${PHONE})(?:,,[\\d#]*)?(?:<tel:[^>]*>)?(?:[ \\t]{2,}|[ \\t]+[A-Z(]|[ \\t]*$)`, "m").exec(d);
      const conf = one(/^[ \t]*(?:Phone )?Conference ID:[ \t]*(\d+(?: \d+)*#?)[ \t]*$/im, d);
      if (tel && conf) m.dialIn = { number: number(tel[1]!), label: N_("Conference ID"), code: conf };
    } else {
      const dial = new RegExp(`^[ \\t]*Or dial:[ \\t]*(?:\\([A-Z]{2}\\)[ \\t]*)?(${PHONE})[ \\t]+PIN:[ \\t]*(\\d+(?: \\d+)*#?)[ \\t]*$`, "im").exec(d);
      if (dial) m.dialIn = { number: number(dial[1]!), label: N_("PIN"), code: dial[2]!.trim() };
    }
    return m;
  }
  return null;
}

/** A line of underscores (Teams), or Google's line of -::~:~::~ */
const TEAMS_RULE = /^[ \t]*_{10,}[ \t]*$/;
const MEET_RULE = /^[ \t]*-::~[:~]*::-[ \t]*$/;
/** Words of the standard text: a block is taken out only when it is the invitation (its link and its service's words). */
const TEAMS_WORDS = /Microsoft Teams|Join (?:on your computer|the meeting now|Microsoft Teams Meeting)|Click here to join the meeting/i;
const MEET_WORDS = /Join with Google Meet/i;

/** Cuts the block between the first and the last rule when it is the service's invitation text; null when there is none. */
function cut(lines: string[], rule: RegExp, words: RegExp, link: string): string[] | null {
  const at = lines.flatMap((l, i) => (rule.test(l) ? [i] : []));
  if (at.length < 2) return null;
  const first = at[0]!, last = at.at(-1)!;
  const block = lines.slice(first, last + 1).join("\n");
  if (!words.test(block) || !re(link).test(block)) return null;
  return [...lines.slice(0, first), ...lines.slice(last + 1)];
}

/** The organizer's own notes: the description without the Teams or Meet invitation text (unchanged when it is not there). */
export function notesWithout(description: string, m: OnlineMeeting | null): string {
  if (!m || !description) return description;
  const lines = description.replace(/\r\n?/g, "\n").split("\n");
  const left = m.service === "teams" ? cut(lines, TEAMS_RULE, TEAMS_WORDS, TEAMS) : cut(lines, MEET_RULE, MEET_WORDS, MEET);
  return left ? left.join("\n").replace(/\n{3,}/g, "\n\n").trim() : description;
}

/** The place, without what only names the meeting ("Microsoft Teams Meeting", the link): Outlook puts places in a list with ";". */
export function placeWithout(location: string, m: OnlineMeeting | null): string {
  if (!m || !location) return location;
  const names = /^(?:Microsoft Teams(?: Meeting| meeting)?|Teams meeting|Google Meet(?: meeting)?)$/i;
  return location.split(/;\s*/).map((p) => p.trim())
    .filter((p) => p && !names.test(p) && !new RegExp(`^${m.service === "meet" ? MEET : TEAMS}$`, "i").test(p))
    .join("; ");
}

/** Opens a meeting outside the app: a new browser tab (the desktop app hands it to the system's browser), never in a frame here. */
export function openMeeting(url: string) { window.open(url, "_blank", "noopener,noreferrer"); }
