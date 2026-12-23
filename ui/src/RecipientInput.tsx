import { useEffect, useId, useRef, useState, useSyncExternalStore } from "react";
import { api, isEmail, parseRecipients } from "./api.ts";
import { Avatar } from "./ThreadBits.tsx";
import { Icon } from "./icons.tsx";
import { useContextMenu } from "./ContextMenu.tsx";
import { useToast } from "./ui.tsx";
import { ChipLock } from "./encryptionHints.tsx";
import { t, tn } from "./i18n.ts";

interface Suggestion { email: string; name: string; sentTo: number; group?: { book: string; members: { name: string; email: string }[]; skipped: number } }
interface GroupHit { name: string; book: string; members: { name: string; email: string }[]; skipped: number }

/** The chip being dragged, if any: shared by every address field on the page, so a chip can go to another field or another open message. */
interface Dragged { field: string; raw: string; remove: () => void }
let dragged: Dragged | null = null;
const dragListeners = new Set<() => void>();
const setDragged = (d: Dragged | null) => { dragged = d; dragListeners.forEach((l) => l()); };
/** True while a recipient chip is being dragged (the composer then shows its Cc and Bcc fields, so they can take it). */
export const useChipDragging = () => useSyncExternalStore((cb) => { dragListeners.add(cb); return () => { dragListeners.delete(cb); }; }, () => !!dragged);

const sameAddress = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
/** Adds one address to a field's value, unless it is already there. */
export function addRecipient(value: string, raw: string): string {
  const cur = parseRecipients(value), [add] = parseRecipients(raw);
  if (!add || cur.some((c) => sameAddress(c.address, add.address))) return value;
  return [...cur, add].map((c) => c.raw).join(", ");
}

/**
 * Address field: typed or pasted addresses become chips; people you have written to or heard from are suggested as you type.
 * The value is the plain "a@b.c, Name <d@e.f>" string the rest of the app uses.
 */
