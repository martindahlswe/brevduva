import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { hintFor } from "./commands.ts";
import { withHint } from "./shortcuts.ts";
import { createPortal } from "react-dom";
import { api, avatarColor, initials } from "./api.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, IconButton, Skeleton, useDialog, useToast, isTyping, type MenuItem } from "./ui.tsx";
import { useContextMenu } from "./ContextMenu.tsx";
import "./contacts.css";
import { FloatWindow, inFloat } from "./FloatWindow.tsx";
import { fmtLongDate } from "./format.ts";
import { PhotoCrop } from "./PhotoCrop.tsx";
import { contactPhotoUrl, refreshContactPhotos } from "./contactPhotos.ts";
import { DuplicateList, MergePanel, dupKey, type DupSet } from "./ContactMerge.tsx";
import { contactKey } from "./contactKeys.ts";
import { addVips, isVip, removeVips, useVips } from "./vips.tsx";

/**
 * Contacts: the people in the address books connected under Settings > Calendars and contacts (Nextcloud or any CardDAV
 * server). Cards are listed from the copy the service keeps (dav/addressbook.ts) and changes go straight to the server, so
 * they show in every other app that uses the same address book.
 *
 * Groups are listed under their address book. Some are Nextcloud Contacts' own (a name in each member's CATEGORIES, so a
 * change is made card by card, and only on cards that can be written). Groups made here are group cards (the format Apple's
 * Contacts uses), kept in an address book that can be written: they exist while empty and may hold anyone in that server's
 * address books, read-only ones too. The user's Nextcloud Teams are shown read-only. A group with the same name in two
 * address books is two groups: each is changed in its own address book, and one of them may be read-only.
 */

interface Book { id: string; name: string; accountId?: string; account: string; nextcloud: boolean; enabled: boolean; readOnly: boolean; count: number; syncedAt: string | null }
interface Row { id: string; bookId: string; name: string; emails: string[]; phones: string[]; org: string; categories: string[]; /** the photo's fingerprint, when it has one */ photo?: string | null }
/** A group card (made here or by Apple's Contacts), with the contacts it names that were found, and how many were not. */
interface AppleGroup { id: string; bookId: string; name: string; members: string[]; missing: number }
interface Team { id: string; name: string; description: string; members: { name: string; email: string; kind: string }[] }
/** What the list is narrowed to: a group of one address book (a CATEGORIES name or an Apple group card), or a team. */
type GroupRef = { kind: "category"; bookId: string; name: string } | { kind: "apple"; id: string } | { kind: "team"; id: string };
interface Group { key: string; ref: GroupRef; bookId: string; name: string; members: Row[]; apple: boolean; missing: number }
const groupKey = (g: GroupRef) => (g.kind === "category" ? `c\n${g.bookId}\n${g.name}` : `${g.kind}\n${g.id}`);
const people = (n: number) => (n === 1 ? "1 contact" : `${n.toLocaleString()} contacts`);
const cleanName = (s: string) => s.replace(/[\u0000-\u001f\u007f]/g, " ").replace(/\s+/g, " ").trim().slice(0, 200);
interface Typed { type: string; value: string }
interface Address { type: string; street: string; city: string; region: string; postcode: string; country: string }
interface Card {
  id: string; bookId: string; readOnly: boolean; etag: string; uid: string;
  name: string; given: string; family: string; nickname: string; org: string; title: string;
  emails: Typed[]; phones: Typed[]; addresses: Address[]; urls: Typed[]; birthday: string; note: string; photo: string | null;
  categories: string[];
}
type Fields = Omit<Card, "id" | "bookId" | "readOnly" | "etag" | "uid" | "photo">;

