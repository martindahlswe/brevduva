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
/**
 * Whether the calendar may offer to delete (or change the options of) the Talk conversation an event links to: only when
 * Talk made it for an event and you may do that there. An event's text can link to any conversation, and whoever wrote
 * the text (a shared calendar, an invitation) need not be the one who may delete it.
 */
export function mayManageConversation(room: { eventRoom?: boolean; canDelete?: boolean; canModerate?: boolean } | null | undefined, what: "delete" | "moderate"): boolean {
  return !!room?.eventRoom && !!(what === "delete" ? room.canDelete : room.canModerate);
}
/** Exactly a Talk conversation link on the user's Nextcloud (for links clicked in a message). */
export const isTalkLink = (href: string, base: string) => talkLinkIn(base, href) === href.replace(/\/$/, "");
