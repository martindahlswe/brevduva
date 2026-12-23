// The folder list in the sidebar (ui/src/FolderTree.tsx): nesting, opening and closing branches, choosing a folder,
// and the requests its own buttons send.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { FolderTree } from "../../src/FolderTree.tsx";
import type { Folder } from "../../src/api.ts";
import { setLangOverride } from "../../src/i18n.ts";
import { absent, mockApi, show, writes } from "./helpers.tsx";

const folder = (id: string, path: string, more: Partial<Folder> = {}): Folder => ({
  id, accountId: "acc1", path, delimiter: "/", name: path.split("/").pop()!, specialUse: null, selectable: true,
  total: 0, unseen: 0, syncing: false, syncError: null, ...more,
});
const FOLDERS: Folder[] = [
  folder("inbox", "INBOX", { specialUse: "\\Inbox", name: "INBOX", unseen: 3 }),
  folder("sent", "Sent", { specialUse: "\\Sent" }),
  folder("trash", "Trash", { specialUse: "\\Trash" }),
  folder("clients", "Clients"),
  folder("acme", "Clients/Acme", { unseen: 2 }),
  folder("acme-old", "Clients/Acme/2025", { unseen: 4 }),
  folder("beta", "Clients/Beta"),
];

const tree = (over: Partial<React.ComponentProps<typeof FolderTree>> = {}) => {
  const selected: string[] = [];
  const view = show(<FolderTree folders={FOLDERS} accountId="acc1" activeId={null} onSelect={(id) => selected.push(id)} onMoved={() => {}} heading="Work" {...over} />);
  return { selected, view };
};
const folderButton = (name: string) => screen.getAllByRole("button").find((b) => b.classList.contains("nav-item") && b.querySelector(".nav-name")?.textContent === name);

test("top-level folders show, the standard ones first, subfolders folded away", () => {
  mockApi();
  tree();
  const names = [...document.querySelectorAll(".nav-name")].map((n) => n.textContent);
  assert.deepEqual(names, ["Inbox", "Sent", "Trash", "Clients"]);
  assert.equal(screen.getByRole("button", { name: "Expand Clients" }).getAttribute("aria-expanded"), "false");
  // a folder without subfolders has no arrow to press (it is there, hidden, so the names line up)
  absent(screen.queryByRole("button", { name: "Expand Inbox" }));
  assert.equal(document.querySelector<HTMLElement>("[aria-label=\"Expand Inbox\"]")!.style.visibility, "hidden");
});

test("unread counts: a folder's own, and its closed subfolders' set apart", () => {
  mockApi();
  tree();
  assert.equal(folderButton("Inbox")!.querySelector(".nav-count")!.textContent, "3");
  // Clients has none of its own; Acme's 2 and 2025's 4 are inside it
  const counts = [...folderButton("Clients")!.querySelectorAll(".nav-count")].map((c) => c.textContent);
  assert.deepEqual(counts, ["6"]);
  assert.ok(folderButton("Inbox")!.classList.contains("unread"));
  assert.ok(folderButton("Clients")!.classList.contains("unread-inside") && !folderButton("Clients")!.classList.contains("unread"));
  assert.ok(!/unread/.test(folderButton("Sent")!.className), "nothing unread, nothing marked");
});

test("the number for closed subfolders says which they are, and a click opens the way to them without choosing a folder", () => {
  mockApi();
  const { selected } = tree();
  const inside = folderButton("Clients")!.querySelector<HTMLElement>(".nav-count.inside")!;
  assert.match(inside.title, /Acme: 2\n.*2025: 4$/);
  fireEvent.click(inside);
  assert.ok(folderButton("Acme")!.classList.contains("unread") && folderButton("2025")!.classList.contains("unread"));
  assert.ok(!/unread/.test(folderButton("Beta")!.className) && !/unread/.test(folderButton("Clients")!.className), "only where the mail is");
  absent(document.querySelector(".nav-count.inside"));
  assert.deepEqual(selected, []);
});

test("unread junk and trash are not pointed at, neither there nor from the folder above", () => {
  mockApi();
  tree({ folders: [folder("top", "Top"), folder("junk", "Top/Spam", { specialUse: "\\Junk", unseen: 5 }), folder("trash", "Trash", { specialUse: "\\Trash", unseen: 1 })] });
  assert.equal(folderButton("Trash")!.querySelector(".nav-count")!.textContent, "1");
  assert.ok(!/unread/.test(folderButton("Trash")!.className));
  assert.ok(!/unread/.test(folderButton("Top")!.className));
  absent(folderButton("Top")!.querySelector(".nav-count"));
});

test("opening a branch shows its subfolders one level deeper, and is remembered for the account", () => {
  mockApi();
  tree();
  fireEvent.click(screen.getByRole("button", { name: "Expand Clients" }));
  assert.ok(folderButton("Acme") && folderButton("Beta"));
  absent(folderButton("2025"), "Acme's own subfolder stays folded");
  const indent = (name: string) => (folderButton(name)!.parentElement as HTMLElement).style.paddingLeft;
  assert.equal(indent("Clients"), "0px");
  assert.equal(indent("Acme"), "14px");
  assert.deepEqual(JSON.parse(localStorage.getItem("ncmail.expanded.acc1")!), ["Clients"]);

  fireEvent.click(screen.getByRole("button", { name: "Expand Acme" }));
  assert.equal((folderButton("2025")!.parentElement as HTMLElement).style.paddingLeft, "28px");
  fireEvent.click(screen.getByRole("button", { name: "Collapse Clients" }));
  absent(folderButton("Acme"));
});

