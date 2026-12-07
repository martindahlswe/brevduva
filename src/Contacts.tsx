import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api, avatarColor, initials } from "./api.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, IconButton, Skeleton, useDialog, useToast, isTyping, type MenuItem } from "./ui.tsx";
import { useContextMenu } from "./ContextMenu.tsx";
import "./contacts.css";
import { fmtLongDate } from "./format.ts";

/**
 * Contacts: the people in the address books connected under Settings > Calendars and contacts (Nextcloud or any CardDAV
 * server). Cards are listed from the copy the service keeps (dav/addressbook.ts) and changes go straight to the server, so
 * they show in every other app that uses the same address book.
 */

interface Book { id: string; name: string; account: string; nextcloud: boolean; enabled: boolean; readOnly: boolean; count: number; syncedAt: string | null }
interface Row { id: string; bookId: string; name: string; emails: string[]; phones: string[]; org: string }
interface Typed { type: string; value: string }
interface Address { type: string; street: string; city: string; region: string; postcode: string; country: string }
interface Card {
  id: string; bookId: string; readOnly: boolean; etag: string; uid: string;
  name: string; given: string; family: string; nickname: string; org: string; title: string;
  emails: Typed[]; phones: Typed[]; addresses: Address[]; urls: Typed[]; birthday: string; note: string; photo: string | null;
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
const collator = new Intl.Collator([], { sensitivity: "base", numeric: true });
const safeUrl = (u: string) => (/^https?:\/\//i.test(u) ? u : /^[\w.-]+\.[a-z]{2,}(\/|$)/i.test(u) ? `https://${u}` : null);

/** `tools`: the place in the app's header for this view's search and Refresh (the same place in every view). */
export function ContactsApp({ navOpen, onCloseNav, onManage, onCompose, tools }: { navOpen: boolean; onCloseNav: () => void; onManage: () => void; onCompose: (to: string) => void; tools?: HTMLElement | null }) {
  const toast = useToast();
  const dialog = useDialog();
  const [books, setBooks] = useState<Book[] | null>(null);
  const [rows, setRows] = useState<Row[]>([]);
  const [loading, setLoading] = useState(false);
  const [errors, setErrors] = useState<{ account: string; error: string }[]>([]);
  const [q, setQ] = useState("");
  const [bookFilter, setBookFilter] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [card, setCard] = useState<Card | null>(null);
  const [editor, setEditor] = useState<{ card?: Card; init?: Partial<Fields> } | null>(null);
  void navOpen;

  const loadBooks = useCallback(() => api<Book[]>("/addressbook/books").then(setBooks).catch(() => setBooks([])), []);
  const seq = useRef(0);
  const loadCards = useCallback(async (refresh = false) => {
    const n = ++seq.current;
    setLoading(true);
    try {
      const r = await api<{ cards: Row[]; errors: { account: string; error: string }[] }>(`/addressbook/cards${refresh ? "?refresh=1" : ""}`);
      if (n !== seq.current) return;
      setRows(r.cards); setErrors(r.errors);
      if (refresh) loadBooks();
    } catch (e: any) { if (n === seq.current) toast({ kind: "error", message: e.message }); }
    finally { if (n === seq.current) setLoading(false); }
  }, [toast, loadBooks]);
  useEffect(() => { loadBooks(); loadCards(); }, [loadBooks, loadCards]);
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

  const shown = useMemo(() => {
    const words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return rows
      .filter((r) => !bookFilter || r.bookId === bookFilter)
      .filter((r) => { const hay = `${r.name} ${r.org} ${r.emails.join(" ")} ${r.phones.join(" ")}`.toLowerCase(); return words.every((w) => hay.includes(w)); })
      .sort((a, b) => collator.compare(a.name || a.emails[0] || "", b.name || b.emails[0] || ""));
  }, [rows, q, bookFilter]);
  const groups = useMemo(() => {
    const out: { letter: string; rows: Row[] }[] = [];
    for (const r of shown) { const l = letterOf(r.name || r.emails[0] || ""); if (out.at(-1)?.letter !== l) out.push({ letter: l, rows: [] }); out.at(-1)!.rows.push(r); }
    return out;
  }, [shown]);

  const writable = (books ?? []).filter((b) => b.enabled && !b.readOnly);
  const bookName = (id: string) => books?.find((b) => b.id === id);
  const toggle = async (b: Book) => {
    setBooks((l) => l?.map((x) => (x.id === b.id ? { ...x, enabled: !x.enabled } : x)) ?? l);
    if (bookFilter === b.id) setBookFilter(null);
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
    setEditor({}); onCloseNav();
  };
  const accounts = [...new Set((books ?? []).map((b) => b.account))];

  // keyboard: up and down move through the list while it has the focus
  const list = useRef<HTMLDivElement>(null);
  const onListKey = (e: React.KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const i = shown.findIndex((r) => r.id === selectedId);
    const next = shown[Math.max(0, Math.min(shown.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)))];
    if (next) { openCard(next.id); list.current?.querySelector<HTMLElement>(`[data-id="${CSS.escape(next.id)}"]`)?.focus(); }
  };

  /** "Name" <address>, as the To field takes it. */
  const writeTo = (name: string, email: string) => onCompose(name ? `"${name.replace(/"/g, "")}" <${email}>` : email);
  const readOnly = (r: Row) => !!bookName(r.bookId)?.readOnly;
  const edit = async (id: string) => {
    try { const c = card?.id === id ? card : await api<Card>(`/addressbook/card?id=${encodeURIComponent(id)}`); if (!c.readOnly) setEditor({ card: c }); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const ctx = useContextMenu();
  const rowMenu = (r: Row): MenuItem[] => {
    const who = r.name || r.emails[0] || "this contact";
    const email = r.emails[0];
    return [
      ...(email ? [
        { label: `Write to ${who}`, icon: "mail" as const, hint: "Enter", onClick: () => writeTo(r.name, email) },
        { label: `Find messages from ${who}`, icon: "search" as const, onClick: () => window.dispatchEvent(new CustomEvent("ncmail:search", { detail: `from:${email}` })) },
        { label: "Copy email address", icon: "copy" as const, onClick: () => { navigator.clipboard.writeText(email); toast({ message: `Copied ${email}` }); } },
      ] : []),
      ...(!readOnly(r) ? [
        ...(email ? [{ divider: true, label: "" }] : []),
        { label: "Edit", icon: "edit" as const, hint: "e", onClick: () => edit(r.id) },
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
    if (editor || document.querySelector(".modal-backdrop, .ctx, .menu-pop")) return;
    const focusedRow = el?.closest<HTMLElement>(".con-row");
    // Enter on the open contact writes to it; on another row it just opens that one (the button's own click)
    const onRow = !el || el === document.body || (focusedRow ? focusedRow.dataset.id === selectedId : !!el.closest(".con-rows"));
    const row = shown.find((r) => r.id === selectedId);
    if (e.key === "/") search.current?.focus();
    else if (e.key === "c") newContact();
    else if (e.key === "e" && row && !readOnly(row)) edit(row.id);
    else if (e.key === "Enter" && onRow && row?.emails[0]) writeTo(row.name, row.emails[0]);
    else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && (!el || el === document.body)) {
      const i = shown.findIndex((r) => r.id === selectedId);
      const next = shown[Math.max(0, Math.min(shown.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)))];
      if (next) { openCard(next.id); list.current?.querySelector<HTMLElement>(`[data-id="${CSS.escape(next.id)}"]`)?.focus(); }
    } else return;
    e.preventDefault();
  };
  useEffect(() => { const h = (e: KeyboardEvent) => keyLive.current(e); window.addEventListener("keydown", h); return () => window.removeEventListener("keydown", h); }, []);

  return (
    <>
      <nav className="nav con-nav" aria-label="Address books">
        <button className="btn primary new" title={books && !writable.length ? (books.length ? "None of your address books can be written to" : "Connect an address book first") : "New contact (c)"} disabled={!writable.length} onClick={newContact}><Icon name="plus" size={16} /> New contact</button>
        <div className="nav-scroll">
          <button className={`nav-item${bookFilter === null ? " active" : ""}`} onClick={() => { setBookFilter(null); onCloseNav(); }}>
            <Icon name="users" size={16} /><span className="nav-name">All contacts</span><span className="nav-count">{rows.length.toLocaleString()}</span>
          </button>
          {accounts.map((acc) => (
            <div key={acc} className="cal-group">
              <div className="nav-heading">{acc}</div>
              {(books ?? []).filter((b) => b.account === acc).map((b) => (
                <div key={b.id} className={`nav-row con-book${bookFilter === b.id ? " active" : ""}`}>
                  <label className="con-check" title={b.enabled ? "Shown: click to hide this address book" : "Hidden: click to show this address book"}>
                    <input type="checkbox" checked={b.enabled} onChange={() => toggle(b)} aria-label={`Show ${b.name}`} />
                  </label>
                  <button className={`nav-item${bookFilter === b.id ? " active" : ""}`} disabled={!b.enabled} onClick={() => { setBookFilter(b.id); onCloseNav(); }} title={b.readOnly ? `${b.name} (read-only)` : b.name}>
                    <span className="nav-name">{b.name}</span>
                    {b.readOnly && <Icon name="lock" size={12} />}
                    {b.enabled && <span className="nav-count">{b.count.toLocaleString()}</span>}
                  </button>
                </div>
              ))}
            </div>
          ))}
        </div>
        <div className="nav-footer">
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
              <div className="con-rows" ref={list} role="listbox" aria-label="Contacts" tabIndex={-1} onKeyDown={onListKey}>
                {groups.map((g) => (
                  <div key={g.letter} role="group" aria-label={g.letter}>
                    <div className="con-letter" aria-hidden="true">{g.letter}</div>
                    {g.rows.map((r) => (
                      <button key={r.id} data-id={r.id} role="option" aria-selected={r.id === selectedId} className={`con-row${r.id === selectedId ? " active" : ""}`} onClick={() => openCard(r.id)} onContextMenu={(e) => ctx(e, rowMenu(r))}>
                        <span className="avatar sm" style={{ background: avatarColor(r.emails[0] || r.name) }} aria-hidden>{initials(r.name || r.emails[0] || "?")}</span>
                        <span className="con-row-text"><span className="con-row-name">{r.name || r.emails[0] || r.phones[0] || "No name"}</span>
                          <span className="con-row-sub">{r.org || (r.name ? r.emails[0] : "") || r.phones[0] || ""}</span></span>
                      </button>
                    ))}
                  </div>
                ))}
                {!shown.length && (loading && !rows.length ? <div className="con-loading" aria-label="Loading contacts">{[0, 1, 2, 3].map((i) => <div key={i} className="skeleton" />)}</div>
                  : <EmptyState small icon={q ? "search" : "users"} title={q ? "Nobody matches" : "No contacts here yet"} />)}
              </div>
            </section>
            <section className="con-detail" aria-label="Contact">
              {card && card.id === selectedId ? (
                <Detail card={card} book={bookName(card.bookId)} onBack={() => openCard(null)} onCompose={onCompose} onEdit={() => setEditor({ card })} onDelete={() => remove(card)} />
              ) : <div className="con-placeholder">{selectedId ? <div className="con-detail-loading"><Skeleton label="Loading the contact" /></div>
                : shown.length ? <EmptyState icon="user" title="Choose a contact" /> : null}</div>}
            </section>
          </div>
        )}
      </main>
      {tools && createPortal(
        <>
          <div className="search view-search">
            <Icon name="search" size={16} className="search-icon" />
            <input ref={search} type="search" value={q} spellCheck={false} onChange={(e) => setQ(e.target.value)} placeholder={bookFilter ? `Search ${bookName(bookFilter)?.name ?? "contacts"}` : "Search contacts"} aria-label="Search contacts"
              onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); setQ(""); e.currentTarget.blur(); } }} />
            {q && <button className="search-clear" aria-label="Clear search" onMouseDown={(e) => e.preventDefault()} onClick={() => setQ("")}><Icon name="x" size={14} /></button>}
          </div>
          <IconButton icon="refresh" label="Refresh" className={loading ? "spin" : ""} disabled={loading} onClick={() => loadCards(true)} />
        </>, tools)}
      {editor && (
        <ContactEditor card={editor.card} init={editor.init} books={writable} defaultBook={bookFilter && writable.some((b) => b.id === bookFilter) ? bookFilter : undefined}
          onClose={() => setEditor(null)}
          onSaved={(id) => { setEditor(null); loadCards(); loadBooks(); openCard(id); }} />
      )}
    </>
  );
}

