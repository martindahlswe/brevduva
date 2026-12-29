import { memo, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api, bulk, can, folderName, folderPath, isShared, undoMove, type Folder } from "./api.ts";
import { t, tn, fmtNumber, useLang } from "./i18n.ts";
import { settingsPath } from "./wording.ts";
import { ShareFolder } from "./modals.tsx";
import { useContextMenu } from "./ContextMenu.tsx";
import { prefetch, openingListPath } from "./cache.ts";
import { Icon, folderIcon } from "./icons.tsx";
import { IconButton, useDialog, useToast, type MenuItem } from "./ui.tsx";
import { BULK, MESSAGE, droppedMail, endMailDrag, mailDropAllowedIn } from "./mailDrag.ts";
import { FOLDER, draggingFolder, droppedFolder, endFolderDrag, inside, moveTargets, parentPath, startFolderDrag, whyNotMovable, whyNotMoveTo } from "./folderDrag.ts";
import { buildTree, type Node } from "./folderNodes.ts";
const bulkMove = bulk;
/** The "g then …" shortcut of each special folder, shown in its menu. */
const GO_HINT: Record<string, string> = { "\\Inbox": "g i", "\\Sent": "g s", "\\Drafts": "g d", "\\Archive": "g a", "\\Trash": "g t", "\\Junk": "g j" };

/** The top of someone else's folders: "Shared with you" for other users' folders, "Public folders" for a public namespace. */
const rootLabel = (f: Folder | undefined, selectable: boolean) =>
  !f || selectable || !isShared(f) ? null : f.namespace === "other" && !f.sharedOwner ? t("Shared with you") : f.namespace === "shared" && !f.path.includes(f.delimiter || "/") ? t("Public folders") : null;

/** Unread mail in these is not news: their number stays small and grey, and the folders above them don't point at it. */
const quiet = (f: Folder | undefined) => f?.specialUse === "\\Junk" || f?.specialUse === "\\Trash";
/** Every folder with unread mail below this one. */
const unreadBelow = (n: Node): Folder[] => n.children.flatMap((c) => [...(c.folder?.unseen && !quiet(c.folder) ? [c.folder] : []), ...unreadBelow(c)]);
/** This branch and those below it that lead to a folder with unread mail. */
const branchesToUnread = (n: Node): string[] => (unreadBelow(n).length ? [n.key, ...n.children.flatMap(branchesToUnread)] : []);
/** The branches above a folder, outermost first. */
const branchesAbove = (nodes: Node[], id: string, above: string[] = []): string[] | null => {
  for (const n of nodes) {
    if (n.folder?.id === id) return above;
    const found = branchesAbove(n.children, id, [...above, n.key]);
    if (found) return found;
  }
  return null;
};

const own = (f: Folder) => (f.namespace ?? "personal") === "personal";
const isInbox = (f: Folder) => f.specialUse === "\\Inbox" || f.path.toUpperCase() === "INBOX";
/** Subfolders may be made inside: your own folders, or where the server grants "k". */
const mayCreateIn = (f: Folder) => own(f) || (f.rights ?? "").includes("k");
/** Renaming and deleting: not Inbox or another special folder; your own, or where the server grants "x". */
const mayManage = (f: Folder) => !isInbox(f) && !f.specialUse && (own(f) || (f.rights ?? "").includes("x"));

/** A rename's or move's answer: where the folder is now, and what became of the filters that file into it. */
interface Moved { path: string; filtersUpdated: number; filtersNotUpdated?: number; filtersPending?: boolean; filtersFailed?: boolean }
/** The paths of the folders a folder sits in, outermost first ("A", "A/B" for "A/B/C"). */
const ancestors = (f: Folder) => { const out: string[] = []; for (let p = parentPath(f); p !== null; p = parentPath({ ...f, path: p })) out.unshift(p); return out; };
/** The drop target meaning "the top of the account" (the account's name). */
const TOP = "\u0000top";

