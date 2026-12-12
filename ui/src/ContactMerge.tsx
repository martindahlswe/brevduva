import { useEffect, useMemo, useState } from "react";
import { api, avatarColor, initials } from "./api.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, IconButton, Skeleton, useToast } from "./ui.tsx";
import { refreshContactPhotos } from "./contactPhotos.ts";

/**
 * Duplicates: contacts that are likely the same person (the same email address, or the same name and a phone number in
 * common), found in each address book that can be written, and merged side by side. A merge keeps every email address,
 * phone number, address, website and group of the cards, one name and one photo (chosen here), writes that over the card
 * whose name is kept and deletes the others. Undo puts the cards back as they were.
 */

export interface DupCard { id: string; name: string; emails: string[]; phones: string[]; org: string }
export interface DupSet { bookId: string; reasons: ("email" | "namePhone")[]; cards: DupCard[] }
interface Full {
  id: string; bookId: string; name: string; org: string; title: string; photo: string | null; birthday: string; note: string;
  emails: { type: string; value: string }[]; phones: { type: string; value: string }[];
  addresses: { street: string; city: string; postcode: string; country: string; region: string }[]; urls: { value: string }[]; categories: string[];
}

export const dupKey = (s: DupSet) => s.cards.map((c) => c.id).join(" ");
export const reasonText = (s: DupSet) => s.reasons.includes("email") ? (s.reasons.length > 1 ? "Same email address, and the same name and phone" : "Same email address") : "Same name and phone number";

const phoneKey = (p: string) => { const d = p.replace(/\D/g, ""); return d.length < 5 ? p.trim() : d.slice(-9); };
const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
const unique = <T,>(l: T[], key: (x: T) => string) => new Set(l.map(key)).size;

