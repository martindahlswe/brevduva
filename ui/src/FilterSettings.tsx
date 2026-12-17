import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api, folderPath, sortFolders, type Folder } from "./api.ts";
import { load as cload } from "./cache.ts";
import { useLabels } from "./labels.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, IconButton, Skeleton, useDialog } from "./ui.tsx";
import { Field, SECURITY_OPTIONS, SaveBar, useRun, useUnsaved } from "./settingsKit.tsx";
import { N_, serverText, t, tNode, tn } from "./i18n.ts";

type Cond = { field: string; op: string; value: string; header?: string };
/** A rule to add, made from a message ("Make a filter from this message"); `n` tells one request from the next. */
export interface FilterDraft { n: number; name: string; match: "all" | "any"; conditions: Cond[] }
type Act = { type: string; value: string };
interface Rule { id: string; name: string; enabled: boolean; match: "all" | "any"; conditions: Cond[]; actions: Act[] }
interface Config { vacation: { enabled: boolean; subject: string; body: string; days: number; from?: string; to?: string }; rules: Rule[] }
interface State { available: boolean; error?: string; connection: { host: string; port: number; security: string; separate: boolean; username: string }; config?: Config; oursActive?: boolean; hasOurs?: boolean; otherActive?: string; ownAddresses?: string[]; body?: boolean }

// the second of each pair is shown, with t()
const FIELDS: [string, string][] = [["from", N_("From")], ["to", N_("To")], ["cc", N_("Cc")], ["subject", N_("Subject")], ["list-id", N_("Mailing list")], ["header", N_("Other header…")], ["body", N_("Message text")], ["size", N_("Size")]];
const OPS: [string, string][] = [["contains", N_("contains")], ["is", N_("is exactly")], ["not-contains", N_("does not contain")], ["starts-with", N_("starts with")], ["ends-with", N_("ends with")], ["matches", N_("matches (* and ?)")], ["exists", N_("is present")]];
const BODY_OPS = new Set(["contains", "not-contains", "is", "matches"]);
const SIZE_OPS: [string, string][] = [["over", N_("is over")], ["under", N_("is under")]];
/** The tests a field offers: sizes compare, the text has no "is present". */
/** On an address field: the sender's address exactly, as the Screener's No rule tests it (not a header that merely contains it). */
const ADDRESS_OP: [string, string] = ["address-is", N_("is the address")];
const opsFor = (field: string) => field === "size" ? SIZE_OPS : field === "body" ? OPS.filter(([o]) => BODY_OPS.has(o)) : ["from", "to", "cc"].includes(field) ? [...OPS, ADDRESS_OP] : OPS;
/** A condition moved to another field keeps its test where that field has it. */
const withField = (c: Cond, field: string): Cond => {
  const ops = opsFor(field).map(([o]) => o);
  return { ...c, field, op: ops.includes(c.op) ? c.op : ops[0]!, header: field === "header" ? (c.header ?? "") : undefined };
};
const HEADER_NAME = /^[\x21-\x39\x3b-\x7e]{1,100}$/;
const ACTS: [string, string][] = [["move", N_("Move to folder")], ["read", N_("Mark as read")], ["star", N_("Star it")], ["label", N_("Add label")], ["forward", N_("Send a copy to")], ["discard", N_("Delete it")], ["stop", N_("Stop here")]];
const newRule = (): Rule => ({ id: Math.random().toString(36).slice(2, 10), name: "", enabled: true, match: "all", conditions: [{ field: "from", op: "contains", value: "" }], actions: [{ type: "move", value: "" }] });
const json = (x: unknown) => JSON.stringify(x);

