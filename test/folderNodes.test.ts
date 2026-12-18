// The sidebar's folder tree (ui/src/folderNodes.ts): where each folder sits, on a server that keeps every folder under
// "INBOX." (Courier, Cyrus and many hosting setups) and on one that doesn't.
import { test } from "node:test";
import assert from "node:assert/strict";
import { buildTree, type Node } from "../ui/src/folderNodes.ts";
import type { Folder } from "../ui/src/api.ts";

let n = 0;
const folder = (path: string, delimiter: string, more: Partial<Folder> = {}): Folder => ({
  id: String(++n), accountId: "a1", path, delimiter, name: path.split(delimiter).pop()!, specialUse: null, selectable: true,
  total: 0, unseen: 0, syncing: false, syncError: null, namespace: "personal", ...more,
});
/** The tree as "name" or "name(children)", keys left out. */
const shape = (nodes: Node[]): string[] => nodes.map((x) => (x.children.length ? `${x.name}(${shape(x.children).join(",")})` : x.name));

test("under an \"INBOX.\" prefix: the folders sit at the top beside Inbox, not inside it", () => {
  const p = (path: string, more: Partial<Folder> = {}) => folder(path, ".", { prefix: "INBOX.", ...more });
  const tree = buildTree([
    folder("INBOX", ".", { specialUse: "\\Inbox" }),
    p("INBOX.Drafts", { specialUse: "\\Drafts" }), p("INBOX.Sent", { specialUse: "\\Sent" }), p("INBOX.Archive", { specialUse: "\\Archive" }),
    p("INBOX.Junk", { specialUse: "\\Junk" }), p("INBOX.Trash", { specialUse: "\\Trash" }),
    p("INBOX.Customers"), p("INBOX.Customers.Acme"), p("INBOX.Kunder åäö"), p("INBOX.Trash.Old"),
  ]);
  assert.deepEqual(shape(tree), ["INBOX", "Drafts", "Sent", "Archive", "Junk", "Trash(Old)", "Customers(Acme)", "Kunder åäö"]);
  // the keys (which branches are open) are the server's paths
  assert.equal(tree.find((x) => x.name === "Customers")!.key, "INBOX.Customers");
  assert.equal(tree.find((x) => x.name === "Customers")!.children[0]!.key, "INBOX.Customers.Acme");
});

test("without a prefix: a folder inside Inbox stays inside it", () => {
  const tree = buildTree([
    folder("INBOX", "/", { specialUse: "\\Inbox" }), folder("INBOX/Lists", "/"), folder("Work", "/"), folder("Work/Acme", "/"),
  ]);
  assert.deepEqual(shape(tree), ["INBOX(Lists)", "Work(Acme)"]);
});
