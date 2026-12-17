import { useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import { N_, t } from "./i18n.ts";
import { Icon } from "./icons.tsx";
import { AskButton, useAsk } from "./SmartSearch.tsx";

const TIPS: { token: string; text: string }[] = [
  { token: "from:", text: N_("sender, e.g. from:anna") },
  { token: "to:", text: N_("recipient") },
  { token: "subject:", text: N_("words in the subject") },
  { token: "has:attachment", text: N_("with attachments") },
  { token: "is:unread", text: N_("also is:read, is:starred") },
  { token: "before:", text: N_("e.g. before:2026-01-31") },
  { token: "after:", text: N_("e.g. after:2026-01-01") },
  { token: "in:", text: N_("folder, e.g. in:sent or in:clients") },
  { token: "label:", text: N_("messages with a label, e.g. label:work") },
  { token: '"..."', text: N_("exact phrase;  -word excludes") },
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
  useEffect(() => { if (ask.on) return; const tm = setTimeout(() => onQuery(value.trim()), 300); return () => clearTimeout(tm); }, [value, onQuery, ask.on]);
  const onChange = (v: string) => { setValue(v); ask.edited(); onEdit?.(); };

  const insert = (token: string) => {
    const tok = token === '"..."' ? '""' : token;
    // Operators that take a value stay open for typing; complete ones end with a space so the next tip can be picked.
    onChange((value && !value.endsWith(" ") ? value + " " : value) + tok + (tok.endsWith(":") || tok === '""' ? "" : " "));
    ref.current?.focus();
  };

  return (
    // the tips stay open while the focus is anywhere in here, so they can be reached with Tab (not only clicked)
    <div className="search" onFocus={() => setFocused(true)}
      onBlur={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocused(false); }}
      onKeyDown={(e) => { if (e.key === "Escape" && e.target !== ref.current) { e.preventDefault(); ref.current?.focus(); setFocused(false); } }}>
      <Icon name="search" size={16} className="search-icon" />
      <input ref={ref} type="search" aria-label={ask.on ? t("Ask in plain words") : t("Search mail")} placeholder={ask.on ? t("Ask in plain words…") : t("Search mail")} value={value} spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Escape") { ask.setOn(false); now(""); ref.current?.blur(); } else if (e.key === "Enter" && ask.on) ask.submit(value); }} />
      {ask.ready && <AskButton ask={ask} />}
      {value && <button className="search-clear" aria-label={t("Clear search")} title={t("Clear search (Esc)")} onMouseDown={(e) => e.preventDefault()} onClick={() => now("")}><Icon name="x" size={14} /></button>}
      {(focused || ask.busy) && ask.panel}
      {focused && !ask.on && !ask.panel && (!value || value.endsWith(" ")) && (
        <div className="search-tips" role="group" aria-label={t("Search operators")}>
          <div className="hint search-tips-intro">{t("Search narrows with operators. Click one to add it:")}</div>
          {TIPS.map((tip) => (
            <button key={tip.token} tabIndex={-1} className="tip" onMouseDown={(e) => e.preventDefault()} onClick={() => insert(tip.token)}>
              <code>{tip.token}</code><span className="hint">{t(tip.text)}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