function Detail({ card, book, onBack, onCompose, onEdit, onDelete }: { card: Card; book?: Book; onBack: () => void; onCompose: (to: string) => void; onEdit: () => void; onDelete: () => void }) {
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
        {card.emails[0] && <button className="btn primary con-write" title="Write to them (Enter)" onClick={() => onCompose(card.name ? `"${card.name.replace(/"/g, "")}" <${card.emails[0]!.value}>` : card.emails[0]!.value)}><Icon name="mail" size={15} /> <span>Write to {card.name || card.emails[0].value}</span></button>}
        {!card.readOnly && <button className="btn" title="Edit (e)" onClick={onEdit}><Icon name="edit" size={15} /> Edit</button>}
        {!card.readOnly && <button className="btn danger" onClick={onDelete}><Icon name="trash" size={15} /> Delete…</button>}
      </div>
      <dl className="con-fields">
        {card.emails.map((e, i) => <Field key={`e${i}`} icon="mail" label={typeText(e.type) || "Email"}><a href={`mailto:${e.value}`} onClick={(x) => { x.preventDefault(); onCompose(card.name ? `"${card.name.replace(/"/g, "")}" <${e.value}>` : e.value); }}>{e.value}</a></Field>)}
        {card.phones.map((p, i) => <Field key={`p${i}`} icon="phone" label={typeText(p.type) || "Phone"}><a href={`tel:${p.value.replace(/[^\d+*#,;]/g, "")}`}>{p.value}</a></Field>)}
        {card.addresses.map((a, i) => <Field key={`a${i}`} icon="mapPin" label={typeText(a.type) || "Address"}><span className="con-pre">{[a.street, [a.postcode, a.city].filter(Boolean).join(" "), a.region, a.country].filter(Boolean).join("\n")}</span></Field>)}
        {card.urls.map((u, i) => { const href = safeUrl(u.value); return <Field key={`u${i}`} icon="link" label={typeText(u.type) || "Website"}>{href ? <a href={href} target="_blank" rel="noopener noreferrer">{u.value}</a> : u.value}</Field>; })}
        {card.birthday && <Field icon="calendar" label="Birthday">{birthdayText(card.birthday)}</Field>}
        {card.note && <Field icon="file" label="Notes"><span className="con-pre">{card.note}</span></Field>}
      </dl>
    </div>
  );
}
function Field({ icon, label, children }: { icon: string; label: string; children: React.ReactNode }) {
  return <div className="con-field"><Icon name={icon} size={15} /><dt>{label}</dt><dd>{children}</dd></div>;
}