/** The list of sets of duplicates, in the list column. */
export function DuplicateList({ sets, active, bookName, onOpen }: { sets: DupSet[] | null; active: string | null; bookName: (id: string) => string | undefined; onOpen: (s: DupSet) => void }) {
  if (!sets) return <div className="con-loading" aria-label="Looking for duplicates">{[0, 1, 2].map((i) => <div key={i} className="skeleton" />)}</div>;
  if (!sets.length) return <EmptyState small icon="users" title="No duplicates found" text="No two contacts in an address book share an email address, or a name and a phone number." />;
  const books = new Set(sets.map((s) => s.bookId)).size;
  return (
    <div role="listbox" aria-label="Duplicates">
      {sets.map((s) => {
        const k = dupKey(s), first = s.cards[0]!;
        return (
          <button key={k} role="option" aria-selected={k === active} className={`con-row${k === active ? " active" : ""}`} onClick={() => onOpen(s)}>
            <span className="avatar sm" style={{ background: avatarColor(first.emails[0] || first.name) }} aria-hidden>{initials(first.name || first.emails[0] || "?")}</span>
            <span className="con-row-text">
              <span className="con-row-name">{first.name || first.emails[0] || "No name"} <span className="hint">· {s.cards.length} cards</span></span>
              <span className="con-row-sub">{reasonText(s)}{books > 1 ? ` · ${bookName(s.bookId) ?? ""}` : ""}</span>
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** Cards side by side: which to merge, whose name and photo to keep. `onMerged`: the merged card's id. */
export function MergePanel({ ids, title, onMerged, onSkip, onBack }: { ids: string[]; title: string; onMerged: (id: string) => void; onSkip?: () => void; onBack: () => void }) {
  const toast = useToast();
  const [cards, setCards] = useState<Full[] | null>(null);
  const [err, setErr] = useState("");
  const [left, setLeft] = useState<Set<string>>(new Set());
  const [keep, setKeep] = useState("");
  const [photo, setPhoto] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const idsKey = ids.join(" ");
  useEffect(() => {
    const ids = idsKey.split(" ");
    let gone = false;
    setCards(null); setErr(""); setLeft(new Set());
    Promise.all(ids.map((id) => api<Full>(`/addressbook/card?id=${encodeURIComponent(id)}`))).then((l) => {
      if (gone) return;
      // the name kept at first: the card with the most in it
      const size = (c: Full) => c.emails.length + c.phones.length + c.addresses.length + (c.org ? 1 : 0) + (c.photo ? 1 : 0) + (c.name.includes(" ") ? 1 : 0);
      const best = [...l].sort((a, b) => size(b) - size(a))[0]!;
      setCards(l); setKeep(best.id); setPhoto(best.photo ? best.id : l.find((c) => c.photo)?.id ?? null);
    }).catch((e: Error) => { if (!gone) setErr(e.message); });
    return () => { gone = true; };
  }, [idsKey]);

  const used = useMemo(() => (cards ?? []).filter((c) => !left.has(c.id)), [cards, left]);
  const sum = useMemo(() => ({
    emails: unique(used.flatMap((c) => c.emails), (e) => e.value.trim().toLowerCase()),
    phones: unique(used.flatMap((c) => c.phones), (p) => phoneKey(p.value)),
    addresses: unique(used.flatMap((c) => c.addresses), (a) => [a.street, a.postcode, a.city, a.region, a.country].join("|").toLowerCase().replace(/\s+/g, " ")),
  }), [used]);

  const toggle = (id: string) => setLeft((s) => {
    const n = new Set(s);
    if (n.has(id)) n.delete(id); else n.add(id);
    return n;
  });
  // what was chosen from a card that is left out goes to one that stays
  useEffect(() => {
    if (!used.length) return;
    if (!used.some((c) => c.id === keep)) setKeep(used[0]!.id);
    if (photo && !used.some((c) => c.id === photo)) setPhoto(used.find((c) => c.photo)?.id ?? null);
  }, [used, keep, photo]);

  const merge = async () => {
    if (used.length < 2) return;
    setBusy(true); setErr("");
    try {
      const r = await api<{ id: string; undo: { id: string; data: string }[]; notDeleted: number; error?: string | null }>("/addressbook/merge", {
        method: "POST", body: JSON.stringify({ ids: used.map((c) => c.id), keep, photoFrom: photo }),
      });
      void refreshContactPhotos();
      const kept = used.find((c) => c.id === keep);
      toast(r.notDeleted
        ? { kind: "error", ttl: 15000, message: `Merged into ${kept?.name || "one contact"}, but ${count(r.notDeleted, "card", "cards")} could not be deleted: ${r.error ?? ""}` }
        : { kind: "success", message: `Merged ${used.length} cards into ${kept?.name || "one contact"}`, action: { label: "Undo", run: async () => {
          try {
            await api("/addressbook/restore", { method: "POST", body: JSON.stringify({ cards: r.undo }) });
            void refreshContactPhotos();
            toast({ message: "The cards are back as they were" });
            window.dispatchEvent(new Event("brevduva:contacts-changed"));
          } catch (e: any) { toast({ kind: "error", message: e.message }); }
        } } });
      onMerged(r.id);
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };

  return (
    <div className="con-card con-merge">
      <IconButton icon="left" label="Back to the list" className="con-back" onClick={onBack} />
      <header className="con-merge-head">
        <h1 className="con-name">{title}</h1>
        <div className="hint">Everything they hold is kept: every email address, phone number, address, website and group. Choose the name and the photo; the card whose name is kept is the one that stays, the others are deleted.</div>
      </header>
      {err && <div className="note error">{err}</div>}
      {!cards ? (!err && <Skeleton label="Loading the contacts" />) : (
        <>
          <div className="con-merge-cols" style={{ gridTemplateColumns: `repeat(${cards.length}, minmax(200px, 1fr))` }}>
            {cards.map((c, i) => {
              const out = left.has(c.id);
              return (
                <section key={c.id} className={`con-merge-col${out ? " left-out" : ""}${keep === c.id && !out ? " kept" : ""}`} aria-label={`Card ${i + 1}: ${c.name || "No name"}`}>
                  <label className="con-merge-use"><input type="checkbox" checked={!out} disabled={!out && used.length <= 2} onChange={() => toggle(c.id)} /> Merge this card</label>
                  {c.photo ? <img className="con-photo" src={c.photo} alt="" /> : <span className="avatar con-photo" style={{ background: avatarColor(c.emails[0]?.value || c.name) }} aria-hidden>{initials(c.name || "?")}</span>}
                  <b className="con-merge-name">{c.name || "No name"}</b>
                  {(c.title || c.org) && <span className="hint">{[c.title, c.org].filter(Boolean).join(", ")}</span>}
                  <ul className="con-merge-facts">
                    {c.emails.map((e, j) => <li key={`e${j}`}><Icon name="mail" size={13} /> {e.value}</li>)}
                    {c.phones.map((p, j) => <li key={`p${j}`}><Icon name="phone" size={13} /> {p.value}</li>)}
                    {c.addresses.map((a, j) => <li key={`a${j}`}><Icon name="mapPin" size={13} /> {[a.street, [a.postcode, a.city].filter(Boolean).join(" "), a.country].filter(Boolean).join(", ")}</li>)}
                    {c.urls.map((u, j) => <li key={`u${j}`}><Icon name="link" size={13} /> {u.value}</li>)}
                    {c.birthday && <li><Icon name="calendar" size={13} /> {c.birthday}</li>}
                    {c.categories.length > 0 && <li><Icon name="tag" size={13} /> {c.categories.join(", ")}</li>}
                    {c.note && <li><Icon name="file" size={13} /> <span className="con-pre">{c.note.length > 120 ? `${c.note.slice(0, 120)}…` : c.note}</span></li>}
                  </ul>
                  <fieldset className="con-merge-pick" disabled={out}>
                    <label><input type="radio" name="merge-name" checked={keep === c.id} onChange={() => setKeep(c.id)} /> Keep this name</label>
                    {c.photo && <label><input type="radio" name="merge-photo" checked={photo === c.id} onChange={() => setPhoto(c.id)} /> Use this photo</label>}
                  </fieldset>
                </section>
              );
            })}
          </div>
          {cards.some((c) => c.photo) && <label className="con-merge-nophoto"><input type="radio" name="merge-photo" checked={photo === null} onChange={() => setPhoto(null)} /> No photo</label>}
          <p className="con-merge-sum">
            The merged contact, <b>{used.find((c) => c.id === keep)?.name || "No name"}</b>, gets {count(sum.emails, "email address", "email addresses")}, {count(sum.phones, "phone number", "phone numbers")} and {count(sum.addresses, "address", "addresses")}.
            {" "}{count(used.length - 1, "other card is", "other cards are")} deleted.
          </p>
          <div className="con-actions">
            <button className="btn primary" disabled={busy || used.length < 2} onClick={merge}><Icon name="users" size={15} /> {busy ? "Merging…" : `Merge ${used.length} cards`}</button>
            {onSkip && <button className="btn" onClick={onSkip} title="Leave these as they are (until Contacts is opened again)">Not duplicates</button>}
          </div>
        </>
      )}
    </div>
  );
}