const TYPE_TEXT: Record<string, string> = { home: "Home", work: "Work", mobile: "Mobile", other: "Other", fax: "Fax", pager: "Pager", main: "Main", iphone: "iPhone" };
const typeText = (t: string) => TYPE_TEXT[t] ?? (t ? t[0]!.toUpperCase() + t.slice(1) : "");
const EMAIL_TYPES = ["", "home", "work", "other"], PHONE_TYPES = ["", "mobile", "home", "work", "main", "fax", "other"], PLACE_TYPES = ["", "home", "work", "other"];
function birthdayText(b: string): string {
  if (/^--\d{2}-\d{2}$/.test(b)) return fmtLongDate(new Date(2000, Number(b.slice(2, 4)) - 1, Number(b.slice(5, 7))), false);
  const m = b.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  return m ? fmtLongDate(new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]))) : b;
}
/** The letter a contact is filed under (accents folded, so Ö is not after Z on its own unless the language says so). */
const letterOf = (name: string) => { const c = name.trim().charAt(0).toLocaleUpperCase(); return /\p{L}/u.test(c) ? c : "#"; };
/** For searching: lower case without accents, so "emile" finds Émile. */
const fold = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
const collator = new Intl.Collator([], { sensitivity: "base", numeric: true });
/** A .vcf file of an address book, or of chosen contacts, downloaded the way a message's .eml is. */
const exportVcf = (what: { book: string } | { ids: string[] }) => {
  window.location.href = `/api/addressbook/export?${"book" in what ? `book=${encodeURIComponent(what.book)}` : `ids=${what.ids.map(encodeURIComponent).join(",")}`}`;
};
/** A contact's photo in the list, or initials on a colour. */
function RowAvatar({ r }: { r: Pick<Row, "id" | "name" | "emails" | "photo"> }) {
  const [broken, setBroken] = useState(false);
  if (r.photo && !broken) return <img className="avatar sm" src={contactPhotoUrl(r.id, r.photo)} alt="" aria-hidden loading="lazy" onError={() => setBroken(true)} />;
  return <span className="avatar sm" style={{ background: avatarColor(r.emails[0] || r.name) }} aria-hidden>{initials(r.name || r.emails[0] || "?")}</span>;
}
const safeUrl = (u: string) => (/^https?:\/\//i.test(u) ? u : /^[\w.-]+\.[a-z]{2,}(\/|$)/i.test(u) ? `https://${u}` : null);

/** `tools`: the place in the app's header for this view's search and Refresh (the same place in every view). */
export function ContactsApp({ navOpen, onCloseNav, onManage, onCompose, tools }: { navOpen: boolean; onCloseNav: () => void; onManage: () => void; onCompose: (to: string, note?: string) => void; tools?: HTMLElement | null }) {
  const toast = useToast();
  const dialog = useDialog();
  const vips = useVips();
  const [books, setBooks] = useState<Book[] | null>(null);
  const [rows, setRows] = useState<Row[]>([]);
  const [loading, setLoading] = useState(false);
  const [errors, setErrors] = useState<{ account: string; error: string }[]>([]);
  const [q, setQ] = useState("");
  const [bookFilter, setBookFilter] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [card, setCard] = useState<Card | null>(null);
  const [editor, setEditor] = useState<{ card?: Card; init?: Partial<Fields> } | null>(null);
  const [appleGroups, setAppleGroups] = useState<AppleGroup[]>([]);
  const [teams, setTeams] = useState<Team[]>([]);
  const [group, setGroup] = useState<GroupRef | null>(null);
  const [progress, setProgress] = useState<{ label: string; done: number; total: number } | null>(null);
  /** Contacts chosen together (Cmd/Ctrl-click, Shift-click), to export or merge. */
  const [selected, setSelected] = useState<Set<string>>(new Set());
  /** The Duplicates view: the sets found, the one open, the ones said not to be duplicates (until Contacts is opened again). */
  const [dupView, setDupView] = useState(false);
  const [dups, setDups] = useState<DupSet[] | null>(null);
  const [dupOpen, setDupOpen] = useState<string | null>(null);
  const [skipped, setSkipped] = useState<Set<string>>(new Set());
  /** Chosen contacts being merged. */
  const [mergeIds, setMergeIds] = useState<string[] | null>(null);
  const [importing, setImporting] = useState(false);
  const importInput = useRef<HTMLInputElement>(null);
  const importBook = useRef<string | null>(null);
  void navOpen;

  const loadBooks = useCallback(() => api<Book[]>("/addressbook/books").then(setBooks).catch(() => setBooks([])), []);
  const seq = useRef(0);
  const loadCards = useCallback(async (refresh = false) => {
    const n = ++seq.current;
    setLoading(true);
    try {
      const r = await api<{ cards: Row[]; groups?: AppleGroup[]; errors: { account: string; error: string }[] }>(`/addressbook/cards${refresh ? "?refresh=1" : ""}`);
      if (n !== seq.current) return;
      setRows(r.cards.map((c) => ({ ...c, categories: c.categories ?? [] }))); setAppleGroups(r.groups ?? []); setErrors(r.errors);
      if (refresh) loadBooks();
      // photos changed here show in the mail list too
      void refreshContactPhotos();
    } catch (e: any) { if (n === seq.current) toast({ kind: "error", message: e.message }); }
    finally { if (n === seq.current) setLoading(false); }
  }, [toast, loadBooks]);
  useEffect(() => { loadBooks(); loadCards(); }, [loadBooks, loadCards]);
  // the user's Nextcloud Teams, when that Nextcloud has them (nothing is said when it does not)
  useEffect(() => { api<{ available: boolean; teams: Team[] }>("/addressbook/teams").then((t) => setTeams(t.available ? t.teams : [])).catch(() => {}); }, []);
  // what changed in other apps shows when you come back
  useEffect(() => {
    const again = () => { if (!document.hidden) loadCards(); };
    window.addEventListener("focus", again);
    return () => window.removeEventListener("focus", again);
  }, [loadCards]);

  const openCard = useCallback(async (id: string | null) => {
    setSelectedId(id);
    if (!id) { setCard(null); return; }
    try { const c = await api<Card>(`/addressbook/card?id=${encodeURIComponent(id)}`); setCard((cur) => (id === c.id ? c : cur)); }
    catch (e: any) { setCard(null); toast({ kind: "error", message: e.message }); }
  }, [toast]);

  // each address book's groups: the names in its cards' CATEGORIES (and new ones with no one in them yet), and Apple's group cards
  const groupsByBook = useMemo(() => {
    const out = new Map<string, Group[]>();
    const add = (g: Group) => { const l = out.get(g.bookId) ?? []; l.push(g); out.set(g.bookId, l); };
    const cats = new Map<string, Row[]>();
    for (const r of rows) for (const c of r.categories) { const k = `${r.bookId}\n${c}`; const l = cats.get(k); if (l) l.push(r); else cats.set(k, [r]); }
    for (const [k, members] of cats) {
      const [bookId, name] = k.split("\n") as [string, string];
      const ref: GroupRef = { kind: "category", bookId, name };
      add({ key: groupKey(ref), ref, bookId, name, members, apple: false, missing: 0 });
    }
    const byId = new Map(rows.map((r) => [r.id, r]));
    for (const a of appleGroups) {
      const ref: GroupRef = { kind: "apple", id: a.id };
      const members = a.members.map((id) => byId.get(id)).filter((r): r is Row => !!r);
      // a member in an address book that is switched off counts as not found too
      add({ key: groupKey(ref), ref, bookId: a.bookId, name: a.name, members, apple: true, missing: a.missing + a.members.length - members.length });
    }
    for (const l of out.values()) l.sort((x, y) => collator.compare(x.name, y.name));
    return out;
  }, [rows, appleGroups]);
  const allGroups = useMemo(() => [...groupsByBook.values()].flat(), [groupsByBook]);
  const current = group && group.kind !== "team" ? (groupsByBook.get(group.kind === "category" ? group.bookId : appleGroups.find((a) => a.id === group.id)?.bookId ?? "") ?? []).find((g) => g.key === groupKey(group)) ?? null : null;
  const team = group?.kind === "team" ? teams.find((t) => t.id === group.id) ?? null : null;
  /** A team's members that match the search: the search box filters a team as it does a group. */
  const teamShown = useMemo(() => {
    const words = fold(q.trim()).split(/\s+/).filter(Boolean);
    return (team?.members ?? []).filter((m) => { const hay = fold(`${m.name} ${m.email}`); return words.every((w) => hay.includes(w)); });
  }, [team, q]);

  const shown = useMemo(() => {
    if (team) return [];
    const words = fold(q.trim()).split(/\s+/).filter(Boolean);
    const inGroup = current ? new Set(current.members.map((r) => r.id)) : null;
    return rows
      // a group card's members may be in other address books of its server: in a group, the group decides
      .filter((r) => (inGroup ? inGroup.has(r.id) : !bookFilter || r.bookId === bookFilter))
      .filter((r) => { const hay = fold(`${r.name} ${r.org} ${r.emails.join(" ")} ${r.phones.join(" ")}`); return words.every((w) => hay.includes(w)); })
      .sort((a, b) => collator.compare(a.name || a.emails[0] || "", b.name || b.emails[0] || ""));
  }, [rows, q, bookFilter, current, team]);
  const letters = useMemo(() => {
    // letters the sort counts as one (E and É) are one heading, so a heading never comes twice; keys are unique all the same,
    // as a repeated key made React keep rows that were no longer in the list
    const out: { key: string; letter: string; rows: Row[] }[] = [];
    for (const r of shown) {
      const l = letterOf(r.name || r.emails[0] || ""), last = out.at(-1);
      if (last && collator.compare(last.letter, l) === 0) last.rows.push(r);
      else out.push({ key: `${out.length}:${l}`, letter: l, rows: [r] });
    }
    return out;
  }, [shown]);

  const writable = (books ?? []).filter((b) => b.enabled && !b.readOnly);
  const bookName = (id: string) => books?.find((b) => b.id === id);
  const canEdit = (bookId: string) => writable.some((b) => b.id === bookId);
  const leaveExtras = () => { setDupView(false); setDupOpen(null); setMergeIds(null); setSelected(new Set()); };
  const showBook = (id: string | null) => { leaveExtras(); setBookFilter(id); setGroup(null); onCloseNav(); };
  const showGroup = (g: GroupRef, bookId: string | null) => { leaveExtras(); setGroup(g); setBookFilter(bookId); onCloseNav(); if (g.kind === "team") openCard(null); };
  const loadDups = useCallback(() => api<DupSet[]>("/addressbook/duplicates").then(setDups).catch((e: Error) => { setDups([]); toast({ kind: "error", message: e.message }); }), [toast]);
  const showDups = () => { leaveExtras(); setGroup(null); setBookFilter(null); setDupView(true); setDups(null); openCard(null); onCloseNav(); void loadDups(); };
  const dupShown = useMemo(() => (dups ?? []).filter((d) => !skipped.has(dupKey(d))), [dups, skipped]);
  const openDup = dupShown.find((d) => dupKey(d) === dupOpen) ?? null;
  const toggle = async (b: Book) => {
    setBooks((l) => l?.map((x) => (x.id === b.id ? { ...x, enabled: !x.enabled } : x)) ?? l);
    if (bookFilter === b.id) { setBookFilter(null); setGroup(null); }
    try { await api(`/dav/collections/${b.id}`, { method: "PATCH", body: JSON.stringify({ enabled: !b.enabled }) }); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
    loadBooks(); loadCards();
  };
  const remove = async (c: { id: string; name: string }) => {
    if (!(await dialog.confirm({ title: `Delete ${c.name || "this contact"}?`, message: "The contact is deleted from the address book on the server, for every app that uses it.", confirmLabel: "Delete", danger: true }))) return;
    try {
      await api(`/addressbook/card?id=${encodeURIComponent(c.id)}`, { method: "DELETE" });
      toast({ kind: "success", message: "Contact deleted" });
      setSelectedId(null); setCard(null);
      loadCards(); loadBooks();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const newContact = () => {
    if (!writable.length) { toast({ kind: "error", message: books?.length ? "None of your address books can be written to." : "Connect an address book first." }); return; }
    // in a group: the new contact joins it
    setEditor(current && !current.apple && canEdit(current.bookId) ? { init: { categories: [current.name] } } : {}); onCloseNav();
  };

  // ---- groups ----
  /** Changes each contact (four at a time), with the progress shown; says which ones failed. */
  const runEach = async (label: string, items: Row[], change: (r: Row) => Promise<unknown>) => {
    const failed: { row: Row; error: string }[] = [], done: Row[] = [];
    setProgress({ label, done: 0, total: items.length });
    let next = 0;
    const worker = async () => {
      while (next < items.length) {
        const r = items[next++]!;
        try { await change(r); done.push(r); } catch (e: any) { failed.push({ row: r, error: e.message }); }
        setProgress((p) => p && { ...p, done: p.done + 1 });
      }
    };
    await Promise.all([worker(), worker(), worker(), worker()]);
    setProgress(null);
    if (failed.length) {
      const names = failed.slice(0, 5).map((f) => f.row.name || f.row.emails[0] || "No name").join(", ");
      toast({ kind: "error", ttl: 15000, message: `${people(failed.length)} could not be changed: ${names}${failed.length > 5 ? " and more" : ""}. ${failed[0]!.error}` });
    }
    return done;
  };
  const setCategories = (r: Row, body: { add?: string[]; remove?: string[] }) => api(`/addressbook/card/groups?id=${encodeURIComponent(r.id)}`, { method: "PATCH", body: JSON.stringify(body) });
  const setAppleGroup = (id: string, body: { add?: string[]; remove?: string[]; name?: string }) => api(`/addressbook/group?id=${encodeURIComponent(id)}`, { method: "PATCH", body: JSON.stringify(body) });
  const reload = async () => { await loadCards(); loadBooks(); if (selectedId) openCard(selectedId); if (dupView) void loadDups(); };
  const reloadLive = useRef(reload); reloadLive.current = reload;
  // a merge undone (from its toast) puts cards back
  useEffect(() => { const h = () => { void reloadLive.current(); }; window.addEventListener("brevduva:contacts-changed", h); return () => window.removeEventListener("brevduva:contacts-changed", h); }, []);

  // ---- choosing several, .vcf files ----
  /** Cmd/Ctrl-click adds or takes out one, Shift-click a range from the open contact; a plain click opens one. */
  const clickRow = (e: React.MouseEvent, r: Row) => {
    if (e.metaKey || e.ctrlKey) {
      e.preventDefault();
      setSelected((s) => { const n = new Set(s.size ? s : selectedId ? [selectedId] : []); if (n.has(r.id)) n.delete(r.id); else n.add(r.id); return n; });
      setMergeIds(null);
      return;
    }
    if (e.shiftKey && selectedId) {
      const a = shown.findIndex((x) => x.id === selectedId), b = shown.findIndex((x) => x.id === r.id);
      if (a >= 0 && b >= 0) { e.preventDefault(); setSelected(new Set(shown.slice(Math.min(a, b), Math.max(a, b) + 1).map((x) => x.id))); setMergeIds(null); return; }
    }
    setSelected(new Set()); setMergeIds(null); openCard(r.id);
  };
  const many = selected.size > 1;
  const chosenRows = useMemo(() => rows.filter((r) => selected.has(r.id)), [rows, selected]);
  /** Chosen contacts can be merged when they are 2 to 10, all in one address book that can be written. */
  const canMerge = (l: Row[]) => l.length >= 2 && l.length <= 10 && l.every((r) => r.bookId === l[0]!.bookId) && canEdit(l[0]!.bookId);
  const startImport = (bookId?: string) => { importBook.current = bookId ?? null; importInput.current?.click(); };
  const runImport = async (files: File[]) => {
    if (!files.length) return;
    if (files.reduce((n, f) => n + f.size, 0) > 30_000_000) { toast({ kind: "error", message: "That is more than 30 MB of contacts. Import the files one at a time." }); return; }
    const can = (id?: string | null) => (id && writable.some((b) => b.id === id) ? id : null);
    const bookId = can(importBook.current) ?? (writable.length === 1 ? writable[0]!.id : null)
      ?? await dialog.choose({ title: "Import into which address book?", message: "A contact whose UID is in that address book already replaces the one there.", choices: writable.map((b) => ({ value: b.id, label: `${b.name} (${b.account})` })) });
    const b = writable.find((x) => x.id === bookId);
    if (!b) return;
    setImporting(true);
    try {
      const text = (await Promise.all(files.map((f) => f.text()))).join("\r\n");
      const r = await api<{ added: number; updated: number; failedCount: number; failed: { name: string; error: string }[] }>("/addressbook/import", { method: "POST", body: JSON.stringify({ bookId: b.id, text }) });
      const done = [r.added ? `${r.added} added` : "", r.updated ? `${r.updated} updated` : ""].filter(Boolean).join(", ");
      if (r.failedCount) toast({ kind: "error", ttl: 15000, message: `${done ? `Imported into ${b.name}: ${done}. ` : ""}${people(r.failedCount)} could not be imported: ${r.failed.slice(0, 3).map((f) => f.name).join(", ")}${r.failedCount > 3 ? " and more" : ""}. ${r.failed[0]?.error ?? ""}` });
      else toast({ kind: "success", message: `Imported ${people(r.added + r.updated)} into ${b.name}${r.updated ? ` (${done})` : ""}` });
      showBook(b.id);
      await reload();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
    finally { setImporting(false); }
  };
  const bookMenu = (b: Book): MenuItem[] => [
    ...(canEdit(b.id) ? [{ label: "New group…", icon: "plus" as const, onClick: () => { void newGroup(b.id); } }, { label: "Import .vcf…", icon: "upload" as const, onClick: () => startImport(b.id) }] : []),
    { label: "Export as .vcf", icon: "download", onClick: () => exportVcf({ book: b.id }) },
  ];

  /** Address books a new group with this contact in it can be kept in: those that can be written, on the contact's server. */
  const groupHomes = (first?: Row) => writable.filter((b) => !first || b.accountId === bookName(first.bookId)?.accountId);
  /**
   * A new group: a group card in an address book that can be written (it is on the server at once, also while empty), which
   * may hold anyone in that server's address books, read-only ones too. `first`: who is in it from the start.
   */
  const newGroup = async (preset?: string, first?: Row) => {
    const homes = groupHomes(first);
    if (!homes.length) { toast({ kind: "error", message: "None of your address books on this server can be written to, so a group cannot be kept there." }); return; }
    const can = (id?: string | null) => (id && homes.some((b) => b.id === id) ? id : null);
    const bookId = can(preset) ?? can(current?.bookId) ?? can(bookFilter) ?? can(first?.bookId) ?? (homes.length === 1 ? homes[0]!.id : null)
      ?? await dialog.choose({ title: "Keep the new group in which address book?", choices: homes.map((b) => ({ value: b.id, label: `${b.name} (${b.account})` })) });
    const b = homes.find((x) => x.id === bookId);
    if (!b) return;
    const typed = await dialog.prompt({ title: "New group", label: "Name", confirmLabel: "Create group",
      message: `Kept in ${b.name} (${b.account}). It can hold anyone in ${b.account}'s address books, read-only ones too.` });
    const name = typed ? cleanName(typed) : "";
    if (!name) return;
    try {
      const r = await api<{ id: string }>("/addressbook/groups", { method: "POST", body: JSON.stringify({ bookId: b.id, name, members: first ? [first.id] : [] }) });
      await reload();
      showGroup({ kind: "apple", id: r.id }, b.id);
      toast({ kind: "success", message: first ? `Group ${name} made, with ${first.name || "the contact"} in it` : `Group ${name} made` });
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const addTo = async (r: Row, g: Group) => {
    try {
      if (g.ref.kind === "apple") await setAppleGroup(g.ref.id, { add: [r.id] }); else await setCategories(r, { add: [g.name] });
      await reload();
      toast({ kind: "success", message: `Added ${r.name || "the contact"} to ${g.name}`, action: { label: "Undo", run: () => { void removeFrom(r, g, true); } } });
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const removeFrom = async (r: Row, g: Group, quiet = false) => {
    try {
      if (g.ref.kind === "apple") await setAppleGroup(g.ref.id, { remove: [r.id] }); else await setCategories(r, { remove: [g.name] });
      await reload();
      if (!quiet) toast({ kind: "success", message: `Removed ${r.name || "the contact"} from ${g.name}`, action: { label: "Undo", run: () => { void addTo(r, g); } } });
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const renameGroup = async (g: Group) => {
    const typed = await dialog.prompt({ title: `Rename the group "${g.name}"`, label: "Name", initial: g.name, confirmLabel: "Rename",
      message: g.apple || !g.members.length ? undefined : `The new name is written to ${people(g.members.length)}.` });
    const name = typed ? cleanName(typed) : "";
    if (!name || name === g.name) return;
    if (g.ref.kind === "apple") {
      try { await setAppleGroup(g.ref.id, { name }); await reload(); toast({ kind: "success", message: `Renamed to ${name}` }); }
      catch (e: any) { toast({ kind: "error", message: e.message }); }
      return;
    }
    const to: GroupRef = { kind: "category", bookId: g.bookId, name };
    setGroup(to);
    if (!g.members.length) return;
    const done = await runEach(`Renaming ${g.name}`, g.members, (r) => setCategories(r, { remove: [g.name], add: [name] }));
    await reload();
    if (done.length) toast({ kind: "success", ttl: 10000, message: `Renamed to ${name} on ${people(done.length)}`, action: { label: "Undo", run: async () => {
      await runEach(`Renaming back to ${g.name}`, done, (r) => setCategories(r, { remove: [name], add: [g.name] }));
      setGroup(g.ref); await reload();
    } } });
  };
  const deleteGroup = async (g: Group) => {
    if (!(await dialog.confirm({ title: `Delete the group "${g.name}"?`, danger: true, confirmLabel: "Delete group",
      message: g.apple ? "The group card is deleted from the address book. The people in it stay in your contacts."
        : g.members.length ? `The group is taken off ${people(g.members.length)}. The contacts themselves stay.` : "No one is in it yet." }))) return;
    setGroup(null); setBookFilter(g.bookId);
    if (g.ref.kind === "apple") {
      try { await api(`/addressbook/card?id=${encodeURIComponent(g.ref.id)}`, { method: "DELETE" }); await reload(); toast({ kind: "success", message: `Group ${g.name} deleted` }); }
      catch (e: any) { toast({ kind: "error", message: e.message }); }
      return;
    }
    if (!g.members.length) return;
    const done = await runEach(`Deleting ${g.name}`, g.members, (r) => setCategories(r, { remove: [g.name] }));
    await reload();
    if (done.length) toast({ kind: "success", ttl: 10000, message: `Group ${g.name} deleted from ${people(done.length)}`, action: { label: "Undo", run: async () => {
      await runEach(`Putting back ${g.name}`, done, (r) => setCategories(r, { add: [g.name] }));
      setGroup(g.ref); await reload();
    } } });
  };
  /** Opens the composer to everyone with an address (the preferred one); the composer says how many have none. */
  const writeToAll = (list: { name: string; email: string }[]) => {
    const withMail = list.filter((p) => p.email);
    if (!withMail.length) { toast({ kind: "error", message: "No one in this group has an email address." }); return; }
    const skipped = list.length - withMail.length;
    // Name <address>, as the suggestions add them (a quoted name does not survive in a list of several)
    onCompose(withMail.map((p) => (p.name ? `${p.name.replace(/[<>,;"]/g, "").trim()} <${p.email}>` : p.email)).join(", "),
      skipped ? `${skipped === 1 ? "1 member has" : `${skipped} members have`} no email address and ${skipped === 1 ? "was" : "were"} left out.` : undefined);
  };
  const writeToGroup = (g: Group) => writeToAll(g.members.map((r) => ({ name: r.name, email: r.emails[0] ?? "" })));
  const groupMenu = (g: Group): MenuItem[] => [
    { label: "Write to group", icon: "mail", onClick: () => writeToGroup(g), disabled: !g.members.some((r) => r.emails[0]) },
    ...(canEdit(g.bookId) ? [{ divider: true, label: "" }, { label: "Rename…", icon: "edit" as const, onClick: () => renameGroup(g) }, { label: "Delete group…", icon: "trash" as const, danger: true, onClick: () => deleteGroup(g) }] : []),
  ];
  const accounts = [...new Set((books ?? []).map((b) => b.account))];

  // keyboard: up and down move through the list while it has the focus
  const list = useRef<HTMLDivElement>(null);
  /** Up or down from the open contact (several chosen: that choice is let go of first, contactKeys.ts). */
  const step = (d: 1 | -1, clearChosen: boolean) => {
    if (clearChosen) setSelected(new Set());
    const i = shown.findIndex((r) => r.id === selectedId);
    const next = shown[Math.max(0, Math.min(shown.length - 1, i + d))];
    if (next) { openCard(next.id); list.current?.querySelector<HTMLElement>(`[data-id="${CSS.escape(next.id)}"]`)?.focus(); }
  };
  const keyState = () => ({ many, dupView, merging: !!mergeIds });
  const onListKey = (e: React.KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const k = contactKey(e.key, keyState());
    if (k) step(k.act === "down" ? 1 : -1, k.clearChosen);
  };

  /** "Name" <address>, as the To field takes it. */
  const writeTo = (name: string, email: string) => onCompose(name ? `"${name.replace(/"/g, "")}" <${email}>` : email);
  const readOnly = (r: Row) => !!bookName(r.bookId)?.readOnly;
  const edit = async (id: string) => {
    try { const c = card?.id === id ? card : await api<Card>(`/addressbook/card?id=${encodeURIComponent(id)}`); if (!c.readOnly) setEditor({ card: c }); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const ctx = useContextMenu();
  /** Whether this contact can be put in or taken out of the group: a group card names anyone on its server; CATEGORIES are on the card. */
  const canChange = (g: Group, r: Row) => canEdit(g.bookId) && (g.apple ? bookName(g.bookId)?.accountId === bookName(r.bookId)?.accountId : g.bookId === r.bookId && !readOnly(r));
  const groupItems = (r: Row, after: boolean): MenuItem[] => {
    const options = allGroups.filter((g) => canChange(g, r) && !g.members.some((m) => m.id === r.id)).sort((x, y) => collator.compare(x.name, y.name));
    const inIt = current && current.members.some((m) => m.id === r.id) && canChange(current, r) ? current : null;
    if (!options.length && !groupHomes(r).length && !inIt) return [];
    return [
      ...(after ? [{ divider: true, label: "" }] : []),
      { label: "Add to group", icon: "tag" as const, filterable: true, children: [
        ...options.map((g) => ({ label: g.name, detail: books && books.filter((b) => b.enabled).length > 1 ? bookName(g.bookId)?.name : undefined, icon: (g.apple ? "users" : "tag") as "users" | "tag", onClick: () => addTo(r, g) })),
        ...(groupHomes(r).length ? [{ label: "New group…", icon: "plus" as const, onClick: () => { void newGroup(undefined, r); } }] : []),
      ] },
      ...(inIt ? [{ label: `Remove from ${inIt.name}`, icon: "x" as const, onClick: () => removeFrom(r, inIt) }] : []),
    ];
  };
  const rowMenu = (r: Row): MenuItem[] => {
    const who = r.name || r.emails[0] || "this contact";
    const email = r.emails[0];
    return [
      ...(email ? [
        { label: `Write to ${who}`, icon: "mail" as const, hint: hintFor("conWrite"), onClick: () => writeTo(r.name, email) },
        { label: `Find messages from ${who}`, icon: "search" as const, onClick: () => window.dispatchEvent(new CustomEvent("brevduva:search", { detail: `from:${email}` })) },
        { label: "Copy email address", icon: "copy" as const, onClick: () => { navigator.clipboard.writeText(email); toast({ message: `Copied ${email}` }); } },
      ] : []),
      ...groupItems(r, !!email),
      { divider: true, label: "" },
      ...(many && selected.has(r.id)
        ? [{ label: `Export ${people(selected.size)} as .vcf`, icon: "download" as const, onClick: () => exportVcf({ ids: [...selected] }) },
          ...(canMerge(chosenRows) ? [{ label: `Merge ${people(selected.size)}…`, icon: "users" as const, onClick: () => setMergeIds([...selected]) }] : [])]
        : [{ label: "Export as .vcf", icon: "download" as const, onClick: () => exportVcf({ ids: [r.id] }) }]),
      ...(!readOnly(r) ? [
        { divider: true, label: "" },
        { label: "Edit", icon: "edit" as const, hint: hintFor("conEdit"), onClick: () => edit(r.id) },
        { label: "Delete…", icon: "trash" as const, danger: true, onClick: () => remove(r) },
      ] : []),
    ];
  };
  // keys: / to search, c for a new contact, e to edit, Enter to write, and up/down from anywhere outside a field
  const search = useRef<HTMLInputElement>(null);
  const keyLive = useRef<(e: KeyboardEvent) => void>(() => {});
  keyLive.current = (e) => {
    const el = e.target as HTMLElement | null;
    if (e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
    if (isTyping(el)) return;
    if (editor || inFloat(e.target) || document.querySelector(".modal-backdrop, .ctx, .menu-pop")) return;
    const focusedRow = el?.closest<HTMLElement>(".con-row");
    // Enter on the open contact writes to it; on another row it just opens that one (the button's own click)
    const onRow = !el || el === document.body || (focusedRow ? focusedRow.dataset.id === selectedId : !!el.closest(".con-rows"));
    const row = shown.find((r) => r.id === selectedId);
    const k = contactKey(e.key, keyState());
    if (!k) return;
    if (k.act === "search") search.current?.focus();
    else if (k.act === "new") newContact();
    else if (k.act === "edit" && row && !readOnly(row)) edit(row.id);
    else if (k.act === "write" && onRow && row?.emails[0]) writeTo(row.name, row.emails[0]);
    else if ((k.act === "down" || k.act === "up") && (!el || el === document.body)) step(k.act === "down" ? 1 : -1, k.clearChosen);
    else return;
    e.preventDefault();
  };
  useEffect(() => { const h = (e: KeyboardEvent) => keyLive.current(e); window.addEventListener("keydown", h); return () => window.removeEventListener("keydown", h); }, []);

  return (
    <>
      <nav className="nav con-nav" aria-label="Address books">
        <button className="btn primary new" title={books && !writable.length ? (books.length ? "None of your address books can be written to" : "Connect an address book first") : withHint("New contact", hintFor("conNew"))} disabled={!writable.length} onClick={newContact}><Icon name="plus" size={16} /> New contact</button>
        <div className="nav-scroll">
          <button className={`nav-item${bookFilter === null && !group && !dupView ? " active" : ""}`} onClick={() => showBook(null)}>
            <Icon name="users" size={16} /><span className="nav-name">All contacts</span><span className="nav-count">{rows.length.toLocaleString()}</span>
          </button>
          {writable.length > 0 && (
            <button className={`nav-item${dupView ? " active" : ""}`} aria-current={dupView || undefined} onClick={showDups} title="Contacts that are likely the same person, to merge">
              <Icon name="copy" size={16} /><span className="nav-name">Duplicates</span>{dupView && dups && <span className="nav-count">{dupShown.length.toLocaleString()}</span>}
            </button>
          )}
          {accounts.map((acc) => (
            <div key={acc} className="cal-group">
              <div className="nav-heading">{acc}</div>
              {(books ?? []).filter((b) => b.account === acc).map((b) => (
                <div key={b.id}>
                  <div className={`nav-row con-book${bookFilter === b.id && !group && !dupView ? " active" : ""}`}>
                    <label className="con-check" title={b.enabled ? "Shown: click to hide this address book" : "Hidden: click to show this address book"}>
                      <input type="checkbox" checked={b.enabled} onChange={() => toggle(b)} aria-label={`Show ${b.name}`} />
                    </label>
                    <button className={`nav-item${bookFilter === b.id && !group && !dupView ? " active" : ""}`} disabled={!b.enabled} onClick={() => showBook(b.id)} title={b.readOnly ? `${b.name} (read-only)` : b.name}
                      onContextMenu={(e) => ctx(e, bookMenu(b))}>
                      <span className="nav-name">{b.name}</span>
                      {b.readOnly && <Icon name="lock" size={12} />}
                      {b.enabled && <span className="nav-count">{(b.count - appleGroups.filter((g) => g.bookId === b.id).length).toLocaleString()}</span>}
                    </button>
                  </div>
                  {b.enabled && (groupsByBook.get(b.id) ?? []).length > 0 && (
                    <div className="con-groups" role="group" aria-label={`Groups in ${b.name}`}>
                      {groupsByBook.get(b.id)!.map((g) => (
                        <button key={g.key} className={`nav-item con-group${current?.key === g.key ? " active" : ""}`} aria-current={current?.key === g.key || undefined}
                          onClick={() => showGroup(g.ref, g.bookId)} onContextMenu={(e) => ctx(e, groupMenu(g))}
                          title={g.apple ? `${g.name}: a group card` : g.name}>
                          <Icon name={g.apple ? "users" : "tag"} size={14} /><span className="nav-name">{g.name}</span><span className="nav-count">{g.members.length.toLocaleString()}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              ))}
            </div>
          ))}
          {teams.length > 0 && (
            <div className="cal-group">
              <div className="nav-heading">Teams</div>
              {teams.map((t) => (
                <button key={t.id} className={`nav-item${team?.id === t.id ? " active" : ""}`} aria-current={team?.id === t.id || undefined} onClick={() => showGroup({ kind: "team", id: t.id }, null)} title={`${t.name}: a Nextcloud team (read-only here)`}>
                  <Icon name="users" size={16} /><span className="nav-name">{t.name}</span><span className="nav-count">{t.members.length.toLocaleString()}</span>
                </button>
              ))}
            </div>
          )}
        </div>
        <div className="nav-footer">
          {writable.length > 0 && <button className="nav-item" onClick={() => { void newGroup(); }}><Icon name="plus" size={16} /><span className="nav-name">New group…</span></button>}
          {writable.length > 0 && <button className="nav-item" disabled={importing} onClick={() => startImport()} title="Contacts from a .vcf file (one or many), into an address book"><Icon name="upload" size={16} /><span className="nav-name">Import .vcf…</span></button>}
          <input ref={importInput} type="file" accept=".vcf,.vcard,text/vcard,text/x-vcard" multiple hidden tabIndex={-1} onChange={(e) => { const fs = Array.from(e.target.files ?? []); e.target.value = ""; void runImport(fs); }} />
          <button className="nav-item" onClick={onManage}><Icon name="calendar" size={16} /><span className="nav-name">Calendars and contacts</span></button>
        </div>
      </nav>
      <main className="con-main" aria-label="Contacts">
        {books && books.length === 0 ? (
          <div className="cal-empty">
            <EmptyState icon="users" title="Connect an address book" text="Your Nextcloud's contacts, or any CardDAV server's (Fastmail, iCloud, mailbox.org and others), to see and edit here."
              action={<button className="btn primary" onClick={onManage}><Icon name="plus" size={15} /> Connect an address book</button>} />
          </div>
        ) : (
          <div className="con-split">
            <section className="con-list" aria-label="Contact list">
              {errors.length > 0 && <div className="note warning con-note" title={errors.map((e) => `${e.account}: ${e.error}`).join("\n")}>{errors.length === 1 ? `${errors[0]!.account} could not be reached: showing the contacts from the last time.` : "Some address books could not be reached: showing their contacts from the last time."}</div>}
              {dupView && (
                <div className="con-group-head">
                  <div className="con-group-title"><Icon name="copy" size={16} /><h2>Duplicates</h2></div>
                  <div className="hint con-group-sub">Contacts in one address book with the same email address, or the same name and a phone number in common.</div>
                </div>
              )}
              {(current || team) && !dupView && (
                <div className="con-group-head">
                  <div className="con-group-title">
                    <Icon name={current && !current.apple ? "tag" : "users"} size={16} />
                    <h2>{current?.name ?? team!.name}</h2>
                    {current && canEdit(current.bookId) && <span className="con-group-tools">
                      <IconButton icon="edit" label="Rename group…" onClick={() => renameGroup(current)} />
                      <IconButton icon="trash" label="Delete group…" danger onClick={() => deleteGroup(current)} />
                    </span>}
                  </div>
                  <div className="hint con-group-sub">
                    {team ? `${team.members.length === 1 ? "1 member" : `${team.members.length} members`} · a Nextcloud team, managed in Nextcloud`
                      : `${people(current!.members.length)}${current!.missing ? ` · ${current!.missing} not found` : ""} · ${current!.apple ? "group card in " : ""}${bookName(current!.bookId)?.name ?? ""}${canEdit(current!.bookId) ? "" : " (read-only)"}`}
                  </div>
                  <div className="con-group-actions">
                    <button className="btn sm" disabled={team ? !team.members.some((m) => m.email) : !current!.members.some((r) => r.emails[0])}
                      onClick={() => (team ? writeToAll(team.members) : writeToGroup(current!))}><Icon name="mail" size={14} /> Write to {team ? "team" : "group"}</button>
                  </div>
                </div>
              )}
              {progress && <div className="con-progress" role="status"><span>{progress.label}: {progress.done} of {progress.total}</span><progress value={progress.done} max={progress.total} /></div>}
              {importing && <div className="con-progress" role="status"><span>Importing contacts…</span><progress /></div>}
              {dupView ? (
                <div className="con-rows">
                  <DuplicateList sets={dups && dupShown} active={dupOpen} bookName={(id) => bookName(id)?.name} onOpen={(d) => setDupOpen(dupKey(d))} />
                </div>
              ) : team ? (
                <ul className="con-rows con-team" aria-label={`Members of ${team.name}`}>
                  {teamShown.map((m) => (
                    <li key={`${m.kind}\n${m.email}\n${m.name}`} className="con-row con-team-row">
                      <span className="avatar sm" style={{ background: avatarColor(m.email || m.name) }} aria-hidden>{initials(m.name || m.email || "?")}</span>
                      <span className="con-row-text"><span className="con-row-name">{m.name}</span>
                        <span className="con-row-sub">{m.email || (m.kind === "group" ? "A Nextcloud group" : m.kind === "team" ? "A team" : "No email address")}</span></span>
                    </li>
                  ))}
                  {!teamShown.length && <EmptyState small icon="users" title={team.members.length ? "No members match" : "No members"} />}
                </ul>
              ) : (
              <div className="con-rows" ref={list} role="listbox" aria-label="Contacts" tabIndex={-1} onKeyDown={onListKey}>
                {letters.map((g) => (
                  <div key={g.key} role="group" aria-label={g.letter}>
                    <div className="con-letter" aria-hidden="true">{g.letter}</div>
                    {g.rows.map((r) => (
                      <button key={r.id} data-id={r.id} role="option" aria-selected={many ? selected.has(r.id) : r.id === selectedId} className={`con-row${(many ? selected.has(r.id) : r.id === selectedId) ? " active" : ""}`} onClick={(e) => clickRow(e, r)} onContextMenu={(e) => ctx(e, rowMenu(r))}>
                        <RowAvatar r={r} />
                        <span className="con-row-text"><span className="con-row-name">{r.name || r.emails[0] || r.phones[0] || "No name"}{r.emails.some((e) => isVip(vips, e)) && <> <Icon name="star" size={11} filled className="star-on" title="VIP" /></>}</span>
                          <span className="con-row-sub">{r.org || (r.name ? r.emails[0] : "") || r.phones[0] || ""}</span></span>
                      </button>
                    ))}
                  </div>
                ))}
                {!shown.length && (loading && !rows.length ? <div className="con-loading" aria-label="Loading contacts">{[0, 1, 2, 3].map((i) => <div key={i} className="skeleton" />)}</div>
                  : current && !q ? <EmptyState small icon="tag" title="No one in this group yet" text={canEdit(current.bookId) ? `Add people with Add to group in a contact's right-click menu${current.apple ? `, from any of ${bookName(current.bookId)?.account ?? "its server"}'s address books` : ", or in the contact's editor"}.` : undefined} />
                  : <EmptyState small icon={q ? "search" : "users"} title={q ? "Nobody matches" : "No contacts here yet"} />)}
              </div>
              )}
            </section>
            <section className="con-detail" aria-label="Contact">
              {dupView ? (openDup ? (
                <MergePanel ids={openDup.cards.map((c) => c.id)} title={`${openDup.cards[0]!.name || "These contacts"}: ${openDup.cards.length} cards`}
                  onBack={() => setDupOpen(null)} onSkip={() => { setSkipped((s) => new Set(s).add(dupKey(openDup))); setDupOpen(null); }}
                  onMerged={() => { setDupOpen(null); void reload(); }} />
              ) : <div className="con-placeholder">{dups && dupShown.length > 0 && <EmptyState icon="copy" title="Choose a set of duplicates" text={`${dupShown.length === 1 ? "1 set" : `${dupShown.length} sets`} of contacts that are likely the same person. Merging keeps everything they hold.`} />}</div>)
              : mergeIds ? (
                <MergePanel ids={mergeIds} title={`Merge ${people(mergeIds.length)}`} onBack={() => setMergeIds(null)}
                  onMerged={(id) => { setMergeIds(null); setSelected(new Set()); void reload().then(() => openCard(id)); }} />
              ) : many ? (
                <div className="con-card">
                  <h1 className="con-name">{people(selected.size)} chosen</h1>
                  <div className="hint">Cmd-click (Ctrl-click on Windows and Linux) adds or takes out a contact; Shift-click chooses all from the open one.</div>
                  <div className="con-actions">
                    <button className="btn primary" onClick={() => exportVcf({ ids: [...selected] })}><Icon name="download" size={15} /> Export as .vcf</button>
                    {canMerge(chosenRows) && <button className="btn" onClick={() => setMergeIds([...selected])}><Icon name="users" size={15} /> Merge…</button>}
                    <button className="btn ghost" onClick={() => setSelected(new Set())}>Clear</button>
                  </div>
                  {!canMerge(chosenRows) && chosenRows.length >= 2 && <div className="hint">To merge, choose 2 to 10 contacts of one address book that can be written.</div>}
                </div>
              ) : card && card.id === selectedId ? (
                <Detail card={card} book={bookName(card.bookId)} onBack={() => openCard(null)} onCompose={onCompose} onEdit={() => setEditor({ card })} onDelete={() => remove(card)} onExport={() => exportVcf({ ids: [card.id] })}
                  groups={allGroups.filter((g) => g.members.some((m) => m.id === card.id))} onGroup={(g) => showGroup(g.ref, g.bookId)} />
              ) : <div className="con-placeholder">{selectedId ? <div className="con-detail-loading"><Skeleton label="Loading the contact" /></div>
                : team ? <EmptyState icon="users" title={team.name} text={team.description || "Teams are made and changed in Nextcloud."} />
                : shown.length ? <EmptyState icon="user" title="Choose a contact" /> : null}</div>}
            </section>
          </div>
        )}
      </main>
      {tools && createPortal(
        <>
          <div className="search view-search">
            <Icon name="search" size={16} className="search-icon" />
            <input ref={search} type="search" value={q} spellCheck={false} onChange={(e) => setQ(e.target.value)} placeholder={current ? `Search ${current.name}` : bookFilter ? `Search ${bookName(bookFilter)?.name ?? "contacts"}` : "Search contacts"} aria-label="Search contacts"
              onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); setQ(""); e.currentTarget.blur(); } }} />
            {q && <button className="search-clear" aria-label="Clear search" onMouseDown={(e) => e.preventDefault()} onClick={() => setQ("")}><Icon name="x" size={14} /></button>}
          </div>
          <IconButton icon="refresh" label="Refresh" className={loading ? "spin" : ""} disabled={loading} onClick={() => loadCards(true)} />
        </>, tools)}
      {editor && (
        <ContactEditor card={editor.card} init={editor.init} books={writable} defaultBook={bookFilter && writable.some((b) => b.id === bookFilter) ? bookFilter : undefined}
          groupNames={(bookId) => [...new Set((groupsByBook.get(bookId) ?? []).filter((g) => !g.apple).map((g) => g.name))]}
          onClose={() => setEditor(null)}
          onSaved={(id) => { setEditor(null); loadCards(); loadBooks(); openCard(id); }} />
      )}
    </>
  );
}

function Detail({ card, book, onBack, onCompose, onEdit, onDelete, onExport, groups, onGroup }: { card: Card; book?: Book; onBack: () => void; onCompose: (to: string) => void; onEdit: () => void; onDelete: () => void; onExport: () => void; groups: Group[]; onGroup: (g: Group) => void }) {
  const sub = [card.title, card.org].filter(Boolean).join(", ");
  return (
    <div className="con-card">
      <IconButton icon="left" label="Back to the list" className="con-back" onClick={onBack} />
      <header className="con-head">
        {card.photo ? <img className="con-photo" src={card.photo} alt="" /> : <span className="avatar con-photo" style={{ background: avatarColor(card.emails[0]?.value || card.name) }} aria-hidden>{initials(card.name || "?")}</span>}
        <div className="con-head-text">
          <h1 className="con-name">{card.name || "No name"}</h1>
          {card.nickname && <div className="hint">“{card.nickname}”</div>}
          {sub && <div className="con-sub">{sub}</div>}
          {book && <div className="hint con-book-name">{book.name}{book.readOnly ? " (read-only)" : ""}</div>}
        </div>
      </header>
      <div className="con-actions">
        {card.emails[0] && <button className="btn primary con-write" title={withHint("Write to them", hintFor("conWrite"))} onClick={() => onCompose(card.name ? `"${card.name.replace(/"/g, "")}" <${card.emails[0]!.value}>` : card.emails[0]!.value)}><Icon name="mail" size={15} /> <span>Write to {card.name || card.emails[0].value}</span></button>}
        <VipStar card={card} />
        {!card.readOnly && <button className="btn" title={withHint("Edit", hintFor("conEdit"))} onClick={onEdit}><Icon name="edit" size={15} /> Edit</button>}
        <button className="btn" title="Download this contact as a .vcf file" onClick={onExport}><Icon name="download" size={15} /> Export</button>
        {!card.readOnly && <button className="btn danger" onClick={onDelete}><Icon name="trash" size={15} /> Delete…</button>}
      </div>
      <dl className="con-fields">
        {card.emails.map((e, i) => <Field key={`e${i}`} icon="mail" label={typeText(e.type) || "Email"}><a href={`mailto:${e.value}`} onClick={(x) => { x.preventDefault(); onCompose(card.name ? `"${card.name.replace(/"/g, "")}" <${e.value}>` : e.value); }}>{e.value}</a></Field>)}
        {card.phones.map((p, i) => <Field key={`p${i}`} icon="phone" label={typeText(p.type) || "Phone"}><a href={`tel:${p.value.replace(/[^\d+*#,;]/g, "")}`}>{p.value}</a></Field>)}
        {card.addresses.map((a, i) => <Field key={`a${i}`} icon="mapPin" label={typeText(a.type) || "Address"}><span className="con-pre">{[a.street, [a.postcode, a.city].filter(Boolean).join(" "), a.region, a.country].filter(Boolean).join("\n")}</span></Field>)}
        {card.urls.map((u, i) => { const href = safeUrl(u.value); return <Field key={`u${i}`} icon="link" label={typeText(u.type) || "Website"}>{href ? <a href={href} target="_blank" rel="noopener noreferrer">{u.value}</a> : u.value}</Field>; })}
        {card.birthday && <Field icon="calendar" label="Birthday">{birthdayText(card.birthday)}</Field>}
        {card.note && <Field icon="file" label="Notes"><span className="con-pre">{card.note}</span></Field>}
        {groups.length > 0 && <Field icon="tag" label="Groups"><span className="con-chips">{groups.map((g) => <button key={g.key} type="button" className="con-chip" title={`Show ${g.name}`} onClick={() => onGroup(g)}>{g.name}</button>)}</span></Field>}
      </dl>
    </div>
  );
}
/**
 * The star that makes a contact a VIP: each of their addresses, kept by the app (not in the address book), so their mail
 * is in VIPs and can get through quiet hours (vips.tsx).
 */
function VipStar({ card }: { card: Card }) {
  const vips = useVips();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const addresses = card.emails.map((e) => e.value.trim()).filter(Boolean);
  if (!addresses.length) return null;
  const on = addresses.some((a) => isVip(vips, a));
  const who = card.name || addresses[0]!;
  const toggle = async () => {
    setBusy(true);
    try {
      if (on) { await removeVips(addresses); toast({ message: `${who} is no longer a VIP` }); }
      else { await addVips(addresses, card.name); toast({ kind: "success", message: `${who} is a VIP: their mail is in VIPs` }); }
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
    finally { setBusy(false); }
  };
  return (
    <button className="btn" aria-pressed={on} disabled={busy} onClick={toggle}
      title={on ? "Their mail is in VIPs. Click to remove them from your VIPs." : "Put their mail in VIPs, and let it through quiet hours if you choose"}>
      <Icon name="star" size={15} filled={on} className={on ? "star-on" : undefined} /> {on ? "VIP" : "Add to VIPs"}
    </button>
  );
}

function Field({ icon, label, children }: { icon: string; label: string; children: React.ReactNode }) {
  return <div className="con-field"><Icon name={icon} size={15} /><dt>{label}</dt><dd>{children}</dd></div>;
}

const emptyAddress = (): Address => ({ type: "", street: "", city: "", region: "", postcode: "", country: "" });
function fieldsOf(c?: Card, init?: Partial<Fields>): Fields {
  const f: Fields = { name: "", given: "", family: "", nickname: "", org: "", title: "", emails: [], phones: [], addresses: [], urls: [], birthday: "", note: "", categories: [], ...(c ?? {}), ...init };
  // a card with only a shown name (no first and last name): start from that name
  if (c && !f.given && !f.family && f.name && f.name !== f.org && !f.name.includes("@")) {
    const parts = f.name.split(/\s+/);
    f.given = parts.length > 1 ? parts.slice(0, -1).join(" ") : f.name; f.family = parts.length > 1 ? parts.at(-1)! : "";
  }
  return { ...f, emails: f.emails.length ? f.emails : [{ type: "", value: "" }], phones: f.phones.length ? f.phones : [{ type: "", value: "" }] };
}

export function ContactEditor({ card, init, books, defaultBook, onClose, onSaved, groupNames }: { card?: Card; init?: Partial<Fields>; books: Book[]; defaultBook?: string; onClose: () => void; onSaved: (id: string) => void; groupNames?: (bookId: string) => string[] }) {
  const toast = useToast();
  const dialog = useDialog();
  const [f, setF] = useState<Fields>(() => fieldsOf(card, init));
  const [start] = useState(() => JSON.stringify(f));
  const [bookId, setBookId] = useState(defaultBook ?? books.find((b) => b.nextcloud)?.id ?? books[0]?.id ?? "");
  const [busy, setBusy] = useState(false), [err, setErr] = useState("");
  /** A new photo (a data: URL), null to take it off; undefined: as it is. */
  const [photo, setPhoto] = useState<string | null | undefined>(undefined);
  const [cropFile, setCropFile] = useState<File | null>(null);
  const pickPhoto = useRef<HTMLInputElement>(null);
  const shownPhoto = photo === undefined ? card?.photo ?? null : photo;
  const set = (p: Partial<Fields>) => setF((x) => ({ ...x, ...p }));
  const first = useRef<HTMLInputElement>(null);
  useEffect(() => { first.current?.focus(); }, []);
  // Esc, the backdrop and Close ask first when something was changed, like the composer does
  const changed = JSON.stringify(f) !== start || photo !== undefined;
  const asking = useRef(false);
  const close = async () => {
    if (!changed) { onClose(); return; }
    if (asking.current) return;
    asking.current = true;
    const c = await dialog.choose({ title: card ? "Save your changes to this contact?" : "Save this contact?", message: card ? "If you discard them, the contact stays as it was." : "If you discard it, nothing is added.",
      choices: [{ value: "save", label: "Save" }, { value: "discard", label: card ? "Discard changes" : "Discard" }] }).finally(() => { asking.current = false; });
    if (c === "save") save();
    else if (c === "discard") onClose();
  };
  const closeLive = useRef(close); closeLive.current = close;
  useEffect(() => { const h = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented) { e.preventDefault(); closeLive.current(); } }; window.addEventListener("keydown", h); return () => window.removeEventListener("keydown", h); }, []);

  const save = async () => {
    setErr("");
    const joined = [f.given.trim(), f.family.trim()].filter(Boolean).join(" ");
    // the shown name follows the first and last name, unless the card had its own that they did not make
    const keepOwn = card && card.name && card.name !== [card.given, card.family].filter(Boolean).join(" ") && f.given === fieldsOf(card).given && f.family === fieldsOf(card).family;
    const body = { ...f, name: keepOwn ? card!.name : joined || f.org.trim(), emails: f.emails.filter((e) => e.value.trim()), phones: f.phones.filter((p) => p.value.trim()), urls: f.urls.filter((u) => u.value.trim()),
      ...(photo !== undefined ? { photo } : {}) };
    if (!body.name && !body.emails.length && !body.phones.length) { setErr("Give the contact a name, an email address or a phone number."); return; }
    setBusy(true);
    try {
      const r = card
        ? await api<{ id: string }>(`/addressbook/card?id=${encodeURIComponent(card.id)}`, { method: "PUT", body: JSON.stringify({ ...body, etag: card.etag }) })
        : await api<{ id: string }>("/addressbook/cards", { method: "POST", body: JSON.stringify({ ...body, bookId }) });
      toast({ kind: "success", message: card ? "Contact saved" : "Contact added" });
      onSaved(r.id);
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };

  const list = <K extends "emails" | "phones" | "urls">(key: K, label: string, one: string, types: string[], input: string, placeholder: string) => (
    <fieldset className="con-list-field">
      <legend className="field-label">{label}</legend>
      {f[key].map((x, i) => (
        <div key={i} className="con-typed">
          <select aria-label={`${label} ${i + 1} type`} value={types.includes(x.type) ? x.type : x.type ? "custom" : ""} onChange={(e) => set({ [key]: f[key].map((y, j) => (j === i ? { ...y, type: e.target.value === "custom" ? y.type : e.target.value } : y)) } as any)}>
            {types.map((t) => <option key={t} value={t}>{t ? typeText(t) : "—"}</option>)}
            {x.type && !types.includes(x.type) && <option value="custom">{typeText(x.type)}</option>}
          </select>
          <input type={input} aria-label={`${label} ${i + 1}`} value={x.value} placeholder={placeholder} onChange={(e) => set({ [key]: f[key].map((y, j) => (j === i ? { ...y, value: e.target.value } : y)) } as any)} />
          <IconButton icon="x" label={`Remove ${one} ${i + 1}`} onClick={() => set({ [key]: f[key].filter((_, j) => j !== i) } as any)} />
        </div>
      ))}
      <button type="button" className="btn sm ghost con-add" onClick={() => set({ [key]: [...f[key], { type: "", value: "" }] } as any)}><Icon name="plus" size={13} /> Add {one}</button>
    </fieldset>
  );

  return (
    <FloatWindow kind="contact" as="form" width="min(620px, 100%)" onBackdrop={close} className="modal con-editor" label={card ? "Edit contact" : "New contact"} onSubmit={(e) => { e.preventDefault(); save(); }}>
        <div className="modal-head"><b>{card ? "Edit contact" : "New contact"}</b><span style={{ flex: 1 }} /><IconButton icon="x" label="Close" hint="Esc" onClick={close} /></div>
        <div className="modal-body con-form">
          <div className="con-photo-edit">
            {shownPhoto ? <img className="con-photo" src={shownPhoto} alt="The contact's photo" />
              : <span className="avatar con-photo" style={{ background: avatarColor(f.emails[0]?.value || `${f.given} ${f.family}`.trim() || "?") }} aria-hidden>{initials([f.given, f.family].filter(Boolean).join(" ") || f.org || "?")}</span>}
            <div className="con-photo-buttons">
              <button type="button" className="btn sm" onClick={() => pickPhoto.current?.click()}><Icon name="image" size={14} /> {shownPhoto ? "Change photo…" : "Add photo…"}</button>
              {shownPhoto && <button type="button" className="btn sm ghost" onClick={() => setPhoto(null)}>Remove photo</button>}
            </div>
            <input ref={pickPhoto} type="file" accept="image/png,image/jpeg,image/gif,image/webp" hidden tabIndex={-1} onChange={(e) => { const file = e.target.files?.[0]; e.target.value = ""; if (file) setCropFile(file); }} />
          </div>
          {cropFile && <PhotoCrop file={cropFile} onCancel={() => setCropFile(null)} onDone={(p) => { setPhoto(p); setCropFile(null); }} />}
          <div className="form-grid g2">
            <label className="field"><span className="field-label">First name</span><input ref={first} value={f.given} onChange={(e) => set({ given: e.target.value })} autoComplete="off" /></label>
            <label className="field"><span className="field-label">Last name</span><input value={f.family} onChange={(e) => set({ family: e.target.value })} autoComplete="off" /></label>
            <label className="field"><span className="field-label">Company</span><input value={f.org} onChange={(e) => set({ org: e.target.value })} autoComplete="off" /></label>
            <label className="field"><span className="field-label">Job title</span><input value={f.title} onChange={(e) => set({ title: e.target.value })} autoComplete="off" /></label>
          </div>
          {list("emails", "Emails", "email", EMAIL_TYPES, "email", "name@example.com")}
          {list("phones", "Phones", "phone", PHONE_TYPES, "tel", "+46 70 123 45 67")}
          <fieldset className="con-list-field">
            <legend className="field-label">Addresses</legend>
            {f.addresses.map((a, i) => {
              const upd = (p: Partial<Address>) => set({ addresses: f.addresses.map((y, j) => (j === i ? { ...y, ...p } : y)) });
              return (
                <div key={i} className="con-address">
                  <div className="con-typed">
                    <select aria-label={`Address ${i + 1} type`} value={PLACE_TYPES.includes(a.type) ? a.type : ""} onChange={(e) => upd({ type: e.target.value })}>{PLACE_TYPES.map((t) => <option key={t} value={t}>{t ? typeText(t) : "—"}</option>)}</select>
                    <textarea rows={2} aria-label={`Address ${i + 1} street`} placeholder="Street" value={a.street} onChange={(e) => upd({ street: e.target.value })} />
                    <IconButton icon="x" label={`Remove address ${i + 1}`} onClick={() => set({ addresses: f.addresses.filter((_, j) => j !== i) })} />
                  </div>
                  <div className="form-grid con-address-grid">
                    <input aria-label={`Address ${i + 1} postal code`} placeholder="Postal code" value={a.postcode} onChange={(e) => upd({ postcode: e.target.value })} />
                    <input aria-label={`Address ${i + 1} city`} placeholder="City" value={a.city} onChange={(e) => upd({ city: e.target.value })} />
                    <input aria-label={`Address ${i + 1} region`} placeholder="Region" value={a.region} onChange={(e) => upd({ region: e.target.value })} />
                    <input aria-label={`Address ${i + 1} country`} placeholder="Country" value={a.country} onChange={(e) => upd({ country: e.target.value })} />
                  </div>
                </div>
              );
            })}
            <button type="button" className="btn sm ghost con-add" onClick={() => set({ addresses: [...f.addresses, emptyAddress()] })}><Icon name="plus" size={13} /> Add address</button>
          </fieldset>
          {list("urls", "Websites", "website", PLACE_TYPES, "text", "https://example.com")}
          <div className="form-grid g2">
            <label className="field"><span className="field-label">Birthday</span>
              {/^--/.test(f.birthday) ? <span className="con-dt"><input value={birthdayText(f.birthday)} readOnly aria-label="Birthday (no year)" /><IconButton icon="x" label="Remove birthday" onClick={() => set({ birthday: "" })} /></span>
                : <input type="date" value={f.birthday} onChange={(e) => set({ birthday: e.target.value })} />}
            </label>
            <label className="field"><span className="field-label">Nickname</span><input value={f.nickname} onChange={(e) => set({ nickname: e.target.value })} autoComplete="off" /></label>
          </div>
          <label className="field"><span className="field-label">Notes</span><textarea rows={3} value={f.note} onChange={(e) => set({ note: e.target.value })} /></label>
          <GroupsField value={f.categories ?? []} onChange={(categories) => set({ categories })} suggestions={groupNames?.(card?.bookId ?? bookId) ?? []} />
          {!card && books.length > 1 && (
            <label className="field"><span className="field-label">Address book</span>
              <select value={bookId} onChange={(e) => setBookId(e.target.value)}>{books.map((b) => <option key={b.id} value={b.id}>{b.name} ({b.account})</option>)}</select></label>
          )}
          {err && <div className="note error">{err}</div>}
        </div>
        <div className="modal-foot"><span className="hint">{card ? "Saved to the address book on the server." : `Saved to ${books.find((b) => b.id === bookId)?.name ?? "the address book"} on the server.`}</span>
          <div className="row"><button type="button" className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={busy}>{busy ? "Saving…" : "Save"}</button></div>
        </div>
    </FloatWindow>
  );
}

/** The groups a contact is in, as chips: type a name (existing ones are suggested) and press Enter, or remove one. */
function GroupsField({ value, onChange, suggestions }: { value: string[]; onChange: (v: string[]) => void; suggestions: string[] }) {
  const id = useId();
  const [text, setText] = useState("");
  const add = (t: string) => { const v = cleanName(t); if (v && !value.includes(v)) onChange([...value, v]); setText(""); };
  const left = suggestions.filter((s) => !value.includes(s)).sort(collator.compare);
  return (
    <div className="field">
      <label className="field-label" htmlFor={id}>Groups</label>
      <div className="con-groups-input">
        {value.map((g) => (
          <span key={g} className="con-chip">{g}<button type="button" aria-label={`Remove from ${g}`} onClick={() => onChange(value.filter((x) => x !== g))}><Icon name="x" size={12} /></button></span>
        ))}
        <input id={id} list={`${id}-names`} value={text} autoComplete="off" placeholder={value.length ? "Add another group" : "Add to a group"}
          onChange={(e) => {
            // a name picked from the suggestions is added at once; a typed one when Enter is pressed
            const picked = !(e.nativeEvent as InputEvent).inputType || (e.nativeEvent as InputEvent).inputType === "insertReplacementText";
            if (picked && left.includes(e.target.value)) add(e.target.value); else setText(e.target.value);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && text.trim()) { e.preventDefault(); add(text); }
            else if (e.key === "Backspace" && !text && value.length) onChange(value.slice(0, -1));
          }}
          onBlur={() => { if (text.trim()) add(text); }} />
        <datalist id={`${id}-names`}>{left.map((s) => <option key={s} value={s} />)}</datalist>
      </div>
    </div>
  );
}
