// The sidebar's folder tree (FolderTree), built from the folder list: kept apart from the component so tests can
// build it too.
import { isShared, type Folder } from "./api.ts";
import { ownPath } from "./folderDrag.ts";

const SPECIAL_ORDER = ["\\Inbox", "\\Drafts", "\\Sent", "\\Archive", "\\Junk", "\\Trash"];

export interface Node { key: string; name: string; folder?: Folder; children: Node[] }

const byName = (a: Node, b: Node) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
// other people's folders ("Shared with you") come last
const rank = (n: Node) => { if (isShared(n.folder)) return 200; const i = SPECIAL_ORDER.indexOf(n.folder?.specialUse ?? ""); return i < 0 ? 99 : i; };

/** Folder paths ("Clients/Acme", "INBOX.Projects.X") -> tree. Missing intermediate folders become plain containers. The
 * server's prefix for your own folders ("INBOX." on Courier and Cyrus style servers) is the top level, not a branch:
 * "INBOX.Projects" sits at the top beside Inbox. Each node's key is the folder's full path on the server. */
export function buildTree(folders: Folder[]): Node[] {
  const roots: Node[] = [];
  const index = new Map<string, Node>();
  const nodeFor = (key: string, name: string, parent: Node | null) => {
    let n = index.get(key);
    if (!n) { n = { key, name, children: [] }; index.set(key, n); (parent ? parent.children : roots).push(n); }
    return n;
  };
  for (const f of folders) {
    const delim = f.delimiter || "/";
    const rel = ownPath(f), top = f.path.slice(0, f.path.length - rel.length);
    const parts = rel.split(delim).filter(Boolean);
    // Special-use folders (Sent, Drafts, ...) stay top-level even on servers that nest them under INBOX.
    const topLevel = f.specialUse && f.specialUse !== "\\Inbox";
    if (topLevel || parts.length <= 1) { nodeFor(f.path, topLevel ? f.name : parts[0] ?? f.name, null).folder = f; continue; }
    let parent: Node | null = null;
    parts.forEach((part, i) => { parent = nodeFor(top + parts.slice(0, i + 1).join(delim), part, parent); });
    parent!.folder = f;
  }
  const sort = (list: Node[], top: boolean) => {
    list.sort((a, b) => (top ? rank(a) - rank(b) : 0) || byName(a, b));
    list.forEach((n) => sort(n.children, false));
  };
  sort(roots, true);
  return roots;
}
