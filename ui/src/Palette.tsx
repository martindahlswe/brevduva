import { Fragment, useEffect, useId, useMemo, useRef, useState } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { currentActs, useKeyMap } from "./commands.ts";
import { COMMANDS, COMMAND, shortcutKeys } from "./shortcuts.ts";
import { rank, remember, type Rankable } from "./fuzzy.ts";
import type { Label, Saved } from "./labels.ts";

/**
 * The command palette (⌘K, Ctrl+K): one box that finds what can be done now (the same commands as the keys, on the open
 * message or the selection; what cannot be done now is not offered), folders of every account, labels, saved searches and
 * people, and at the end searches all mail for what was typed. Recent choices come first. Arrows, Enter and Esc; a combobox
 * with a listbox for screen readers.
 */
export interface PaletteFolder { id: string; accountId: string; path: string; account?: string; icon: string }
export interface PaletteProps {
  onClose: () => void;
  folders: PaletteFolder[];
  labels: Label[];
  saved: Saved[];
  accountId: string | null;
  onFolder: (f: PaletteFolder) => void;
  onSearch: (q: string) => void;
  onWrite: (name: string, email: string) => void;
}

interface Item extends Rankable { kind: string; icon: string; detail?: string; command?: string; color?: string; run: () => void }
const RECENT = "ncmail.palette.recent";
const MAX_SHOWN = 60;
/** With nothing typed: what can be done to the message first, then where to go. */
const ORDER = ["Act on messages", "Go to", "Move around", "Views and windows"];
const BY_GROUP = [...COMMANDS].sort((a, b) => (ORDER.indexOf(a.group) + 1 || 9) - (ORDER.indexOf(b.group) + 1 || 9));
const readRecent = (): string[] => { try { const v = JSON.parse(localStorage.getItem(RECENT) ?? "[]"); return Array.isArray(v) ? v.filter((x) => typeof x === "string") : []; } catch { return []; } };

function Highlight({ text, at }: { text: string; at: number[] }) {
  if (!at.length) return <>{text}</>;
  const marks = new Set(at);
  return <>{Array.from(text).map((ch, i) => (marks.has(i) ? <mark key={i}>{ch}</mark> : <Fragment key={i}>{ch}</Fragment>))}</>;
}