/** Why a folder can't go there, in words (whyNotMoveTo's reasons). */
function moveRefusal(why: string, f: Folder, target: Folder | null): string {
  const folder = folderName(f);
  switch (why) {
    case "special": return t("{folder} is a special folder and stays where it is.", { folder });
    case "special-inside": return t("{folder} has a special folder inside it, so it stays where it is.", { folder });
    case "itself": return t("A folder cannot be moved into itself.");
    case "special-target": return t("Folders cannot be moved into {target}.", { target: target ? folderName(target) : "" });
    case "taken": return target ? t("{target} already has a folder named {folder}.", { target: folderPath(target), folder }) : t("There is already a folder named {folder} at the top level.", { folder });
    case "account": return t("Folders can only be moved within one account.");
    case "shared": return t("A folder cannot be moved between your own folders and shared ones.");
    default: return t("The mail server does not allow this.");
  }
}

/** Memo: the props are stable (App keeps the same folder list and callbacks), so typing or opening a dialog does not redraw the tree. */
export const FolderTree = memo(FolderTreeView);
function FolderTreeView({ folders, accountId, activeId, onSelect, onMoved, canShare, heading, headingTitle, headingSlot, accounts, onAccount, onAccountSettings }: {
  folders: Folder[]; accountId: string; activeId: string | null; onSelect: (id: string) => void; onMoved: () => void;
  /** The account's name above its folders, with the New folder button beside it. */
  heading?: string; headingTitle?: string;
  /** Where the name goes: above the list, so it stays while the folders scroll (null: not there yet). Without it, the name is part of the list. */
  headingSlot?: HTMLElement | null;
  /** Every account, by name. With more than one, the name above the folders is a button to change account. */
  accounts?: { id: string; name: string }[];
  onAccount?: (id: string) => void;
  /** The mail server lets you share folders (IMAP ACL). */
  canShare?: boolean;
  /** Opens this account's settings (from the right-click menu on its name). */
  onAccountSettings?: () => void;
}) {
  useLang(); // memo: redraw when the language changes
  const [sharing, setSharing] = useState<Folder | null>(null);
  const storeKey = `ncmail.expanded.${accountId}`;
  const saved = () => new Set<string>(JSON.parse(localStorage.getItem(storeKey) ?? "[]"));
  const [open, setOpen] = useState<Set<string>>(saved);
  // another account chosen: its own opened folders, not the last one's
  const [openOf, setOpenOf] = useState(storeKey);
  if (openOf !== storeKey) { setOpenOf(storeKey); setOpen(saved()); }
  /** The folder a drag is over (its id), or TOP: the account's name, for the top level. */
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  /** A closed folder held under a drag opens after a moment, so a drop can reach its subfolders. */
  const openTimer = useRef<{ key: string; timer: ReturnType<typeof setTimeout> } | null>(null);
  const holdOver = (key: string | null) => {
    if (openTimer.current?.key === key) return;
    if (openTimer.current) clearTimeout(openTimer.current.timer);
    openTimer.current = key ? { key, timer: setTimeout(() => { openTimer.current = null; expandKeys([key]); }, 700) } : null;
  };
  const tree = useMemo(() => buildTree(folders), [folders]);
  const toast = useToast();
  const dialog = useDialog();
  const ctx = useContextMenu();
  const msgs = (n: number) => tn("{count} message", "{count} messages", n, { count: fmtNumber(n) });
  /** Said as the message list says it: "Archived 3 messages", "Moved 1 message to Clients/Acme", with Undo. */
  const moved = (n: number, to: Folder, token: string | null, what = to.specialUse === "\\Archive" ? tn("Archived {count} message", "Archived {count} messages", n) : tn("Moved {count} message to {folder}", "Moved {count} messages to {folder}", n, { folder: folderPath(to) })) => {
    toast({ message: what, action: token ? { label: t("Undo"), run: () => undoMove(token).then(() => { window.dispatchEvent(new Event("brevduva:bulkmoved")); onMoved(); }).catch((e) => toast({ message: e.message, kind: "error" })) } : undefined });
  };
  const filtersPage = settingsPath(heading, t("Filters and vacation"));

  const toggle = (key: string) => setOpen((cur) => {
    const next = new Set(cur);
    next.has(key) ? next.delete(key) : next.add(key);
    localStorage.setItem(storeKey, JSON.stringify([...next]));
    return next;
  });

  const setBranch = (n: Node, on: boolean) => setOpen((cur) => {
    const next = new Set(cur);
    const walk = (x: Node) => { if (x.children.length) { on ? next.add(x.key) : next.delete(x.key); x.children.forEach(walk); } };
    walk(n); localStorage.setItem(storeKey, JSON.stringify([...next]));
    return next;
  });
  const expandKeys = (keys: string[]) => setOpen((cur) => {
    const next = new Set(cur); keys.forEach((k) => next.add(k));
    localStorage.setItem(storeKey, JSON.stringify([...next]));
    return next;
  });
  const changed = () => { onMoved(); window.dispatchEvent(new Event("brevduva:refresh")); };
  // A folder that becomes the open one (clicked, or opened from a search result or a link) has its branches opened once;
  // after that they open and close as the person chooses, also while the open folder is inside them.
  const openedFor = useRef<string | null>(null);
  useEffect(() => {
    if (!activeId || openedFor.current === activeId) return; // once per folder opened, not again on every folder-list refresh
    const keys = branchesAbove(tree, activeId);
    if (!keys) return; // not in the tree yet: when it arrives
    openedFor.current = activeId;
    if (keys.some((k) => !open.has(k))) expandKeys(keys);
  }, [activeId, tree]);

  /** New folder at the top of the account, or inside `parent`. */
  const createFolder = async (parent?: Folder) => {
    const name = await dialog.prompt({ title: parent ? t("New folder in {folder}", { folder: folderName(parent) }) : t("New folder"), label: t("Name"), confirmLabel: t("Create"),
      message: parent ? undefined : t("The folder is created on your mail server, so it shows in your other mail apps too.") });
    if (!name) return;
    try {
      await api(`/accounts/${accountId}/folders`, { method: "POST", body: JSON.stringify({ name, parentId: parent?.id ?? null }) });
      if (parent) expandKeys([parent.path]);
      toast({ kind: "success", message: t("Created {name}", { name }) });
      changed();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };

  /** What a rename or move did to the filters that file mail into the folder; `note`: something to act on. */
  const filterNotes = (r: Moved) => {
    const filters = r.filtersUpdated ? tn("{count} filter now files into the new name.", "{count} filters now file into the new name.", r.filtersUpdated) : "";
    const left = r.filtersNotUpdated ? tn("{count} filter still files into the old name, because the new folder path is too long for a filter: change it in {page}.", "{count} filters still file into the old name, because the new folder path is too long for a filter: change them in {page}.", r.filtersNotUpdated, { page: filtersPage }) : "";
    const later = r.filtersPending ? t("Your filters that file into it are being updated to the new name.") : "";
    const failed = r.filtersFailed ? t("Your filters could not be updated to the new name: check them in {page}.", { page: filtersPage }) : "";
    return { notes: [filters, later, left, failed].filter(Boolean), note: !!(left || failed) };
  };
  /** Branches open at a folder's old path stay open at its new one. */
  const keepOpen = (from: string, to: string, delim: string, also: string[] = []) => setOpen((cur) => {
    const next = new Set([...[...cur].map((k) => (inside(k, from, delim) ? to + k.slice(from.length) : k)), ...also]);
    localStorage.setItem(storeKey, JSON.stringify([...next]));
    return next;
  });

  /** A folder moved from its menu keeps the keyboard focus at its new place (its row is drawn anew there). */
  const focusAfter = useRef<string | null>(null);
  useEffect(() => {
    const id = focusAfter.current;
    if (!id) return;
    const el = document.querySelector<HTMLElement>(`[data-folder-id="${CSS.escape(id)}"]`);
    if (el) { focusAfter.current = null; el.focus(); }
  });

  /** Moves a folder (with its subfolders) into `target`, or to the top of the account, with Undo. `keyboard`: chosen
   * from its menu, so the focus follows it. */
  const moveFolder = async (f: Folder, target: Folder | null, keyboard = false) => {
    const why = whyNotMoveTo(f, target, folders);
    if (why === "same") return;
    if (why) { toast({ kind: "error", message: moveRefusal(why, f, target) }); return; }
    const from = parentPath(f);
    const back = from === null ? null : folders.find((x) => x.accountId === f.accountId && x.path === from);
    try {
      const r = await api<Moved>(`/folders/${f.id}`, { method: "PATCH", body: JSON.stringify({ parentId: target?.id ?? null }) });
      if (r.path === f.path) { toast({ message: t("{folder} is already there.", { folder: folderName(f) }) }); return; } // (servers whose top is inside Inbox)
      keepOpen(f.path, r.path, f.delimiter || "/", target ? [target.path, ...ancestors(target)] : []);
      if (keyboard) focusAfter.current = f.id;
      const { notes, note } = filterNotes(r);
      const name = folderName(f);
      // Undo moves it back where it was (not when it sat in a folder the server only implies)
      const undo = from === null || back ? { label: t("Undo"), run: () => api<Moved>(`/folders/${f.id}`, { method: "PATCH", body: JSON.stringify({ parentId: back?.id ?? null }) })
        .then((u) => { keepOpen(r.path, u.path, f.delimiter || "/"); toast({ kind: "success", message: t("Moved {folder} back.", { folder: name }) }); changed(); })
        .catch((e: any) => toast({ kind: "error", message: e.message })) } : undefined;
      const said = target ? t("Moved {folder} into {target}.", { folder: name, target: folderPath(target) }) : t("Moved {folder} to the top level.", { folder: name });
      toast({ kind: note ? "info" : "success", message: [said, ...notes].join(" "), action: undo, ttl: note ? 12000 : undefined });
      changed();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };

  const renameFolder = async (f: Folder) => {
    const name = await dialog.prompt({ title: t("Rename {folder}", { folder: folderName(f) }), label: t("New name"), initial: f.name, confirmLabel: t("Rename") });
    if (!name || name === f.name) return;
    try {
      const r = await api<Moved>(`/folders/${f.id}`, { method: "PATCH", body: JSON.stringify({ name }) });
      keepOpen(f.path, r.path, f.delimiter || "/"); // open branches stay open under their new name
      const { notes, note } = filterNotes(r);
      toast({ kind: note ? "info" : "success", message: [t("Renamed to {name}.", { name }), ...notes].join(" "), ttl: note ? 12000 : undefined });
      changed();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };

  const deleteFolder = async (f: Folder, permanent: boolean) => {
    const delim = f.delimiter || "/";
    const below = folders.filter((x) => x.id !== f.id && inside(x.path, f.path, delim));
    const count = [f, ...below].reduce((s, x) => s + (x.total ?? 0), 0);
    const name = folderName(f);
    const subs = below.length ? tn("its subfolder", "its {count} subfolders", below.length) : "";
    const n = count ? msgs(count) : "";
    const what = subs && n ? t("{folder}, with {subfolders} and {messages},", { folder: name, subfolders: subs, messages: n })
      : subs || n ? t("{folder}, with {contents},", { folder: name, contents: subs || n }) : name;
    const ok = await dialog.confirm(permanent
      ? { title: t("Delete {folder} forever?", { folder: name }), message: t("{what} is deleted from your mail server. This cannot be undone.", { what }), confirmLabel: t("Delete forever"), danger: true }
      : { title: t("Delete {folder}?", { folder: name }), message: t("{what} is moved to Trash, where you can delete it forever.", { what }), confirmLabel: t("Move to Trash"), danger: true });
    if (!ok) return;
    try {
      const r = await api<{ movedToTrash: boolean; filtersStillUsing: number }>(`/folders/${f.id}${permanent ? "?permanent=1" : ""}`, { method: "DELETE" });
      const gone = !r.movedToTrash && activeId && (activeId === f.id || below.some((x) => x.id === activeId));
      if (gone) { const inbox = folders.find(isInbox); if (inbox) onSelect(inbox.id); }
      const filters = r.filtersStillUsing ? tn("A filter still files mail into it and would create it again: change it in {page}.", "{count} filters still file mail into it and would create it again: change them in {page}.", r.filtersStillUsing, { page: filtersPage }) : "";
      // Undo puts it back where it was, under its old name
      const from = parentPath(f);
      const parent = from === null ? null : folders.find((x) => x.accountId === f.accountId && x.path === from);
      const undo = r.movedToTrash && (from === null || parent) ? { label: t("Undo"), run: () => api(`/folders/${f.id}`, { method: "PATCH", body: JSON.stringify({ name: f.name, parentId: parent?.id ?? null }) })
        .then(() => { toast({ kind: "success", message: t("Restored {folder}", { folder: name }) }); changed(); }).catch((e: any) => toast({ kind: "error", message: e.message })) } : undefined;
      toast({ kind: r.filtersStillUsing ? "info" : "success", message: [r.movedToTrash ? t("Moved {folder} to Trash.", { folder: name }) : t("Deleted {folder}.", { folder: name }), filters].filter(Boolean).join(" "), action: undo, ttl: r.filtersStillUsing ? 12000 : undefined });
      changed();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };

  const menuFor = (n: Node, f: Folder | undefined): MenuItem[] => {
    const items: MenuItem[] = [];
    if (f?.selectable) {
      items.push({ label: t("Open"), icon: "folderOpen", hint: GO_HINT[f.specialUse ?? ""], onClick: () => onSelect(f.id) });
      items.push({ label: t("Refresh"), icon: "refresh", onClick: async () => { await api(`/folders/${f.id}/sync`, { method: "POST" }).catch(() => {}); setTimeout(() => { onMoved(); window.dispatchEvent(new Event("brevduva:refresh")); }, 800); } });
      if (f.unseen > 0) items.push({ label: t("Mark all {count} as read", { count: fmtNumber(f.unseen) }), icon: "mailOpen", onClick: async () => {
        try { await bulk({ action: "read", scope: "folder", folderId: f.id, unreadOnly: true }); toast({ kind: "success", message: t("Marked everything in {folder} as read", { folder: folderName(f) }) }); onMoved(); window.dispatchEvent(new Event("brevduva:refresh")); }
        catch (e: any) { toast({ kind: "error", message: e.message }); } } });
      if ((f.specialUse === "\\Trash" || f.specialUse === "\\Junk") && f.total > 0) {
        const trash = f.specialUse === "\\Trash";
        // emptying Trash deletes forever; junk goes to Trash, with Undo like any other move there
        items.push({ divider: true, label: "" }, { label: trash ? t("Empty Trash ({count})…", { count: fmtNumber(f.total) }) : t("Move all junk to Trash ({count})…", { count: fmtNumber(f.total) }), icon: "trash", danger: true, onClick: async () => {
          const ok = await dialog.confirm(trash
            ? { title: t("Empty {folder}?", { folder: folderName(f) }), message: tn("The {count} message in it is deleted forever. This cannot be undone.", "All {count} messages in it are deleted forever. This cannot be undone.", f.total), confirmLabel: t("Empty Trash"), danger: true }
            : { title: t("Move all junk to Trash?"), message: tn("The {count} message in {folder} is moved to Trash.", "All {count} messages in {folder} are moved to Trash.", f.total, { folder: folderName(f) }), confirmLabel: t("Move to Trash"), danger: true });
          if (!ok) return;
          try {
            const r = await bulk({ action: "delete", scope: "folder", folderId: f.id });
            if (trash) toast({ kind: "success", message: tn("Emptied Trash: deleted {count} message forever", "Emptied Trash: deleted {count} messages forever", r.affected) });
            else moved(r.affected, f, r.undo, tn("Moved {count} message to Trash", "Moved {count} messages to Trash", r.affected));
            onMoved(); window.dispatchEvent(new Event("brevduva:bulkmoved"));
          } catch (e: any) { toast({ kind: "error", message: e.message }); } } });
      }
    }
    // making, renaming and deleting folders, where the server allows it
    if (f && !(isShared(f) && !f.selectable && !(f.rights ?? "").includes("k"))) {
      const manage: MenuItem[] = [];
      // (not in Inbox where it is the top of your own folders: a folder made there would land at the top)
      if (mayCreateIn(f) && !(isInbox(f) && folders.some((x) => x.prefix === f.path + (f.delimiter || "/")))) manage.push({ label: t("New folder inside…"), icon: "plus", onClick: () => createFolder(f) });
      if (mayManage(f)) {
        const trash = folders.find((x) => x.specialUse === "\\Trash" && own(x));
        const permanent = !own(f) || !trash || inside(f.path, trash.path, trash.delimiter || f.delimiter || "/");
        manage.push({ label: t("Rename…"), icon: "edit", onClick: () => renameFolder(f) });
        // the drag's twin, for the keyboard: where this folder may go
        if (!whyNotMovable(f, folders)) {
          const places: MenuItem[] = [
            ...(whyNotMoveTo(f, null, folders) === null ? [{ label: t("Top level"), icon: "folder" as const, onClick: () => moveFolder(f, null, true) }] : []),
            ...moveTargets(f, folders.filter((x) => x.accountId === f.accountId)).sort((a, b) => folderPath(a).localeCompare(folderPath(b))).map((x) => ({ label: folderPath(x), icon: folderIcon(x.specialUse), onClick: () => moveFolder(f, x, true) })),
          ];
          manage.push(places.length ? { label: t("Move folder to"), icon: "folderOpen", children: places, filterable: places.length > 8 } : { label: t("Move folder to"), icon: "folderOpen", disabled: true });
        }
        manage.push({ label: permanent ? t("Delete forever…") : t("Delete folder…"), icon: "trash", danger: true, onClick: () => deleteFolder(f, permanent) });
      }
      if (manage.length) { if (items.length) items.push({ divider: true, label: "" }); items.push(...manage); }
    }
    // who may use the folder: your own (when the server can share), or any where the server lets you manage access
    if (f?.selectable && canShare && (!isShared(f) || (f.rights ?? "").includes("a"))) items.push({ divider: true, label: "" }, { label: t("Sharing…"), icon: "user", onClick: () => setSharing(f) });
    if (f && isShared(f) && f.selectable) {
      const how = !can(f, "r") ? t("no access") : can(f, "te") ? t("you can read and change it") : t("read only");
      const whose = f.namespace === "shared" ? t("Public folder") : f.sharedOwner ? t("Shared by {owner}", { owner: f.sharedOwner }) : t("Shared folder");
      items.unshift({ label: t("{whose}: {how}", { whose, how }), icon: "user", disabled: true }, { divider: true, label: "" });
    }
    if (n.children.length) { if (items.length) items.push({ divider: true, label: "" }); items.push({ label: t("Expand all subfolders"), icon: "chevronDown", onClick: () => setBranch(n, true) }, { label: t("Collapse all subfolders"), icon: "chevronRight", onClick: () => setBranch(n, false) }); }
    return items;
  };

  const render = (n: Node, depth: number): React.ReactNode => {
    const f = n.folder;
    const hasKids = n.children.length > 0;
    // The branch holding the selected folder is always shown open.
    const expanded = open.has(n.key);
    const own = f?.unseen ?? 0;
    const hidden = hasKids && !expanded ? unreadBelow(n).reduce((s, x) => s + x.unseen, 0) : 0; // unread inside collapsed children
    const selectable = !!f?.selectable;
    const movable = !!f && !whyNotMovable(f, folders);
    /** The folder being dragged may be dropped here. */
    const folderFits = () => { const id = draggingFolder(); const g = id ? folders.find((x) => x.id === id) : null; return !!g && !!f && whyNotMoveTo(g, f, folders) === null; };
    const mailFits = (e: React.DragEvent) => selectable && can(f, "i") && f!.id !== activeId && mailDropAllowedIn(accountId) && (e.dataTransfer.types.includes(MESSAGE) || e.dataTransfer.types.includes(BULK));
    return (
      <div key={n.key}>
        <div className={`nav-row${dropTarget === f?.id ? " drop" : ""}`} style={{ "--depth": depth } as React.CSSProperties} onContextMenu={(e) => { const m = menuFor(n, f); if (m.length) ctx(e, m); }}>
          <button className="twisty" aria-label={expanded ? t("Collapse {folder}", { folder: f ? folderName(f) : n.name }) : t("Expand {folder}", { folder: f ? folderName(f) : n.name })} aria-expanded={hasKids ? expanded : undefined}
            style={{ visibility: hasKids ? "visible" : "hidden" }} onClick={() => toggle(n.key)}><Icon name={expanded ? "chevronDown" : "chevronRight"} size={14} /></button>
          <button className={`nav-item${f && f.id === activeId ? " active" : ""}${own > 0 && !quiet(f) ? " unread" : hidden > 0 ? " unread-inside" : ""}`} style={{ flex: 1, minWidth: 0 }} aria-current={f && f.id === activeId ? "true" : undefined} data-folder-id={f?.id}
            onClick={() => (selectable ? onSelect(f!.id) : toggle(n.key))}
            onMouseEnter={() => { if (selectable) { clearTimeout(hoverTimer.current); hoverTimer.current = setTimeout(() => prefetch(openingListPath(f!.id)), 150); } }}
            onMouseLeave={() => clearTimeout(hoverTimer.current)}
            draggable={movable || undefined}
            onDragStart={movable ? (e) => { e.dataTransfer.setData(FOLDER, f!.id); e.dataTransfer.effectAllowed = "move"; startFolderDrag(f!.id); } : undefined}
            onDragOver={(e) => {
              const fits = e.dataTransfer.types.includes(FOLDER) ? folderFits() : mailFits(e);
              if (hasKids && !expanded && [FOLDER, MESSAGE, BULK].some((x) => e.dataTransfer.types.includes(x))) holdOver(n.key);
              if (fits) { e.preventDefault(); e.dataTransfer.dropEffect = "move"; setDropTarget(f!.id); }
            }}
            onDragLeave={(e) => {
              if (e.currentTarget.contains(e.relatedTarget as globalThis.Node | null)) return; // onto its own icon or name: still over it
              setDropTarget((d) => (d === f?.id ? null : d)); if (openTimer.current?.key === n.key) holdOver(null);
            }}
            onDrop={async (e) => {
              e.preventDefault(); setDropTarget(null); holdOver(null);
              if (e.dataTransfer.types.includes(FOLDER)) {
                const id = droppedFolder((type) => e.dataTransfer.getData(type));
                endFolderDrag();
                const g = id ? folders.find((x) => x.id === id) : null;
                if (g && f) await moveFolder(g, f);
                return;
              }
              // only a drag this window started, and only its messages and conversations
              const drop = droppedMail((type) => e.dataTransfer.getData(type));
              endMailDrag();
              if (!drop || !selectable || !can(f, "i") || f!.id === activeId || !mailDropAllowedIn(accountId)) return;
              if (e.dataTransfer.types.includes(BULK)) {
                const r = await bulkMove({ messageIds: drop.messageIds, threadIds: drop.threadIds, folderId: drop.folderId, action: "move", targetFolderId: f!.id }).catch((er) => { toast({ message: er.message, kind: "error" }); return null; });
                if (r) { moved(r.affected, f!, r.undo); window.dispatchEvent(new Event("brevduva:bulkmoved")); onMoved(); }
                return;
              }
              const id = drop.messageIds[0]!;
              const r = await bulkMove({ messageIds: [id], action: "move", targetFolderId: f!.id }).catch((er) => { toast({ message: er.message, kind: "error" }); return null; });
              if (r) { moved(1, f!, r.undo); window.dispatchEvent(new CustomEvent("brevduva:moved", { detail: id })); onMoved(); }
            }}>
            <Icon name={isShared(f) && !selectable ? "user" : !f?.specialUse && n.name === "Snoozed" ? "clock" : folderIcon(f?.specialUse ?? null)} size={16} />
            <span className="nav-name">{f?.specialUse ? folderName(f) : rootLabel(f, selectable) ?? folderName({ name: n.name, specialUse: null })}</span>
            {own > 0 && <span className={`nav-count`}>{fmtNumber(own)}</span>}
            {hidden > 0 && <span className="nav-count inside" title={`${t("Unread in subfolders")}\n${unreadBelow(n).map((x) => `${folderPath(x)}: ${fmtNumber(x.unseen)}`).join("\n")}`}
              onClick={(e) => { e.stopPropagation(); expandKeys(branchesToUnread(n)); }}>{fmtNumber(hidden)}</span>}
          </button>
        </div>
        {hasKids && expanded && n.children.map((c) => render(c, depth + 1))}
      </div>
    );
  };

  const newFolderMenu: MenuItem[] = [
    { label: t("New folder…"), icon: "plus", onClick: () => createFolder() },
    { label: t("Refresh all folders"), icon: "refresh", onClick: async () => { await api(`/accounts/${accountId}/sync`, { method: "POST" }).catch(() => {}); setTimeout(() => { onMoved(); window.dispatchEvent(new Event("brevduva:refresh")); }, 1500); } },
    ...(onAccountSettings ? [{ divider: true, label: "" }, { label: t("Account settings"), icon: "settings" as const, onClick: onAccountSettings }] : []),
  ];
  // the account's name opens the list of accounts, and a click on it again closes that
  const switching = (accounts?.length ?? 0) > 1 && !!onAccount;
  const [choosing, setChoosing] = useState(false);
  const wasOpen = useRef(false);
  const chooseAccount = (el: HTMLElement) => {
    if (wasOpen.current) { wasOpen.current = false; return; }
    const r = el.getBoundingClientRect();
    ctx({ clientX: r.left, clientY: r.bottom + 4, preventDefault: () => {} },
      accounts!.map((a) => ({ label: a.name, checked: a.id === accountId, onClick: () => { if (a.id !== accountId) onAccount!(a.id); } })),
      () => setChoosing(false), { filterable: true });
    setChoosing(true);
  };
  const top = heading && (
    <div className={`nav-heading-row${dropTarget === TOP ? " drop" : ""}`} onContextMenu={(e) => ctx(e, newFolderMenu)}
      onDragOver={(e) => {
        const id = e.dataTransfer.types.includes(FOLDER) ? draggingFolder() : null;
        const g = id ? folders.find((x) => x.id === id) : null;
        if (g && whyNotMoveTo(g, null, folders) === null) { e.preventDefault(); e.dataTransfer.dropEffect = "move"; setDropTarget(TOP); }
      }}
      onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as globalThis.Node | null)) setDropTarget((d) => (d === TOP ? null : d)); }}
      onDrop={async (e) => {
        e.preventDefault(); setDropTarget(null);
        const id = droppedFolder((type) => e.dataTransfer.getData(type));
        endFolderDrag();
        const g = id ? folders.find((x) => x.id === id) : null;
        if (g) await moveFolder(g, null);
      }}>
      {switching
        ? <button type="button" className="nav-heading nav-account-pick" title={headingTitle} aria-haspopup="menu" aria-expanded={choosing} aria-label={t("Account: {name}", { name: heading })}
            onPointerDown={() => { wasOpen.current = choosing; }} onClick={(e) => chooseAccount(e.currentTarget)}><span>{heading}</span><Icon name="chevronDown" size={12} /></button>
        : <div className="nav-heading" title={headingTitle}>{heading}</div>}
      {dropTarget === TOP && <span className="nav-drop-hint">{t("Move to the top level")}</span>}
      <IconButton icon="plus" label={t("New folder")} size={14} className="nav-heading-add" onClick={() => createFolder()} />
    </div>
  );
  return <>
    {headingSlot === undefined ? top : headingSlot && createPortal(top, headingSlot)}
    {tree.map((n) => render(n, 0))}{sharing && <ShareFolder folder={sharing} onClose={() => setSharing(null)} />}
  </>;
}
