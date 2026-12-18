/**
 * Nextcloud Talk conversation links: the link of a meeting (Nextcloud Calendar puts it in an event's location or description),
 * or of the chat a mail was shared to. Only links into the user's own Nextcloud count: any site can have a /call/<token> page,
 * and a link elsewhere dressed up as "Talk meeting" with a "Join meeting" button would hide where it really goes.
 * (No imports, so it can be tested on its own.)
 */
//
// A web address is taken whole (greedily) and the call part is then looked for inside it, rather than with a lazy pattern
// over the whole text: on a long run of characters with many "https://" in it the lazy pattern rescanned the rest of the
// run from each one, which took seconds on crafted event text.
const URL_RUN = /https?:\/\/[^\s"'<>]+/gi;
/** A call part in a web address: what ends it must end the address too, or be a closing bracket or punctuation. */
const CALL = /\/(?:index\.php\/)?call\/[a-z0-9]{4,64}(?:#message_\d+)?(?=$|[)\].,;])/gi;
/** Longest text looked at: far more than any location or description holds a link in. */
const MAX_SCAN = 32_000;

/** The Talk links in a text, each ending at its call part (and the message it points to). */
function* links(text: string): Generator<string> {
  for (const run of text.slice(0, MAX_SCAN).matchAll(URL_RUN)) {
    const r = run[0], scheme = r.indexOf("//") + 2;
    // the first call part with something of the host before it
    for (const c of r.matchAll(CALL)) if (c.index > scheme) { yield r.slice(0, c.index + c[0].length); break; }
  }
}

/** The user's Nextcloud addresses: one, or each connected one. */
export type Bases = string | readonly string[];

/** The link is on the Nextcloud at `base` (same origin, inside its path), or on one of several. */
function onNextcloud(link: string, base: Bases): boolean {
  if (typeof base !== "string") return base.some((b) => onNextcloud(link, b));
  if (!base) return false;
  try {
    const u = new URL(link), b = new URL(base);
    return u.origin === b.origin && u.pathname.startsWith(`${b.pathname.replace(/\/+$/, "")}/`);
  } catch { return false; }
}

/** The first Talk conversation link on the user's Nextcloud (at `base`, or any of several) in a text (a location, a description), or null. */
export function talkLinkIn(base: Bases, ...texts: (string | null | undefined)[]): string | null {
  for (const t of texts) for (const l of t ? links(t) : []) if (onNextcloud(l, base)) return l;
  return null;
}
/**
 * Whether the calendar may offer to delete (or change the options of) the Talk conversation an event links to: only when
 * Talk made it for an event and you may do that there. An event's text can link to any conversation, and whoever wrote
 * the text (a shared calendar, an invitation) need not be the one who may delete it.
 */
export function mayManageConversation(room: { eventRoom?: boolean; canDelete?: boolean; canModerate?: boolean } | null | undefined, what: "delete" | "moderate"): boolean {
  return !!room?.eventRoom && !!(what === "delete" ? room.canDelete : room.canModerate);
}
/** Exactly a Talk conversation link on the user's Nextcloud (for links clicked in a message). */
export const isTalkLink = (href: string, base: Bases) => talkLinkIn(base, href) === href.replace(/\/$/, "");