const emptyAddress = (): Address => ({ type: "", street: "", city: "", region: "", postcode: "", country: "" });
function fieldsOf(c?: Card, init?: Partial<Fields>): Fields {
  const f: Fields = { name: "", given: "", family: "", nickname: "", org: "", title: "", emails: [], phones: [], addresses: [], urls: [], birthday: "", note: "", ...(c ?? {}), ...init };
  // a card with only a shown name (no first and last name): start from that name
  if (c && !f.given && !f.family && f.name && f.name !== f.org && !f.name.includes("@")) {
    const parts = f.name.split(/\s+/);
    f.given = parts.length > 1 ? parts.slice(0, -1).join(" ") : f.name; f.family = parts.length > 1 ? parts.at(-1)! : "";
  }
  return { ...f, emails: f.emails.length ? f.emails : [{ type: "", value: "" }], phones: f.phones.length ? f.phones : [{ type: "", value: "" }] };
}

export function ContactEditor({ card, init, books, defaultBook, onClose, onSaved }: { card?: Card; init?: Partial<Fields>; books: Book[]; defaultBook?: string; onClose: () => void; onSaved: (id: string) => void }) {
  const toast = useToast();
  const dialog = useDialog();
  const [f, setF] = useState<Fields>(() => fieldsOf(card, init));
  const [start] = useState(() => JSON.stringify(f));
  const [bookId, setBookId] = useState(defaultBook ?? books.find((b) => b.nextcloud)?.id ?? books[0]?.id ?? "");
  const [busy, setBusy] = useState(false), [err, setErr] = useState("");
  const set = (p: Partial<Fields>) => setF((x) => ({ ...x, ...p }));
  const first = useRef<HTMLInputElement>(null);
  useEffect(() => { first.current?.focus(); }, []);
  // Esc, the backdrop and Close ask first when something was changed, like the composer does
  const changed = JSON.stringify(f) !== start;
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
    const body = { ...f, name: keepOwn ? card!.name : joined || f.org.trim(), emails: f.emails.filter((e) => e.value.trim()), phones: f.phones.filter((p) => p.value.trim()), urls: f.urls.filter((u) => u.value.trim()) };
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
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <form className="modal con-editor" role="dialog" aria-label={card ? "Edit contact" : "New contact"} onSubmit={(e) => { e.preventDefault(); save(); }}>
        <div className="modal-head"><b>{card ? "Edit contact" : "New contact"}</b><span style={{ flex: 1 }} /><IconButton icon="x" label="Close" hint="Esc" onClick={close} /></div>
        <div className="modal-body con-form">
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
          {!card && books.length > 1 && (
            <label className="field"><span className="field-label">Address book</span>
              <select value={bookId} onChange={(e) => setBookId(e.target.value)}>{books.map((b) => <option key={b.id} value={b.id}>{b.name} ({b.account})</option>)}</select></label>
          )}
          {err && <div className="note error">{err}</div>}
        </div>
        <div className="modal-foot"><span className="hint">{card ? "Saved to the address book on the server." : `Saved to ${books.find((b) => b.id === bookId)?.name ?? "the address book"} on the server.`}</span>
          <div className="row"><button type="button" className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={busy}>{busy ? "Saving…" : "Save"}</button></div>
        </div>
      </form>
    </div>
  );
}