test("branches opened before are open again next time", () => {
  mockApi();
  localStorage.setItem("ncmail.expanded.acc1", JSON.stringify(["Clients", "Clients/Acme"]));
  tree();
  assert.ok(folderButton("2025"));
});

test("clicking a folder chooses it; the chosen one is marked as current", () => {
  mockApi();
  const { selected, view } = tree();
  fireEvent.click(folderButton("Sent")!);
  assert.deepEqual(selected, ["sent"]);
  view.rerender(<FolderTree folders={FOLDERS} accountId="acc1" activeId="sent" onSelect={(id) => selected.push(id)} onMoved={() => {}} heading="Work" />);
  assert.equal(folderButton("Sent")!.getAttribute("aria-current"), "true");
  assert.equal(folderButton("Inbox")!.getAttribute("aria-current"), null);
});

test("the open folder's branches open by themselves", () => {
  mockApi();
  tree({ activeId: "acme-old" });
  assert.equal(folderButton("2025")!.getAttribute("aria-current"), "true");
  assert.deepEqual(JSON.parse(localStorage.getItem("ncmail.expanded.acc1")!).sort(), ["Clients", "Clients/Acme"]);
});

test("a folder that can't be opened (a container the server only implies) opens its branch instead of being chosen", () => {
  mockApi();
  const folders = [folder("inbox", "INBOX", { specialUse: "\\Inbox", name: "INBOX" }), folder("x", "Projects", { selectable: false }), folder("y", "Projects/One")];
  const selected: string[] = [];
  show(<FolderTree folders={folders} accountId="acc1" activeId={null} onSelect={(id) => selected.push(id)} onMoved={() => {}} />);
  fireEvent.click(folderButton("Projects")!);
  assert.deepEqual(selected, []);
  assert.ok(folderButton("One"));
});

test("New folder asks for a name and creates it on the server", async () => {
  const calls = mockApi({ "POST /accounts/acc1/folders": { id: "new" } });
  let moved = 0;
  show(<FolderTree folders={FOLDERS} accountId="acc1" activeId={null} onSelect={() => {}} onMoved={() => moved++} heading="Work" />);
  fireEvent.click(screen.getByRole("button", { name: "New folder" }));
  const dialog = await screen.findByRole("dialog");
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Receipts" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  await waitFor(() => assert.equal(moved, 1));
  assert.deepEqual(writes(calls), [{ method: "POST", path: "/accounts/acc1/folders", body: { name: "Receipts", parentId: null } }]);
  await screen.findByText("Created Receipts");
});

test("a refused New folder shows the server's reason", async () => {
  mockApi({ "POST /accounts/acc1/folders": { status: 400, error: "A folder with that name exists" } });
  tree();
  fireEvent.click(screen.getByRole("button", { name: "New folder" }));
  const dialog = await screen.findByRole("dialog");
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Clients" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  await screen.findByText("A folder with that name exists");
});

test("Rename from a folder's menu sends the new name", async () => {
  const calls = mockApi({ "PATCH /folders/beta": { path: "Clients/Gamma", filtersUpdated: 1 } });
  localStorage.setItem("ncmail.expanded.acc1", JSON.stringify(["Clients"]));
  tree();
  fireEvent.contextMenu(folderButton("Beta")!);
  fireEvent.click(await screen.findByRole("menuitem", { name: /Rename/ }));
  const dialog = await screen.findByRole("dialog");
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Gamma" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Rename" }));
  await screen.findByText("Renamed to Gamma. 1 filter now files into the new name.");
  assert.deepEqual(writes(calls), [{ method: "PATCH", path: "/folders/beta", body: { name: "Gamma" } }]);
});

test("Delete from the menu asks first, then moves the folder to Trash", async () => {
  const calls = mockApi({ "DELETE /folders/beta": { movedToTrash: true, filtersStillUsing: 0 } });
  localStorage.setItem("ncmail.expanded.acc1", JSON.stringify(["Clients"]));
  tree();
  fireEvent.contextMenu(folderButton("Beta")!);
  fireEvent.click(await screen.findByRole("menuitem", { name: /Delete folder/ }));
  const dialog = await screen.findByRole("alertdialog");
  assert.match(dialog.textContent!, /Beta is moved to Trash/);
  assert.deepEqual(writes(calls), [], "nothing is deleted before it is confirmed");
  fireEvent.click(within(dialog).getByRole("button", { name: "Move to Trash" }));
  await screen.findByText("Moved Beta to Trash.");
  assert.deepEqual(writes(calls), [{ method: "DELETE", path: "/folders/beta", body: undefined }]);
});

test("Inbox and the other special folders can't be renamed or deleted", async () => {
  mockApi();
  tree();
  fireEvent.contextMenu(folderButton("Sent")!);
  const menu = await screen.findByRole("menu");
  const items = within(menu).getAllByRole("menuitem").map((i) => i.textContent);
  assert.ok(items.some((i) => /Open/.test(i!)));
  assert.ok(!items.some((i) => /Rename|Delete/.test(i!)), items.join(" | "));
});

test("in Swedish the standard folders have Swedish names; a folder of your own keeps its name", () => {
  mockApi();
  setLangOverride("sv");
  try {
    tree();
    assert.deepEqual([...document.querySelectorAll(".nav-name")].map((n) => n.textContent), ["Inkorg", "Skickat", "Papperskorg", "Clients"]);
    assert.ok(screen.getByRole("button", { name: "Fäll ut Clients" }));
  } finally { setLangOverride(null); }
});
