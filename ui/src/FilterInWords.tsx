import { useEffect, useRef, useState } from "react";
import "./smart.css";
import { type Folder, folderPath } from "./api.ts";
import { Icon } from "./icons.tsx";
import { N_, serverText, t, tn } from "./i18n.ts";
import { jobWords, runJob, useSmartFeature, type Job, type Running } from "./smart.ts";
import { fmtMediumDate } from "./format.ts";

/**
 * Filters in plain words (smart features), at the top of Settings › Filters: "Put invoices from the power company in
 * Bills and mark them read" becomes a rule of the editor's own kind, shown as When and Then with what was left out (a
 * filter can't read amounts), tried on the last year of mail. Add puts it in the list below, unsaved: Save there saves
 * it as any rule. The model writes only that small structure; the service checks it (core smart/filter.rs).
 */
export interface DraftCond { field: string; op: string; value: string }
export interface DraftRule { name: string; match: "all" | "any"; conditions: DraftCond[]; actions: { type: string; value: string }[] }
interface Tried { count: number; capped: boolean; items: { id: string; subject: string; fromName: string; fromAddr: string; date: string }[]; textOnlyIndexed: boolean }
export interface FilterResult { rule: DraftRule | null; leftOut: string[]; notes: string[]; tried: Tried | null; cut: boolean }

const FIELD: Record<string, string> = { from: N_("From"), to: N_("To"), cc: N_("Cc"), subject: N_("Subject"), body: N_("Message text") };
const OP: Record<string, string> = { contains: N_("contains"), is: N_("is exactly"), "not-contains": N_("does not contain"), "starts-with": N_("starts with"), "ends-with": N_("ends with") };

/** "From contains kraft-example.test" */
export function condText(c: DraftCond): string {
  return `${t(FIELD[c.field] ?? c.field)} ${t(OP[c.op] ?? c.op)} “${c.value}”`;
}
/** "Move to Bills", "Mark as read", "Star it" (a folder by its name in the list). */
export function actionText(a: { type: string; value: string }, folders: Folder[]): string {
  if (a.type === "move") {
    const f = folders.find((x) => x.path === a.value);
    return a.value ? t("Move to {folder}", { folder: f ? folderPath(f) : a.value }) : t("Move to a folder (choose it)");
  }
  if (a.type === "copy") {
    const f = folders.find((x) => x.path === a.value);
    return a.value ? t("Copy to {folder}", { folder: f ? folderPath(f) : a.value }) : t("Copy to a folder (choose it)");
  }
  return a.type === "read" ? t("Mark as read") : a.type === "star" ? t("Star it") : a.type;
}

export function FilterInWords({ accountId, folders, onAdd }: { accountId: string; folders: Folder[]; onAdd: (r: DraftRule) => void }) {
  const ready = useSmartFeature("smartFilters");
  const [text, setText] = useState("");
  const [job, setJob] = useState<Job<FilterResult> | null>(null);
  const [result, setResult] = useState<FilterResult | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const running = useRef<Running<FilterResult> | null>(null);
  useEffect(() => () => running.current?.cancel(), []);
  if (!ready) return null;

  const make = () => {
    running.current?.cancel();
    setErr(""); setResult(null); setBusy(true); setJob(null);
    const r = runJob<FilterResult>({ kind: "filter", question: text.trim(), accountId }, setJob);
    running.current = r;
    r.done.then((j) => {
      if (running.current !== r) return;
      if (j.status === "done" && j.result) setResult(j.result);
      else if (j.status === "failed") setErr(j.error ? serverText(j.error) : t("The model could not answer."));
    }).catch((x) => { if (running.current === r) setErr(x.message); })
      .finally(() => { if (running.current === r) { running.current = null; setBusy(false); } });
  };
  const rule = result?.rule;
  const tried = result?.tried;
  return (
    <section className="card filter-words" aria-label={t("Describe a filter")}>
      <h3>{t("Describe a filter")}</h3>
      <textarea rows={2} maxLength={400} aria-label={t("The filter, in your own words")} value={text}
        placeholder={t("For example: Put invoices from kraft-example.test in Bills and mark them read")}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && text.trim() && !busy) make(); }} />
      <div className="row">
        <button className="btn primary sm" disabled={busy || !text.trim()} onClick={make}>{t("Make the filter")}</button>
        {busy && <span className="smart-busy hint sm" role="status">{jobWords(job, t("Making the filter"))}
          <button className="btn sm link" onClick={() => { running.current?.cancel(); running.current = null; setBusy(false); }}>{t("Stop")}</button></span>}
      </div>
      {err && <div className="note error" role="alert">{err}</div>}
      {result && (
        <div className="filter-understood" role="group" aria-label={t("Brevduva understood")}>
          <h4>{t("Brevduva understood")}</h4>
          {rule ? (
            <dl>
              <dt>{t("When")}</dt>
              <dd>{rule.conditions.map((c, i) => <div key={i}>{i > 0 && <span className="hint">{rule.match === "any" ? t("or") : t("and")} </span>}{condText(c)}</div>)}</dd>
              <dt>{t("Then")}</dt>
              <dd>{rule.actions.map((a) => actionText(a, folders)).join(" · ")}</dd>
            </dl>
          ) : <p className="hint">{t("No filter could be made of that. Describe who the mail is from or what its subject says, and what should happen to it.")}</p>}
          {result.leftOut.map((l) => <div key={l} className="note warning">{serverText(l)}</div>)}
          {result.notes.map((n) => <div key={n} className="note warning">{serverText(n)}</div>)}
          {tried && (
            <div className="note filter-tried">
              {tried.count === 0
                ? t("Tried on your mail: it would have matched no message in the last year.")
                : tn("Tried on your mail: it would have matched {count} message in the last year.", "Tried on your mail: it would have matched {count} messages in the last year.", tried.count, { count: tried.capped ? "1000+" : String(tried.count) })}
              {tried.items.length > 0 && <ul>{tried.items.map((m) => <li key={m.id}><span className="subj">{m.subject || t("(no subject)")}</span> <span className="hint sm">· <bdi>{m.fromName || m.fromAddr}</bdi> · {fmtMediumDate(new Date(m.date))}</span></li>)}</ul>}
              {tried.textOnlyIndexed && <p className="hint sm">{t("A test of the message text could only be tried where “Search inside message text” is on.")}</p>}
            </div>
          )}
          <div className="row">
            {rule && <button className="btn primary sm" onClick={() => { onAdd(rule); setResult(null); setText(""); }}><Icon name="plus" size={14} /> {t("Add to my filters")}</button>}
            <button className="btn sm ghost" onClick={() => setResult(null)}>{t("Discard")}</button>
          </div>
          {rule && <div className="smart-made filter-made hint sm"><Icon name="lock" size={12} /><span>{t("Written on this computer, checked by Brevduva's own Sieve code and tried on your mail. Nothing is saved until you press Save below.")}</span></div>}
        </div>
      )}
    </section>
  );
}