export function RecipientInput({ value, onChange, accountId, label, autoFocus, onBlurAdd, moveTo }: {
  value: string; onChange: (v: string) => void; accountId?: string; label: string; autoFocus?: boolean; onBlurAdd?: () => void;
  /** The other address fields a chip can be moved to from its menu (chips can also be dragged between fields). */
  moveTo?: { label: string; add: (raw: string) => void }[];
}) {
  const field = useId();
  const dragging = useChipDragging();
  const [over, setOver] = useState(0);
  // the latest value, for taking a chip out once it has been dropped in another field
  const live = useRef({ value, onChange });
  live.current = { value, onChange };
  useEffect(() => { if (!dragging) setOver(0); }, [dragging]);
  const ctx = useContextMenu();
  const toast = useToast();
  const chips = parseRecipients(value);
  const [text, setText] = useState("");
  const [list, setList] = useState<Suggestion[]>([]);
  const [hi, setHi] = useState(0);
  // whether the arrow keys chose the marked suggestion (the pointer may just happen to be where the list opened)
  const [moved, setMoved] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const seq = useRef(0);

  const emit = (next: typeof chips) => onChange(next.map((c) => c.raw).join(", "));
  const commit = (raw: string) => {
    const add = parseRecipients(raw);
    if (add.length) emit([...chips, ...add.filter((a) => !chips.some((c) => c.address.toLowerCase() === a.address.toLowerCase()))]);
    setText(""); setList([]);
  };

  useEffect(() => {
    const q = text.trim();
    if (q.length < 1) { setList([]); return; }
    const mine = ++seq.current;
    const timer = setTimeout(() => {
      // people, and after them the contact groups whose name matches: picking a group adds everyone in it
      Promise.all([
        api<Suggestion[]>(`/contacts?q=${encodeURIComponent(q)}${accountId ? `&accountId=${accountId}` : ""}`),
        api<GroupHit[]>(`/addressbook/groups?q=${encodeURIComponent(q)}`).catch(() => [] as GroupHit[]),
      ]).then(([r, groups]) => {
        if (mine !== seq.current) return;
        const people = r.filter((s) => !chips.some((c) => c.address.toLowerCase() === s.email));
        setList([...people, ...groups.slice(0, 4).map((g) => ({ email: `group:${g.book}:${g.name}`, name: g.name, sentTo: 0, group: { book: g.book, members: g.members, skipped: g.skipped } }))]);
        setHi(0); setMoved(false);
      }).catch(() => {});
    }, 100);
    return () => clearTimeout(timer);
  }, [text, accountId]);

  const remove = (i: number) => emit(chips.filter((_, j) => j !== i));
  const accepts = () => !!dragged && dragged.field !== field;
  const menuFor = (c: typeof chips[number], i: number) => [
    { label: t("Copy email address"), icon: "copy" as const, onClick: () => { navigator.clipboard.writeText(c.address); toast({ message: t("Copied {address}", { address: c.address }) }); } },
    ...(moveTo ?? []).map((m) => ({ label: t("Move to {field}", { field: t(m.label) }), icon: "move" as const, onClick: () => { m.add(c.raw); remove(i); } })),
    { label: t("Remove"), icon: "x" as const, danger: true, onClick: () => remove(i) },
  ];

  // A complete address typed out is what is meant: only a suggestion with that very address is marked for it, not one whose
  // name or address merely contains it, until the arrow keys choose another.
  const typed = parseRecipients(text);
  const full = typed.length === 1 && typed[0]!.valid ? typed[0]!.address : "";
  const marked = moved || !full ? hi : list.findIndex((s) => !s.group && sameAddress(s.email, full));

  const pick = (s: Suggestion) => {
    if (!s.group) { commit(s.name ? `${s.name.replace(/[<>,;]/g, "")} <${s.email}>` : s.email); return; }
    commit(s.group.members.map((m) => (m.name ? `${m.name.replace(/[<>,;"]/g, "")} <${m.email}>` : m.email)).join(", "));
    if (s.group.skipped) toast({ message: tn("{count} member of {group} has no email address and was left out.", "{count} members of {group} have no email address and were left out.", s.group.skipped, { group: s.name }) });
  };

  return (
    <div className={`rcpt${over > 0 ? " drop" : ""}`} onClick={() => input.current?.focus()}
      onDragEnter={(e) => { if (accepts()) { e.preventDefault(); setOver((n) => n + 1); } }}
      onDragOver={(e) => { if (accepts()) { e.preventDefault(); e.dataTransfer.dropEffect = "move"; } }}
      onDragLeave={() => { if (accepts()) setOver((n) => Math.max(0, n - 1)); }}
      onDrop={(e) => {
        const d = dragged; setOver(0);
        if (!d || d.field === field) return;
        e.preventDefault();
        const next = addRecipient(value, d.raw);
        if (next !== value) onChange(next);
        d.remove(); setDragged(null);
      }}>
      {chips.map((c, i) => (
        <span key={i} className={`rcpt-chip${c.valid ? "" : " invalid"}`} title={c.valid ? c.address : t("This is not a valid address")} tabIndex={0} draggable
          onContextMenu={(e) => ctx(e, menuFor(c, i))}
          onKeyDown={(e) => {
            // the menu key or Shift+F10 opens the chip's menu (with its "Move to" entries) from the keyboard
            if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
              const r = e.currentTarget.getBoundingClientRect();
              ctx({ clientX: r.left, clientY: r.bottom, preventDefault: () => e.preventDefault(), stopPropagation: () => e.stopPropagation() }, menuFor(c, i));
            }
          }}
          onDragStart={(e) => {
            e.dataTransfer.setData("text/plain", c.raw);
            e.dataTransfer.effectAllowed = "copyMove";
            const addr = c.address;
            const d: Dragged = { field, raw: c.raw, remove: () => {
              const { value: v, onChange: set } = live.current;
              set(parseRecipients(v).filter((x) => !sameAddress(x.address, addr)).map((x) => x.raw).join(", "));
            } };
            // tell the fields a moment later: changing the page while a drag starts can cancel it
            dragged = d; setTimeout(() => { if (dragged === d) setDragged(d); });
          }}
          onDragEnd={() => { if (dragged) setDragged(null); }}>
          {c.valid && <ChipLock address={c.address} />}
          <span><bdi>{c.label}</bdi></span>
          <button type="button" aria-label={t("Remove {name}", { name: c.label })} onClick={(e) => { e.stopPropagation(); remove(i); }}><Icon name="x" size={12} /></button>
        </span>
      ))}
      <input ref={input} aria-label={t(label)} value={text} autoFocus={autoFocus} autoComplete="off" spellCheck={false}
        onChange={(e) => {
          const v = e.target.value;
          if (/[,;]\s*$/.test(v) || /\s$/.test(v) && isEmail(v.trim())) commit(v); else { setText(v); setMoved(false); }
        }}
        onPaste={(e) => {
          const pasted = e.clipboardData.getData("text");
          if (/[,;\n]/.test(pasted)) { e.preventDefault(); commit(pasted.replace(/\n/g, ",")); }
        }}
        onKeyDown={(e) => {
          if ((e.key === "Enter" || e.key === "Tab") && list[marked] && text.trim()) { e.preventDefault(); pick(list[marked]!); }
          else if ((e.key === "Enter" || e.key === "Tab") && text.trim()) { if (e.key === "Enter") e.preventDefault(); commit(text); }
          else if (e.key === "ArrowDown" && list.length) { e.preventDefault(); setHi((marked + 1) % list.length); setMoved(true); }
          else if (e.key === "ArrowUp" && list.length) { e.preventDefault(); setHi(marked < 0 ? list.length - 1 : (marked - 1 + list.length) % list.length); setMoved(true); }
          else if (e.key === "Escape" && list.length) { e.stopPropagation(); setList([]); }
          else if (e.key === "Backspace" && !text && chips.length) emit(chips.slice(0, -1));
        }}
        onBlur={() => { if (text.trim()) commit(text); setTimeout(() => setList([]), 120); onBlurAdd?.(); }} />
      {list.length > 0 && (
        <div className="suggest" role="listbox">
          {list.map((s, i) => (
            <button type="button" key={s.email} role="option" aria-selected={i === marked} className={i === marked ? "on" : ""}
              onMouseDown={(e) => e.preventDefault()} onMouseEnter={() => setHi(i)} onClick={() => pick(s)}>
              {s.group ? <span className="suggest-group" aria-hidden><Icon name="users" size={15} /></span> : <Avatar name={s.name} address={s.email} small />}
              {s.group
                ? <span className="who"><span>{s.name}</span><span>{s.group.book ? t("Group in {book}", { book: s.group.book }) : t("Group")} · {tn("{count} person", "{count} people", s.group.members.length)}</span></span>
                : <span className="who"><span><bdi>{s.name || s.email}</bdi></span>{s.name && <span><bdi dir="ltr">{s.email}</bdi></span>}</span>}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