/** What is unsaved, for the question on leaving: the one rule changed (by name), or the filters as a whole. */
function changes(cfg: Config | null, base: Config | null): { dirty: boolean; what: string; message: string } {
  if (!cfg || !base || json(cfg) === json(base)) return { dirty: false, what: "", message: "" };
  const before = new Map(base.rules.map((r) => [r.id, json(r)]));
  const changed = cfg.rules.filter((r) => before.get(r.id) !== json(r));
  const onlyRule = json(cfg.vacation) === json(base.vacation) && cfg.rules.length === base.rules.length && changed.length === 1 && changed[0]!.name.trim();
  return onlyRule
    ? { dirty: true, what: `“${changed[0]!.name.trim()}”`, message: t("You changed the rule but haven't saved it.") }
    : { dirty: true, what: t("the filters"), message: t("You changed the filters but haven't saved them.") };
}

export function FilterSettings({ account, draft }: { account: AccountSummary; draft?: FilterDraft }) {
  const dialog = useDialog();
  const { labels } = useLabels(account.id);
  const [st, setSt] = useState<State | null>(null);
  const [cfg, setCfg] = useState<Config | null>(null);
  const [base, setBase] = useState<Config | null>(null); // as saved on the server
  const [folders, setFolders] = useState<Folder[]>([]);
  const [script, setScript] = useState("");
  // what the server warned about when the filters were last saved (they are saved, but may not do all they seem to)
  const [warnings, setWarnings] = useState<string[]>([]);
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
      if (bad) { setErr(t("The rule “{name}” is not finished: fill in every condition (a header's name has no spaces or colon), and choose the folder, label or address for each action.", { name: bad.name || t("(unnamed)") })); return; }
      if (cfg.vacation.enabled && !cfg.vacation.body.trim()) { setErr(t("Write the message for the out-of-office reply, or switch it off.")); return; }
    }
    setWarnings([]);
    await run(async () => { const r = await api<{ script: string; warnings?: string[] }>(`/accounts/${account.id}/sieve`, { method: "PUT", body: json(cfg) }); setWarnings(r.warnings ?? []); if (script) setScript(r.script); await load(); }, t("Saved and switched on at your mail server"));
  };
  const switchOff = async () => {
    if (await dialog.confirm({ title: t("Switch off your filters?"), message: t("Your rules and the out-of-office reply stop running on your mail server. They are kept, so you can switch them on again."), confirmLabel: t("Switch off"), danger: true }))
      await run(async () => { await api(`/accounts/${account.id}/sieve/disable`, { method: "POST" }); await load(); }, t("Filters are switched off"));
  };
  const toggleScript = () => script ? setScript("") : run(async () => setScript((await api<{ script: string }>(`/accounts/${account.id}/sieve/script`)).script));
  const saveConn = () => connRun.run(async () => {
    await api(`/accounts/${account.id}/sieve/connection`, { method: "PUT", body: json({ host: conn.host, port: conn.port, security: conn.security, useImapLogin: !conn.separate, username: conn.username, password: conn.password || undefined }) });
    setConn((c) => ({ ...c, password: "" })); await load();
  }, t("Connection saved"));
  // a rule made from a message: added (unsaved) to the end of the list, once, and shown
  const drafted = useRef(0);
  useEffect(() => {
    if (!draft || !cfg || drafted.current === draft.n) return;
    drafted.current = draft.n;
    setCfg({ ...cfg, rules: [...cfg.rules, { ...newRule(), name: draft.name.slice(0, 80), match: draft.match, conditions: draft.conditions }] });
    requestAnimationFrame(() => document.querySelector(".filter-rules .subcard:last-of-type")?.scrollIntoView({ block: "center", behavior: "smooth" }));
  }, [draft, cfg]);
  if (!st) return note ?? <Skeleton label={t("Connecting to your mail server…")} lines={4} />;

  const connForm = (
    <div className="form-grid g1">
      <div className="form-grid g3 servers">
        <Field label={t("Server")}><input value={conn.host} placeholder={t("Same as your IMAP server")} onChange={(e) => setConn({ ...conn, host: e.target.value })} /></Field>
        <Field label={t("Port")}><input type="number" value={conn.port} onChange={(e) => setConn({ ...conn, port: Number(e.target.value) })} /></Field>
        <Field label={t("Security")}><select value={conn.security} onChange={(e) => setConn({ ...conn, security: e.target.value })}>{SECURITY_OPTIONS.map(([v, l]) => <option key={v} value={v}>{t(l)}</option>)}</select></Field>
      </div>
      <Field group label={t("Log in to the Sieve service with")}>
        <label className="check-row"><input type="radio" name="sieve-login" checked={!conn.separate} onChange={() => setConn({ ...conn, separate: false })} /><span>{t("My mail login")} <span className="field-hint">{t("The same user name and password as for reading mail ({user}).", { user: account.imap.username })}</span></span></label>
        <label className="check-row"><input type="radio" name="sieve-login" checked={conn.separate} onChange={() => setConn({ ...conn, separate: true })} /><span>{t("A separate login")} <span className="field-hint">{t("For servers where filters use their own user name or password.")}</span></span></label>
      </Field>
      {conn.separate && (
        <div className="form-grid g2">
          <Field label={t("User name")}><input value={conn.username} autoComplete="off" onChange={(e) => setConn({ ...conn, username: e.target.value })} /></Field>
          <Field label={t("Password")}><input type="password" value={conn.password} autoComplete="new-password" placeholder={st.connection.separate ? t("Unchanged") : ""} onChange={(e) => setConn({ ...conn, password: e.target.value })} /></Field>
        </div>
      )}
    </div>
  );
  if (!st.available || !cfg) return (
    <div className="stack"><section className="card">
      <h3>{t("Filters are not available")}</h3>
      <p className="hint">{t("Filters and the out-of-office reply run on your mail server, using its Sieve service (ManageSieve, usually port 4190).")} {serverText(st.error)}</p>
      {connForm}
      <div><button className="btn" disabled={connRun.busy} onClick={saveConn}>{t("Try again")}</button></div>
      {connRun.note}
    </section></div>
  );

  const setRule = (i: number, r: Rule) => setCfg({ ...cfg, rules: cfg.rules.map((x, j) => (j === i ? r : x)) });
  const move = (i: number, d: number) => { const rs = [...cfg.rules]; const [x] = rs.splice(i, 1); rs.splice(i + d, 0, x!); setCfg({ ...cfg, rules: rs }); };
  const v = cfg.vacation;
  const picks = folders.filter((f) => f.selectable);

  return (
    <div className="stack">
      {st.otherActive && <div className="note warning">{tNode("Another filter script, {script}, is active on your mail server. Saving here switches it off and uses the rules below instead.", { script: <b>{st.otherActive}</b> })}</div>}
      <section className="card">
        <h3 className="icon-label">{t("Out of office")} {v.enabled && <span className="chip ok">{t("On")}</span>}</h3>
        <label className="check-row"><input type="checkbox" checked={v.enabled} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, enabled: e.target.checked } })} /><span><b>{t("Reply automatically to people who write to me")}</b><span className="field-hint">{t("Each sender gets one reply every few days, and mailing lists and automated mail are skipped. It keeps working while this app is closed.")}</span></span></label>
        {v.enabled && (
          <div className="form-grid g1">
            <Field label={t("Subject")}><input value={v.subject} placeholder={t("Out of office")} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, subject: e.target.value } })} /></Field>
            <Field label={t("Message")}><textarea rows={5} value={v.body} placeholder={t("Thank you for your email. I am away until … and will reply when I am back.")} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, body: e.target.value } })} /></Field>
            <div className="form-grid g3">
              <Field label={t("From")} optional><input type="date" value={v.from ?? ""} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, from: e.target.value || undefined } })} /></Field>
              <Field label={t("Until")} optional><input type="date" value={v.to ?? ""} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, to: e.target.value || undefined } })} /></Field>
              <Field label={t("Reply again after")}><select value={v.days} onChange={(e) => setCfg({ ...cfg, vacation: { ...v, days: Number(e.target.value) } })}>{[1, 3, 7, 14, 30].map((d) => <option key={d} value={d}>{tn("{count} day", "{count} days", d)}</option>)}</select></Field>
            </div>
            <span className="field-hint">{t("Answers mail sent to {addresses}. Dates use the mail server's time zone.", { addresses: st.ownAddresses?.join(", ") })}</span>
          </div>
        )}
      </section>

      <section className="card filter-rules">
        <h3>{t("Filter rules")}</h3>
        <p className="hint">{t("Rules run on your mail server as mail arrives, from top to bottom. A message that is moved to a folder does not go on to the rules below it.")}</p>
        {cfg.rules.length === 0 && <EmptyState small icon="filter" title={t("No rules yet")} text={t("Rules sort incoming mail into folders, label it or mark it, on your mail server.")} />}
        {cfg.rules.map((r, i) => (
          <div className="subcard" key={r.id}>
            <div className="row">
              <input type="checkbox" aria-label={t("Rule is on")} checked={r.enabled} onChange={(e) => setRule(i, { ...r, enabled: e.target.checked })} />
              <input className="grow" aria-label={t("Rule name")} placeholder={t("Name this rule")} value={r.name} onChange={(e) => setRule(i, { ...r, name: e.target.value })} />
              <IconButton icon="arrowUp" label={t("Move up")} size={14} disabled={i === 0} onClick={() => move(i, -1)} />
              <IconButton icon="arrowDown" label={t("Move down")} size={14} disabled={i === cfg.rules.length - 1} onClick={() => move(i, 1)} />
              <IconButton icon="trash" label={t("Remove rule")} size={14} danger onClick={() => setCfg({ ...cfg, rules: cfg.rules.filter((_, j) => j !== i) })} />
            </div>
            <div className="row"><b>{t("When")}</b>
              <select aria-label={t("Match")} value={r.match} onChange={(e) => setRule(i, { ...r, match: e.target.value as "all" | "any" })}><option value="all">{t("all of these")}</option><option value="any">{t("any of these")}</option></select><span>{t("match:")}</span></div>
            {r.conditions.map((c, k) => {
              const setCond = (x: Cond) => setRule(i, { ...r, conditions: r.conditions.map((y, j) => (j === k ? x : y)) });
              // the message text only where the server's filters can look at it (or a rule already does)
              const fields = FIELDS.filter(([f]) => f !== "body" || st.body || c.field === "body");
              return (
                <div className="row" key={k}>
                  <select aria-label={t("Field")} value={c.field} onChange={(e) => setCond(withField(c, e.target.value))}>{fields.map(([a, b]) => <option key={a} value={a}>{t(b)}</option>)}</select>
                  {c.field === "header" && <input aria-label={t("Header name")} placeholder="X-Header-Name" spellCheck={false} style={{ width: "11em" }} value={c.header ?? ""} onChange={(e) => setCond({ ...c, header: e.target.value.trim() })} />}
                  <select aria-label={t("Test")} value={c.op} onChange={(e) => setCond({ ...c, op: e.target.value, value: e.target.value === "exists" ? "" : c.value })}>{opsFor(c.field).map(([a, b]) => <option key={a} value={a}>{t(b)}</option>)}</select>
                  {c.op !== "exists" && <input className="grow" aria-label={t("Value")} placeholder={c.field === "size" ? t("MB (or 500K)") : c.op === "matches" ? t("* is any text, ? one character") : t("text")} value={c.value} onChange={(e) => setCond({ ...c, value: e.target.value })} />}
                  {c.field === "size" && <span>{/^\s*\d+\s*k/i.test(c.value) ? "KB" : "MB"}</span>}
                  {r.conditions.length > 1 && <IconButton icon="x" label={t("Remove condition")} size={14} onClick={() => setRule(i, { ...r, conditions: r.conditions.filter((_, j) => j !== k) })} />}
                </div>
              );
            })}
            <div><button className="btn sm" onClick={() => setRule(i, { ...r, conditions: [...r.conditions, { field: "subject", op: "contains", value: "" }] })}><Icon name="plus" size={14} /> {t("Add a condition")}</button></div>
            <div className="row"><b>{t("Then")}</b></div>
            {r.actions.map((a, k) => (
              <div className="row" key={k}>
                <select aria-label={t("Action")} value={a.type} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { type: e.target.value, value: "" } : x)) })}>{ACTS.map(([x, y]) => <option key={x} value={x}>{t(y)}</option>)}</select>
                {a.type === "move" && <select aria-label={t("Folder")} value={a.value} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { ...x, value: e.target.value } : x)) })}><option value="">{t("Choose a folder…")}</option>{sortFolders(picks).map((f) => <option key={f.id} value={f.path}>{folderPath(f)}</option>)}</select>}
                {a.type === "label" && <select aria-label={t("Label")} value={a.value} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { ...x, value: e.target.value } : x)) })}><option value="">{t("Choose a label…")}</option>{labels.map((l) => <option key={l.slug} value={l.slug}>{l.name}</option>)}</select>}
                {a.type === "forward" && <input className="grow" aria-label={t("Address")} type="email" placeholder={t("name@example.com")} value={a.value} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { ...x, value: e.target.value } : x)) })} />}
                {r.actions.length > 1 && <IconButton icon="x" label={t("Remove action")} size={14} onClick={() => setRule(i, { ...r, actions: r.actions.filter((_, j) => j !== k) })} />}
                {a.type === "forward" && <div className="note warning full">{t("Matching mail will be copied to another address automatically. Only add addresses you control or trust.")}</div>}
              </div>
            ))}
            <div><button className="btn sm" onClick={() => setRule(i, { ...r, actions: [...r.actions, { type: "read", value: "" }] })}><Icon name="plus" size={14} /> {t("Add an action")}</button></div>
          </div>
        ))}
        <div><button className="btn" onClick={() => setCfg({ ...cfg, rules: [...cfg.rules, newRule()] })}><Icon name="plus" size={16} /> {t("Add a rule")}</button></div>
      </section>

      {note}
      {warnings.length > 0 && (
        <div className="note warning" role="status">
          {t("Your mail server saved the filters, but warns that they may not work as written:")}
          <ul>{warnings.map((w, i) => <li key={i}>{serverText(w)}</li>)}</ul>
        </div>
      )}
      {/* saved rules: switch them on (or off) and see the script; edits bring up the bar to save or discard them */}
      {!unsaved.dirty && (
        <div className="row">
          {!st.oursActive && <p className="hint full">{t("Your mail server isn't using these rules or the out-of-office reply yet.")}</p>}
          {!st.oursActive && <button className="btn primary" disabled={busy} onClick={save}>{busy ? t("Saving…") : t("Switch on filters")}</button>}
          {st.oursActive && <button className="btn" disabled={busy} onClick={switchOff}>{t("Switch off…")}</button>}
          <button className="btn link" onClick={toggleScript}>{script ? t("Hide the Sieve script") : t("Show the Sieve script")}</button>
        </div>
      )}
      {script && <pre className="source card">{script}</pre>}
      <details className="manual">
        <summary><Icon name="chevronRight" size={14} />{t("Connection to the Sieve service")}</summary>
        <div className="stack">
          {connForm}
          <div><button className="btn sm" disabled={connRun.busy} onClick={saveConn}>{t("Save connection")}</button></div>
          {connRun.note}
        </div>
      </details>
      {unsaved.dirty && (
        <SaveBar busy={busy} onDiscard={() => { setCfg(base); setErr(""); }} onSave={save}
          saveLabel={st.oursActive ? t("Save") : t("Save and switch on")} />
      )}
    </div>
  );
}
