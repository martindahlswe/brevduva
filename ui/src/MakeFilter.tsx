import { useEffect, useState } from "react";
import { api, type Addr } from "./api.ts";
import { IconButton } from "./ui.tsx";
import { openSettingsWindow } from "./popout.ts";
import type { FilterDraft } from "./FilterSettings.tsx";
import type { SettingsPage } from "./Settings.tsx";

interface Hints { accountId: string; from: string; fromName: string; to: Addr[] | null; subject: string; listId: string | null }
type Pick = { key: string; label: string; field: string; op: string; value: string };

/** What a filter made from this message could test: the sender, the mailing list (or else the first recipient), the subject. */
export function picksOf(h: Hints): Pick[] {
  const out: Pick[] = [];
  if (h.from) out.push({ key: "from", label: "From", field: "from", op: "contains", value: h.from });
  if (h.listId) out.push({ key: "list", label: "Mailing list", field: "list-id", op: "contains", value: h.listId });
  else if (h.to?.[0]?.address) out.push({ key: "to", label: "To", field: "to", op: "contains", value: h.to[0].address });
  const subject = h.subject.replace(/^\s*((re|fwd?|aw|sv|vs|wg)\s*:\s*)+/i, "").trim().slice(0, 200);
  if (subject) out.push({ key: "subject", label: "Subject", field: "subject", op: "contains", value: subject });
  return out;
}

/** Shows the filter editor (Settings > the account > Filters) with a new rule; in a window of its own where the app has those. */
function openEditor(accountId: string, draft: FilterDraft) {
  const page: SettingsPage = { kind: "account", id: accountId, tab: "filters", draft };
  // a message in a window of its own has no app around it to ask
  if (new URLSearchParams(location.search).has("message")) openSettingsWindow(page);
  else window.dispatchEvent(new CustomEvent("brevduva:open-settings", { detail: page }));
}

/** "Make a filter from this message": tick what the rule should look at, then finish it in the filter editor. */
export function MakeFilter({ messageId, onClose }: { messageId: string; onClose: () => void }) {
  const [hints, setHints] = useState<Hints | null>(null);
  const [picks, setPicks] = useState<Pick[]>([]);
  const [on, setOn] = useState<Set<string>>(new Set(["from"]));
  const [any, setAny] = useState(false);
  const [err, setErr] = useState("");
  useEffect(() => {
    api<Hints>(`/messages/${messageId}/filter`).then((h) => {
      const p = picksOf(h);
      setHints(h); setPicks(p);
      // a mailing list's mail is best told by its list; otherwise by who sent it
      setOn(new Set([h.listId ? "list" : "from"].filter((k) => p.some((x) => x.key === k))));
    }).catch((e) => setErr(e.message));
  }, [messageId]);
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);

  const chosen = picks.filter((p) => on.has(p.key));
  const go = () => {
    if (!hints || !chosen.length) return;
    const name = chosen.some((p) => p.key === "list") ? `List ${hints.listId}` : hints.fromName || hints.from || chosen[0]!.value;
    openEditor(hints.accountId, { n: Date.now(), name, match: any ? "any" : "all", conditions: chosen.map((p) => ({ field: p.field, op: p.op, value: p.value })) });
    onClose();
  };
  return (
    <div className="modal-backdrop" style={{ zIndex: 130 }} onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <form className="modal md" role="dialog" aria-label="Make a filter from this message" onSubmit={(e) => { e.preventDefault(); go(); }}>
        <div className="modal-head"><b>Make a filter from this message</b><span style={{ flex: 1 }} /><IconButton icon="x" label="Close" hint="Esc" onClick={onClose} /></div>
        <div className="modal-body">
          {!hints && !err && <span className="hint">Loading…</span>}
          {hints && <p className="hint">Tick what new mail must match. You choose what happens to it, and can change the rule, in the filter editor next.</p>}
          {picks.map((p) => (
            <label className="check-row" key={p.key}>
              <input type="checkbox" checked={on.has(p.key)} onChange={(e) => setOn((s) => { const n = new Set(s); if (e.target.checked) n.add(p.key); else n.delete(p.key); return n; })} />
              <span><b>{p.label}</b> contains <span className="field-hint" style={{ display: "inline" }}>{p.value}</span></span>
            </label>
          ))}
          {chosen.length > 1 && (
            <label className="check-row"><input type="checkbox" checked={any} onChange={(e) => setAny(e.target.checked)} /><span>Any of these is enough<span className="field-hint">Otherwise mail must match all of them.</span></span></label>
          )}
          {err && <div className="note error">{err}</div>}
        </div>
        <div className="modal-foot"><span /><div className="row"><button type="button" className="btn" onClick={onClose}>Cancel</button><button className="btn primary" disabled={!chosen.length}>Continue in the filter editor</button></div></div>
      </form>
    </div>
  );
}
