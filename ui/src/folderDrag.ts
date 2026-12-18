// Dragging a folder onto another one in the sidebar (FolderTree), and the same move from its menu: which moves are
// allowed. The mail server has the last word (core/src/folders.rs); this only keeps the drop targets honest.

export const FOLDER = "text/brevduva-folder";

/** What of a folder these rules read (api.ts's Folder has all of it). */
export interface MovableFolder {
  id: string; accountId: string; path: string; name: string; delimiter: string | null; specialUse: string | null;
  namespace?: "personal" | "other" | "shared"; rights?: string | null; selectable?: boolean;
  /** The server's prefix for your own folders ("INBOX."), on the folders under it (api.ts's Folder.prefix). */
  prefix?: string;
}

/** A folder's path below the server's prefix for your own folders ("INBOX.Projects.X" -> "Projects.X"), as the
 * folder list shows its place: the prefix is the top level, not a folder of its own. */
export const ownPath = (f: { path: string; prefix?: string }) =>
  f.prefix && f.path.length > f.prefix.length && f.path.startsWith(f.prefix) ? f.path.slice(f.prefix.length) : f.path;

/** The folder this window is dragging, until the drag ends (a page in another window can start a drag with the same
 * type: a drop counts only when it carries exactly this id). */
let current: string | null = null;

export function startFolderDrag(id: string) {
  current = id;
  if (typeof window !== "undefined") window.addEventListener("dragend", endFolderDrag, { once: true });
}
export function endFolderDrag() { current = null; }
/** The id of the folder being dragged in this window, if any (also while dragging over, when the data can't be read). */
export const draggingFolder = () => current;
/** The folder a drop moves (`get`: the drop's data of a type), or null when it isn't this window's own folder drag. */
export function droppedFolder(get: (type: string) => string): string | null {
  return current && get(FOLDER) === current ? current : null;
}

const own = (f: MovableFolder) => (f.namespace ?? "personal") === "personal";
const isInbox = (f: MovableFolder) => f.specialUse === "\\Inbox" || f.path.toUpperCase() === "INBOX";
const delimOf = (f: MovableFolder) => f.delimiter || "/";
/** `path` is `root` or a folder inside it. */
export const inside = (path: string, root: string, delim: string) => path === root || (!!delim && path.startsWith(root + delim));
/** The path of the folder a folder sits in, or null at the top (which on some servers is a prefix: "INBOX."). */
export const parentPath = (f: MovableFolder) => {
  const rel = ownPath(f), i = rel.lastIndexOf(delimOf(f));
  return i < 0 ? null : f.path.slice(0, f.path.length - rel.length) + rel.slice(0, i);
};
/** Inbox is the top of your own folders (servers that keep them all under "INBOX."): a folder put in it lands at the
 * top level, so it is not offered as a place of its own. */
const inboxIsTop = (f: MovableFolder, target: MovableFolder) => isInbox(target) && !!f.prefix && f.prefix === target.path + (target.delimiter || delimOf(f));

/** Why a folder may not be moved at all, or null when it may: Inbox and the special folders stay where they are, and so
 * does a folder with one of them inside; someone else's folder only where the server grants "x". */
export function whyNotMovable(f: MovableFolder, folders: MovableFolder[]): string | null {
  if (isInbox(f) || f.specialUse) return "special";
  if (!own(f) && !(f.rights ?? "").includes("x")) return "rights";
  const d = delimOf(f);
  if (folders.some((x) => x.id !== f.id && x.accountId === f.accountId && inside(x.path, f.path, d) && (isInbox(x) || x.specialUse))) return "special-inside";
  return null;
}

/** Why `f` may not be moved into `target` (null: to the top of the account), or null when it may.
 *  "same": it is already there (nothing to do). */
export function whyNotMoveTo(f: MovableFolder, target: MovableFolder | null, folders: MovableFolder[]): string | null {
  const no = whyNotMovable(f, folders);
  if (no) return no;
  const d = delimOf(f);
  if (!target) {
    if (!own(f)) return "shared";
    return parentPath(f) === null ? "same" : clash(f, null, folders);
  }
  if (target.accountId !== f.accountId) return "account";
  if (inboxIsTop(f, target)) return "special-target";
  // Inbox and Archive take subfolders; Drafts, Sent, Junk and Trash hold mail only (Delete folder… sends one to Trash)
  if (target.specialUse && !isInbox(target) && target.specialUse !== "\\Archive") return "special-target";
  if (inside(target.path, f.path, d)) return "itself";
  if (parentPath(f) === target.path) return "same";
  if (own(target) !== own(f)) return "shared";
  if (!own(target) && !(target.rights ?? "").includes("k")) return "rights";
  return clash(f, target, folders);
}

/** A folder of the same name is already there (servers compare names without case). */
function clash(f: MovableFolder, target: MovableFolder | null, folders: MovableFolder[]): string | null {
  const to = (target ? target.path + (target.delimiter || delimOf(f)) : f.prefix ?? "") + f.name;
  return folders.some((x) => x.accountId === f.accountId && x.id !== f.id && x.path.toLowerCase() === to.toLowerCase()) ? "taken" : null;
}

/** The folders `f` may be moved into, for its "Move to" menu (in the order given). */
export const moveTargets = <T extends MovableFolder>(f: MovableFolder, folders: T[]): T[] => folders.filter((x) => whyNotMoveTo(f, x, folders) === null);