export function Palette({ onClose, folders, labels, saved, accountId, onFolder, onSearch, onWrite }: PaletteProps) {
  const id = useId();
  const map = useKeyMap();
  const [q, setQ] = useState("");
  const [hi, setHi] = useState(0);
  const [recent, setRecent] = useState(readRecent);
  const [people, setPeople] = useState<{ email: string; name: string }[]>([]);
  const list = useRef<HTMLUListElement>(null);
  // what can be done is taken when the palette opens: the open message and the selection do not change behind it
  const [acts] = useState(currentActs);

  // people, from the addresses the app knows (as the composer suggests them)
  useEffect(() => {
    const t = q.trim();
    if (t.length < 2) { setPeople([]); return; }
    let live = true;
    const h = setTimeout(() => {
      api<{ email: string; name: string }[]>(`/contacts?q=${encodeURIComponent(t)}${accountId ? `&accountId=${accountId}` : ""}`)
        .then((r) => { if (live) setPeople(r.slice(0, 6)); }).catch(() => {});
    }, 120);
    return () => { live = false; clearTimeout(h); };
  }, [q, accountId]);

  const items = useMemo<Item[]>(() => {
    const out: Item[] = [];
    for (const d of BY_GROUP) {
      const a = acts.get(d.id);
      if (d.noPalette || !a || !a.ok || a.hide) continue;
      out.push({ key: `cmd:${d.id}`, kind: "Action", title: a.label ?? d.label, words: `${d.label} ${d.words ?? ""}`, icon: d.icon ?? "chevronRight", command: d.id, run: a.run });
    }
    for (const f of folders) out.push({ key: `folder:${f.id}`, kind: "Folder", title: f.path, words: `folder ${f.account ?? ""}`, detail: f.account, icon: f.icon, run: () => onFolder(f) });
    for (const l of labels) out.push({ key: `label:${accountId}:${l.slug}`, kind: "Label", title: l.name, words: "label tag", icon: "tag", color: l.color, run: () => onSearch(`label:${l.slug}`) });
    for (const s of saved) out.push({ key: `saved:${s.id}`, kind: "Saved search", title: s.name, words: `saved search ${s.query}`, detail: s.query, icon: "search", run: () => onSearch(s.query) });
    for (const p of people) {
      const who = p.name || p.email;
      out.push({ key: `write:${p.email}`, kind: "Person", title: `Write to ${who}`, words: `${p.name} ${p.email} new message`, detail: p.name ? p.email : undefined, icon: "compose", run: () => onWrite(p.name, p.email) });
      out.push({ key: `from:${p.email}`, kind: "Person", title: `Search mail from ${who}`, words: `${p.name} ${p.email} find`, detail: p.name ? p.email : undefined, icon: "search", run: () => onSearch(`from:${p.email}`) });
    }
    return out;
  }, [acts, folders, labels, saved, people, accountId, onFolder, onSearch, onWrite]);

  const query = q.trim();
  const shown = useMemo(() => {
    // the people the server found may match by more than their name: they stay, after what matches better
    const ranked = rank(items, query, recent);
    const got = new Set(ranked.map((r) => r.item.key));
    const extra = query ? items.filter((i) => i.kind === "Person" && !got.has(i.key)).map((item) => ({ item, score: -1, indices: [] as number[] })) : [];
    const all = [...ranked, ...extra].slice(0, MAX_SHOWN);
    if (query) all.push({ item: { key: "", kind: "Search", title: `Search all mail for “${query}”`, icon: "search", run: () => onSearch(query) }, score: -2, indices: [] });
    return all;
  }, [items, query, recent, onSearch]);

  useEffect(() => { setHi(0); }, [query]);
  const active = Math.min(hi, shown.length - 1);
  useEffect(() => { list.current?.querySelector<HTMLElement>(`[data-i="${active}"]`)?.scrollIntoView({ block: "nearest" }); }, [active]);

  const choose = (i: number) => {
    const it = shown[i]?.item;
    if (!it) return;
    if (it.key) { const r = remember(recent, it.key); setRecent(r); try { localStorage.setItem(RECENT, JSON.stringify(r)); } catch { /* full */ } }
    onClose();
    // after the palette is gone and the focus is back where it was (a menu opens there, a key handler sees no dialog)
    requestAnimationFrame(() => requestAnimationFrame(() => it.run()));
  };
  const onKey = (e: React.KeyboardEvent) => {
    const n = shown.length;
    if (e.key === "ArrowDown" || (e.key === "n" && e.ctrlKey)) { e.preventDefault(); if (n) setHi((active + 1) % n); }
    else if (e.key === "ArrowUp" || (e.key === "p" && e.ctrlKey)) { e.preventDefault(); if (n) setHi((active - 1 + n) % n); }
    else if (e.key === "PageDown") { e.preventDefault(); setHi(Math.min(n - 1, active + 8)); }
    else if (e.key === "PageUp") { e.preventDefault(); setHi(Math.max(0, active - 8)); }
    else if (e.key === "Enter") { e.preventDefault(); choose(active); }
    else if (e.key === "Escape" || ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k")) { e.preventDefault(); e.stopPropagation(); onClose(); }
  };

  const keysOf = (it: Item) => {
    if (!it.command) return null;
    const k = map[it.command]?.[0] ?? COMMAND.get(it.command)?.native?.[0];
    if (!k) return null;
    return <span className="palette-keys" aria-label={`Shortcut ${shortcutKeys(k).map((s) => s.join(" ")).join(" then ")}`}>
      {shortcutKeys(k).map((step, i) => <Fragment key={i}>{i > 0 && <span className="hint">then</span>}{step.map((x, j) => <kbd key={j}>{x}</kbd>)}</Fragment>)}
    </span>;
  };

  const optId = (i: number) => `${id}-o${i}`;
  return (
    <div className="modal-backdrop palette-layer" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal palette" role="dialog" aria-label="Command palette">
        <div className="palette-field">
          <Icon name="search" size={17} />
          <input autoFocus role="combobox" aria-expanded="true" aria-controls={`${id}-list`} aria-autocomplete="list" aria-label="Type a command, a folder, a label or a person"
            aria-activedescendant={shown.length ? optId(active) : undefined} placeholder="Type a command, a folder, a label or a person…" spellCheck={false}
            value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={onKey} />
          <kbd>Esc</kbd>
        </div>
        <ul className="palette-list" role="listbox" id={`${id}-list`} aria-label="Results" ref={list}>
          {shown.map(({ item: it, indices }, i) => (
            <li key={it.key || "search"} id={optId(i)} data-i={i} role="option" aria-selected={i === active} className={`palette-item${i === active ? " on" : ""}`}
              onMouseMove={() => i !== active && setHi(i)} onMouseDown={(e) => e.preventDefault()} onClick={() => choose(i)}>
              {it.color ? <span className="dot" style={{ background: it.color }} /> : <Icon name={it.icon} size={16} />}
              <span className="palette-title"><Highlight text={it.title} at={indices} />{it.detail && <span className="hint"> · {it.detail}</span>}</span>
              {keysOf(it)}
              <span className="palette-kind">{recent.includes(it.key) && !query ? "Recent" : it.kind}</span>
            </li>
          ))}
          {!shown.length && <li className="palette-empty hint" role="presentation">Nothing to do here yet. Open a message to act on it.</li>}
        </ul>
        <div className="sr-only" aria-live="polite">{shown.length} {shown.length === 1 ? "result" : "results"}</div>
        <div className="palette-foot hint"><span><kbd>↑</kbd> <kbd>↓</kbd> to move</span><span><kbd>Enter</kbd> to choose</span><span>Shortcuts can be changed in Settings › Appearance and keyboard</span></div>
      </div>
    </div>
  );
}
