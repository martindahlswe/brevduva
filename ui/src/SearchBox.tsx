import { useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import { Icon } from "./icons.tsx";
import { AskButton, useAsk } from "./SmartSearch.tsx";

const TIPS: { token: string; text: string }[] = [
  { token: "from:", text: "sender, e.g. from:anna" },
  { token: "to:", text: "recipient" },
  { token: "subject:", text: "words in the subject" },
  { token: "has:attachment", text: "with attachments" },
  { token: "is:unread", text: "also is:read, is:starred" },
  { token: "before:", text: "e.g. before:2026-01-31" },
  { token: "after:", text: "e.g. after:2026-01-01" },
  { token: "in:", text: "folder, e.g. in:sent or in:clients" },
  { token: "label:", text: "messages with a label, e.g. label:work" },
  { token: '"..."', text: "exact phrase;  -word excludes" },
];

export interface SearchHandle { set: (v: string) => void }

/**
 * The typed text lives here, so a keystroke re-renders only the search box: the rest of the app gets the query after a short
 * pause (onQuery). Others put a search in (a label, a saved search, "find messages from this sender") through the handle.
 */
export function SearchBox({ ref: handle, onQuery, onEdit }: { ref?: Ref<SearchHandle>; onQuery: (q: string) => void; onEdit?: () => void }) {
  const ref = useRef<HTMLInputElement>(null);
  const [focused, setFocused] = useState(false);
  const [value, setValue] = useState("");
  const now = (v: string) => { setValue(v); onQuery(v.trim()); }; // applied at once, without the pause
  useImperativeHandle(handle, () => ({ set: now }), [onQuery]);
  // "Ask in plain words" (the smart features): a question waits for Enter, then its search is put here
  const ask = useAsk(now, () => ref.current?.focus());
  useEffect(() => { if (ask.on) return; const t = setTimeout(() => onQuery(value.trim()), 300); return () => clearTimeout(t); }, [value, onQuery, ask.on]);
  const onChange = (v: string) => { setValue(v); ask.edited(); onEdit?.(); };

  const insert = (token: string) => {
    const t = token === '"..."' ? '""' : token;
    // Operators that take a value stay open for typing; complete ones end with a space so the next tip can be picked.
    onChange((value && !value.endsWith(" ") ? value + " " : value) + t + (t.endsWith(":") || t === '""' ? "" : " "));
    ref.current?.focus();
  };

  return (
    // the tips stay open while the focus is anywhere in here, so they can be reached with Tab (not only clicked)
    <div className="search" onFocus={() => setFocused(true)}
      onBlur={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocused(false); }}
      onKeyDown={(e) => { if (e.key === "Escape" && e.target !== ref.current) { e.preventDefault(); ref.current?.focus(); setFocused(false); } }}>
      <Icon name="search" size={16} className="search-icon" />
      <input ref={ref} type="search" aria-label={ask.on ? "Ask in plain words" : "Search mail"} placeholder={ask.on ? "Ask in plain words…" : "Search mail"} value={value} spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Escape") { ask.setOn(false); now(""); ref.current?.blur(); } else if (e.key === "Enter" && ask.on) ask.submit(value); }} />
      {ask.ready && <AskButton ask={ask} />}
      {value && <button className="search-clear" aria-label="Clear search" title="Clear search (Esc)" onMouseDown={(e) => e.preventDefault()} onClick={() => now("")}><Icon name="x" size={14} /></button>}
      {(focused || ask.busy) && ask.panel}
      {focused && !ask.on && !ask.panel && (!value || value.endsWith(" ")) && (
        <div className="search-tips" role="group" aria-label="Search operators">
          <div className="hint search-tips-intro">Search narrows with operators. Click one to add it:</div>
          {TIPS.map((t) => (
            <button key={t.token} className="tip" onMouseDown={(e) => e.preventDefault()} onClick={() => insert(t.token)}>
              <code>{t.token}</code><span className="hint">{t.text}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
