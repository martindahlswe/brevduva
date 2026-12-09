/**
 * Nextcloud Talk conversation links: the link of a meeting (Nextcloud Calendar puts it in an event's location or description),
 * or of the chat a mail was shared to. Only links into the user's own Nextcloud count: any site can have a /call/<token> page,
 * and a link elsewhere dressed up as "Talk meeting" with a "Join meeting" button would hide where it really goes.
 * (No imports, so it can be tested on its own.)
 */
const LINK = /https?:\/\/[^\s"'<>]+?\/(?:index\.php\/)?call\/[a-z0-9]{4,64}(?:#message_\d+)?(?=$|[\s"'<>)\].,;])/gi;

/** The link is on the Nextcloud at `base` (same origin, inside its path). */
function onNextcloud(link: string, base: string): boolean {
  if (!base) return false;
  try {
    const u = new URL(link), b = new URL(base);
    return u.origin === b.origin && u.pathname.startsWith(`${b.pathname.replace(/\/+$/, "")}/`);
  } catch { return false; }
}

/** The first Talk conversation link on the user's Nextcloud (at `base`) in a text (a location, a description), or null. */
export function talkLinkIn(base: string, ...texts: (string | null | undefined)[]): string | null {
  for (const t of texts) for (const m of t ? t.matchAll(LINK) : []) if (onNextcloud(m[0], base)) return m[0];
  return null;
}
/** Exactly a Talk conversation link on the user's Nextcloud (for links clicked in a message). */
export const isTalkLink = (href: string, base: string) => talkLinkIn(base, href) === href.replace(/\/$/, "");
