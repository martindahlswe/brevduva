import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api, folderPath, sortFolders, type Folder } from "./api.ts";
import { load as cload } from "./cache.ts";
import { useLabels } from "./labels.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, IconButton, Skeleton, useDialog } from "./ui.tsx";
import { Field, SECURITY_OPTIONS, SaveBar, useRun, useUnsaved } from "./settingsKit.tsx";

type Cond = { field: string; op: string; value: string; header?: string };
/** A rule to add, made from a message ("Make a filter from this message"); `n` tells one request from the next. */
export interface FilterDraft { n: number; name: string; match: "all" | "any"; conditions: Cond[] }
type Act = { type: string; value: string };
interface Rule { id: string; name: string; enabled: boolean; match: "all" | "any"; conditions: Cond[]; actions: Act[] }
interface Config { vacation: { enabled: boolean; subject: string; body: string; days: number; from?: string; to?: string }; rules: Rule[] }
interface State { available: boolean; error?: string; connection: { host: string; port: number; security: string; separate: boolean; username: string }; config?: Config; oursActive?: boolean; hasOurs?: boolean; otherActive?: string; ownAddresses?: string[]; body?: boolean }

const FIELDS: [string, string][] = [["from", "From"], ["to", "To"], ["cc", "Cc"], ["subject", "Subject"], ["list-id", "Mailing list"], ["header", "Other header…"], ["body", "Message text"], ["size", "Size"]];
const OPS: [string, string][] = [["contains", "contains"], ["is", "is exactly"], ["not-contains", "does not contain"], ["starts-with", "starts with"], ["ends-with", "ends with"], ["matches", "matches (* and ?)"], ["exists", "is present"]];
const BODY_OPS = new Set(["contains", "not-contains", "is", "matches"]);
const SIZE_OPS: [string, string][] = [["over", "is over"], ["under", "is under"]];
/** The tests a field offers: sizes compare, the text has no "is present". */
/** On an address field: the sender's address exactly, as the Screener's No rule tests it (not a header that merely contains it). */
const ADDRESS_OP: [string, string] = ["address-is", "is the address"];
const opsFor = (field: string) => field === "size" ? SIZE_OPS : field === "body" ? OPS.filter(([o]) => BODY_OPS.has(o)) : ["from", "to", "cc"].includes(field) ? [...OPS, ADDRESS_OP] : OPS;
/** A condition moved to another field keeps its test where that field has it. */
const withField = (c: Cond, field: string): Cond => {
  const ops = opsFor(field).map(([o]) => o);
  return { ...c, field, op: ops.includes(c.op) ? c.op : ops[0]!, header: field === "header" ? (c.header ?? "") : undefined };
};
const HEADER_NAME = /^[\x21-\x39\x3b-\x7e]{1,100}$/;
const ACTS: [string, string][] = [["move", "Move to folder"], ["read", "Mark as read"], ["star", "Star it"], ["label", "Add label"], ["forward", "Send a copy to"], ["discard", "Delete it"], ["stop", "Stop here"]];
const newRule = (): Rule => ({ id: Math.random().toString(36).slice(2, 10), name: "", enabled: true, match: "all", conditions: [{ field: "from", op: "contains", value: "" }], actions: [{ type: "move", value: "" }] });
const json = (x: unknown) => JSON.stringify(x);

/** What is unsaved, for the question on leaving: the one rule changed (by name), or the filters as a whole. */
function changes(cfg: Config | null, base: Config | null): { dirty: boolean; what: string; message: string } {
  if (!cfg || !base || json(cfg) === json(base)) return { dirty: false, what: "", message: "" };
  const before = new Map(base.rules.map((r) => [r.id, json(r)]));
  const changed = cfg.rules.filter((r) => before.get(r.id) !== json(r));
  const onlyRule = json(cfg.vacation) === json(base.vacation) && cfg.rules.length === base.rules.length && changed.length === 1 && changed[0]!.name.trim();
  return onlyRule
    ? { dirty: true, what: `“${changed[0]!.name.trim()}”`, message: "You changed the rule but haven't saved it." }
    : { dirty: true, what: "the filters", message: "You changed the filters but haven't saved them." };
}

export function FilterSettings({ account, draft }: { account: AccountSummary; draft?: FilterDraft }) {
  const dialog = useDialog();
  const { labels } = useLabels(account.id);
  const [st, setSt] = useState<State | null>(null);
  const [cfg, setCfg] = useState<Config | null>(null);
  const [base, setBase] = useState<Config | null>(null); // as saved on the server
  const [folders, setFolders] = useState<Folder[]>([]);
  const [script, setScript] = useState("");
  const [conn, setConn] = useState({ host: "", port: 4190, security: "starttls", separate: false, username: "", password: "" });
  const { run, busy, note, setErr } = useRun();
  const connRun = useRun();
  const unsaved = changes(cfg, base);
  useUnsaved(unsaved.dirty, unsaved.what, unsaved.message);

  const load = async () => {
    const s = await api<State>(`/accounts/${account.id}/sieve`);
    setSt(s);
    setConn({ host: s.connection.host, port: s.connection.port, security: s.connection.security, separate: s.connection.separate, username: s.connection.username, password: "" });
    if (s.config) { setCfg(s.config); setBase(s.config); }
  };
  useEffect(() => {
    load().catch((e) => setErr(e.message));
    cload<Folder[]>(`/accounts/${account.id}/folders`).then(setFolders).catch(() => {}); // the folder list only fills the "Move to folder" choices
  }, [account.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const save = async () => {
    if (cfg) {
      const bad = cfg.rules.find((r) => r.enabled && (r.conditions.some((c) => (c.op !== "exists" && !c.value.trim()) || (c.field === "header" && !HEADER_NAME.test(c.header ?? ""))) || r.actions.some((a) => (a.type === "move" || a.type === "label" || a.type === "forward") && !a.value.trim())));
      if (bad) { setErr(`The rule “${bad.name || "(unnamed)"}” is not finished: fill in every condition (a header's name has no spaces or colon), and choose the folder, label or address for each action.`); return; }
      if (cfg.vacation.enabled && !cfg.vacation.body.trim()) { setErr("Write the message for the out-of-office reply, or switch it off."); return; }
    }
    await run(async () => { const r = await api<{ script: string }>(`/accounts/${account.id}/sieve`, { method: "PUT", body: json(cfg) }); if (script) setScript(r.script); await load(); }, "Saved and switched on at your mail server");
  };
  const switchOff = async () => {
    if (await dialog.confirm({ title: "Switch off your filters?", message: "Your rules and the out-of-office reply stop running on your mail server. They are kept, so you can switch them on again.", confirmLabel: "Switch off", danger: true }))
      await run(async () => { await api(`/accounts/${account.id}/sieve/disable`, { method: "POST" }); await load(); }, "Filters are switched off");
  };
  const toggleScript = () => script ? setScript("") : run(async () => setScript((await api<{ script: string }>(`/accounts/${account.id}/sieve/script`)).script));
  const saveConn = () => connRun.run(async () => {
    await api(`/accounts/${account.id}/sieve/connection`, { method: "PUT", body: json({ host: conn.host, port: conn.port, security: conn.security, useImapLogin: !conn.separate, username: conn.username, password: conn.password || undefined }) });
    setConn((c) => ({ ...c, password: "" })); await load();
  }, "Connection saved");
  // a rule made from a message: added (unsaved) to the end of the list, once, and shown
  const drafted = useRef(0);
  useEffect(() => {
    if (!draft || !cfg || drafted.current === draft.n) return;
    drafted.current = draft.n;
    setCfg({ ...cfg, rules: [...cfg.rules, { ...newRule(), name: draft.name.slice(0, 80), match: draft.match, conditions: draft.conditions }] });
    requestAnimationFrame(() => document.querySelector(".filter-rules .subcard:last-of-type")?.scrollIntoView({ block: "center", behavior: "smooth" }));
  }, [draft, cfg]);
  if (!st) return note ?? <Skeleton label="Connecting to your mail server…" lines={4} />;

  const connForm = (
    <div className="form-grid g1">
      <div className="form-grid g3">
        <Field label="Server"><input value={conn.host} placeholder="Same as your IMAP server" onChange={(e) => setConn({ ...conn, host: e.target.value })} /></Field>
        <Field label="Port"><input type="number" value={conn.port} onChange={(e) => setConn({ ...conn, port: Number(e.target.value) })} /></Field>
        <Field label="Security"><select value={conn.security} onChange={(e) => setConn({ ...conn, security: e.target.value })}>{SECURITY_OPTIONS.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></Field>
      </div>
      <Field group label="Log in to the Sieve service with">
        <label className="check-row"><input type="radio" name="sieve-login" checked={!conn.separate} onChange={() => setConn({ ...conn, separate: false })} /><span>My mail login <span className="field-hint">The same user name and password as for reading mail ({account.imap.username}).</span></span></label>
        <label className="check-row"><input type="radio" name="sieve-login" checked={conn.separate} onChange={() => setConn({ ...conn, separate: true })} /><span>A separate login <span className="field-hint">For servers where filters use their own user name or password.</span></span></label>
      </Field>
      {conn.separate && (
        <div className="form-grid g2">
          <Field label="User name"><input value={conn.username} autoComplete="off" onChange={(e) => setConn({ ...conn, username: e.target.value })} /></Field>
          <Field label="Password"><input type="password" value={conn.password} autoComplete="new-password" placeholder={st.connection.separate ? "Unchanged" : ""} onChange={(e) => setConn({ ...conn, password: e.target.value })} /></Field>
        </div>
      )}
    </div>
  );
  if (!st.available || !cfg) return (
    <div className="stack"><section className="card">
      <h3>Filters are not available</h3>
      <p className="hint">Filters and the out-of-office reply run on your mail server, using its Sieve service (ManageSieve, usually port 4190). {st.error}</p>
      {connForm}
      <div><button className="btn" disabled={connRun.busy} onClick={saveConn}>Try again</button></div>
      {connRun.note}
    </section></div>
  );

  const setRule = (i: number, r: Rule) => setCfg({ ...cfg, rules: cfg.rules.map((x, j) => (j === i ? r : x)) });
  const move = (i: number, d: number) => { const rs = [...cfg.rules]; const [x] = rs.splice(i, 1); rs.splice(i + d, 0, x!); setCfg({ ...cfg, rules: rs }); };
  const v = cfg.vacation;
  const picks = folders.filter((f) => f.selectable);

  return (
    <div className="stack">
      {st.otherActive && <div className="note warning">Another filter script, <b>{st.otherActive}</b>, is active on your mail server. Saving here switches it off and uses the rules below instead.</div>}
      <section className="card">
        <h3 className="icon-label">Out of office {v.enabled && <span className="chip ok">On</span>}</h3>
        <label className="check-row"><input type="checkbox" checked={v.enabled} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, enabled: e.target.checked } })} /><span><b>Reply automatically to people who write to me</b><span className="field-hint">Each sender gets one reply every few days, and mailing lists and automated mail are skipped. It keeps working while this app is closed.</span></span></label>
        {v.enabled && (
          <div className="form-grid g1">
            <Field label="Subject"><input value={v.subject} placeholder="Out of office" onChange={(e) => setCfg({ ...cfg, vacation: { ...v, subject: e.target.value } })} /></Field>
            <Field label="Message"><textarea rows={5} value={v.body} placeholder="Thank you for your email. I am away until … and will reply when I am back." onChange={(e) => setCfg({ ...cfg, vacation: { ...v, body: e.target.value } })} /></Field>
            <div className="form-grid g3">
              <Field label="From" optional><input type="date" value={v.from ?? ""} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, from: e.target.value || undefined } })} /></Field>
              <Field label="Until" optional><input type="date" value={v.to ?? ""} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, to: e.target.value || undefined } })} /></Field>
              <Field label="Reply again after"><select value={v.days} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, days: Number(e.target.value) } })}>{[1, 3, 7, 14, 30].map((d) => <option key={d} value={d}>{d} {d === 1 ? "day" : "days"}</option>)}</select></Field>
            </div>
            <span className="field-hint">Answers mail sent to {st.ownAddresses?.join(", ")}. Dates use the mail server's time zone.</span>
          </div>
        )}
      </section>

      <section className="card filter-rules">
        <h3>Filter rules</h3>
        <p className="hint">Rules run on your mail server as mail arrives, from top to bottom. A message that is moved to a folder does not go on to the rules below it.</p>
        {cfg.rules.length === 0 && <EmptyState small icon="filter" title="No rules yet" text="Rules sort incoming mail into folders, label it or mark it, on your mail server." />}
        {cfg.rules.map((r, i) => (
          <div className="subcard" key={r.id}>
            <div className="row">
              <input type="checkbox" aria-label="Rule is on" checked={r.enabled} onChange={(e) => setRule(i, { ...r, enabled: e.target.checked })} />
              <input className="grow" aria-label="Rule name" placeholder="Name this rule" value={r.name} onChange={(e) => setRule(i, { ...r, name: e.target.value })} />
              <IconButton icon="arrowUp" label="Move up" size={14} disabled={i === 0} onClick={() => move(i, -1)} />
              <IconButton icon="arrowDown" label="Move down" size={14} disabled={i === cfg.rules.length - 1} onClick={() => move(i, 1)} />
              <IconButton icon="trash" label="Remove rule" size={14} danger onClick={() => setCfg({ ...cfg, rules: cfg.rules.filter((_, j) => j !== i) })} />
            </div>
            <div className="row"><b>When</b>
              <select aria-label="Match" value={r.match} onChange={(e) => setRule(i, { ...r, match: e.target.value as "all" | "any" })}><option value="all">all of these</option><option value="any">any of these</option></select><span>match:</span></div>
            {r.conditions.map((c, k) => {
              const setCond = (x: Cond) => setRule(i, { ...r, conditions: r.conditions.map((y, j) => (j === k ? x : y)) });
              // the message text only where the server's filters can look at it (or a rule already does)
              const fields = FIELDS.filter(([f]) => f !== "body" || st.body || c.field === "body");
              return (
                <div className="row" key={k}>
                  <select aria-label="Field" value={c.field} onChange={(e) => setCond(withField(c, e.target.value))}>{fields.map(([a, b]) => <option key={a} value={a}>{b}</option>)}</select>
                  {c.field === "header" && <input aria-label="Header name" placeholder="X-Header-Name" spellCheck={false} style={{ width: "11em" }} value={c.header ?? ""} onChange={(e) => setCond({ ...c, header: e.target.value.trim() })} />}
                  <select aria-label="Test" value={c.op} onChange={(e) => setCond({ ...c, op: e.target.value, value: e.target.value === "exists" ? "" : c.value })}>{opsFor(c.field).map(([a, b]) => <option key={a} value={a}>{b}</option>)}</select>
                  {c.op !== "exists" && <input className="grow" aria-label="Value" placeholder={c.field === "size" ? "MB (or 500K)" : c.op === "matches" ? "* is any text, ? one character" : "text"} value={c.value} onChange={(e) => setCond({ ...c, value: e.target.value })} />}
                  {c.field === "size" && <span>{/^\s*\d+\s*k/i.test(c.value) ? "KB" : "MB"}</span>}
                  {r.conditions.length > 1 && <IconButton icon="x" label="Remove condition" size={14} onClick={() => setRule(i, { ...r, conditions: r.conditions.filter((_, j) => j !== k) })} />}
                </div>
              );
            })}
            <div><button className="btn sm" onClick={() => setRule(i, { ...r, conditions: [...r.conditions, { field: "subject", op: "contains", value: "" }] })}><Icon name="plus" size={14} /> Add a condition</button></div>
            <div className="row"><b>Then</b></div>
            {r.actions.map((a, k) => (
              <div className="row" key={k}>
                <select aria-label="Action" value={a.type} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { type: e.target.value, value: "" } : x)) })}>{ACTS.map(([x, y]) => <option key={x} value={x}>{y}</option>)}</select>
                {a.type === "move" && <select aria-label="Folder" value={a.value} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { ...x, value: e.target.value } : x)) })}><option value="">Choose a folder…</option>{sortFolders(picks).map((f) => <option key={f.id} value={f.path}>{folderPath(f)}</option>)}</select>}
                {a.type === "label" && <select aria-label="Label" value={a.value} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { ...x, value: e.target.value } : x)) })}><option value="">Choose a label…</option>{labels.map((l) => <option key={l.slug} value={l.slug}>{l.name}</option>)}</select>}
                {a.type === "forward" && <input className="grow" aria-label="Address" type="email" placeholder="name@example.com" value={a.value} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { ...x, value: e.target.value } : x)) })} />}
                {r.actions.length > 1 && <IconButton icon="x" label="Remove action" size={14} onClick={() => setRule(i, { ...r, actions: r.actions.filter((_, j) => j !== k) })} />}
                {a.type === "forward" && <div className="note warning full">Matching mail will be copied to another address automatically. Only add addresses you control or trust.</div>}
              </div>
            ))}
            <div><button className="btn sm" onClick={() => setRule(i, { ...r, actions: [...r.actions, { type: "read", value: "" }] })}><Icon name="plus" size={14} /> Add an action</button></div>
          </div>
        ))}
        <div><button className="btn" onClick={() => setCfg({ ...cfg, rules: [...cfg.rules, newRule()] })}><Icon name="plus" size={16} /> Add a rule</button></div>
      </section>

      {note}
      {/* saved rules: switch them on (or off) and see the script; edits bring up the bar to save or discard them */}
      {!unsaved.dirty && (
        <div className="row">
          {!st.oursActive && <button className="btn primary" disabled={busy} onClick={save}>{busy ? "Saving…" : "Switch on"}</button>}
          {st.oursActive && <button className="btn" disabled={busy} onClick={switchOff}>Switch off…</button>}
          <button className="btn link" onClick={toggleScript}>{script ? "Hide the Sieve script" : "Show the Sieve script"}</button>
        </div>
      )}
      {script && <pre className="source card">{script}</pre>}
      <details className="manual">
        <summary><Icon name="chevronRight" size={14} />Connection to the Sieve service</summary>
        <div className="stack">
          {connForm}
          <div><button className="btn sm" disabled={connRun.busy} onClick={saveConn}>Save connection</button></div>
          {connRun.note}
        </div>
      </details>
      {unsaved.dirty && (
        <SaveBar busy={busy} onDiscard={() => { setCfg(base); setErr(""); }} onSave={save}
          saveLabel={st.oursActive ? "Save" : "Save and switch on"} />
      )}
    </div>
  );
}
