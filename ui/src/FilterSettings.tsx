import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api, folderPath, sortFolders, type Folder } from "./api.ts";
import { load as cload } from "./cache.ts";
import { useLabels } from "./labels.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, IconButton, Skeleton, useDialog } from "./ui.tsx";
import { Field, SECURITY_OPTIONS, SaveBar, useRun, useSaved, useUnsaved } from "./settingsKit.tsx";
import { N_, serverText, t, tNode, tn } from "./i18n.ts";
import { fmtTime } from "./format.ts";
import { FilterInWords } from "./FilterInWords.tsx";

type Cond = { field: string; op: string; value: string; header?: string };
/** A rule to add, made from a message ("Make a filter from this message"); `n` tells one request from the next. */
export interface FilterDraft { n: number; name: string; match: "all" | "any"; conditions: Cond[] }
type Act = { type: string; value: string };
interface Rule { id: string; name: string; enabled: boolean; match: "all" | "any"; conditions: Cond[]; actions: Act[] }
interface Config { vacation: { enabled: boolean; subject: string; body: string; days: number; from?: string; to?: string }; rules: Rule[] }
/** Nextcloud Mail, for filters when the mail server's Sieve service can't be reached from here. */
interface Nc { state?: "ok" | "sieve-off" | "no-account" | "not-connected" | "none-chosen" | "revoked" | "no-mail-app" | "failed" | "unknown"; host?: string; url?: string; name?: string; main?: boolean; error?: string; directError?: string; provisioned?: boolean; version?: string; ncFilters?: number; ncVacation?: boolean }
type Route = "auto" | "direct" | "nextcloud";
interface State { via?: "direct" | "nextcloud" | "none"; route?: Route; nc?: Nc; available: boolean; error?: string; connection: { host: string; port: number; security: string; separate: boolean; username: string }; config?: Config; oursActive?: boolean; hasOurs?: boolean; otherActive?: string; ownAddresses?: string[]; body?: boolean }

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
const ACTS: [string, string][] = [["move", N_("Move to folder")], ["copy", N_("Copy to folder")], ["read", N_("Mark as read")], ["star", N_("Star it")], ["label", N_("Add label")], ["forward", N_("Send a copy to")], ["discard", N_("Delete it")], ["stop", N_("Stop here")]];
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

/** The filters as last loaded, per account: shown (and not changeable) while offline. */
const cacheKey = (id: string) => `brevduva.filters.${id}`;
const CHANGED = "Your filters were changed in Nextcloud Mail after you opened them here.";
const openSettings = (detail: object) => window.dispatchEvent(new CustomEvent("brevduva:open-settings", { detail }));
/** What the account's Nextcloud is called: its name under Settings > Nextcloud, else its host. */
const ncName = (nc?: Nc) => nc?.name || nc?.host || "";
const openNcMail = (nc?: Nc) => { if (nc?.url) window.open(`${nc.url}/index.php/apps/mail/`, "_blank", "noopener"); };

/** Where the filters are read and saved: a line at the top when it is through Nextcloud. */
function RouteLine({ st }: { st: State }) {
  if (st.via !== "nextcloud" || !st.nc) return null;
  return (
    <div className="note">
      <div className="icon-label"><Icon name="cloud" size={16} /><b>{t("Filters go through your Nextcloud")}</b>{ncName(st.nc) && <span className="chip on">{ncName(st.nc)}</span>}</div>
      <p className="hint">{st.route === "nextcloud"
        ? t("Brevduva reads and saves your filters through Nextcloud Mail, as chosen under Connection to the Sieve service. They still run on your mail server, also while Brevduva is closed.")
        : t("This computer can't reach your mail server's filter service (Sieve, port {port}), so Brevduva reads and saves your filters through Nextcloud Mail. They still run on your mail server, also while Brevduva is closed.", { port: st.connection.port })}</p>
    </div>
  );
}

/** When the filters can't be reached: what Nextcloud could do, and the one step that would make it work. */
function NcHelp({ st, accountId, busy, onEnable, onRetry }: { st: State; accountId: string; busy: boolean; onEnable: () => void; onRetry: () => void }) {
  const nc = st.nc;
  if (!nc?.state || nc.state === "ok" || nc.state === "unknown") return null;
  const open = nc.url ? <button className="btn" onClick={() => openNcMail(nc)}><Icon name="link" size={14} /> {t("Open Nextcloud Mail")}</button> : null;
  const body = nc.state === "sieve-off" ? <>
      <p>{tNode("Nextcloud Mail on {host} has this account, but filters (Sieve) are switched off for it there.", { host: <b>{nc.host}</b> })}</p>
      {nc.provisioned
        ? <p className="hint">{t("Your Nextcloud's administrator sets up filters for this account. Ask them to switch Sieve on.")}</p>
        : <p className="hint">{t("Switch them on and Brevduva will manage your filters through Nextcloud. Nextcloud Mail then connects to the mail server's Sieve service with the login it already has for this account.")}</p>}
      <div className="row">{!nc.provisioned && <button className="btn primary" disabled={busy} onClick={onEnable}>{busy ? t("Switching on…") : t("Switch on filters in Nextcloud Mail")}</button>}{open}</div>
      {!nc.provisioned && <p className="field-hint">{t("Or do it yourself in Nextcloud Mail: the account's settings › Sieve filter server.")}</p>}
    </> : nc.state === "no-account" ? <>
      <p>{tNode("Nextcloud Mail on {host} doesn't have this account.", { host: <b>{nc.host}</b> })}</p>
      <p className="hint">{t("Add this account in Nextcloud Mail and switch on its Sieve filter server there; Brevduva can then manage your filters through Nextcloud.")}</p>
      <div className="row">{open}<button className="btn" disabled={busy} onClick={onRetry}>{t("Try again")}</button></div>
    </> : nc.state === "not-connected" ? <>
      <p>{t("If your Nextcloud has the Mail app and can reach your mail server, Brevduva can manage your filters through it instead.")}</p>
      <div className="row"><button className="btn primary" onClick={() => openSettings({ kind: "nextcloud" })}>{t("Connect Nextcloud")}</button></div>
    </> : nc.state === "none-chosen" ? <>
      <p>{t("This mail account is set to use no Nextcloud, so filters can't go through one.")}</p>
      <p className="hint">{t("If one of your Nextclouds has this account in Nextcloud Mail, choose it for the account and Brevduva can manage your filters through it.")}</p>
      <div className="row"><button className="btn" onClick={() => openSettings({ kind: "account", id: accountId, tab: "account" })}>{t("Choose a Nextcloud for this account")}</button></div>
    </> : nc.state === "revoked" ? <>
      <p>{tNode("{name} no longer accepts Brevduva's sign-in, so filters can't go through it.", { name: <b>{ncName(nc)}</b> })}</p>
      <p className="hint">{t("It was signed out there, or its app password was removed. Sign in to it again and filters can go through it.")}</p>
      <div className="row"><button className="btn primary" onClick={() => openSettings({ kind: "nextcloud" })}>{t("Sign in again")}</button></div>
    </> : nc.state === "no-mail-app" ? <>
      <p>{tNode("{host} doesn't have the Mail app, so filters can't go through it either.", { host: <b>{nc.host}</b> })}</p>
      <p className="hint">{t("Ask whoever runs your Nextcloud to install Mail, or use a network that reaches your mail server.")}</p>
    </> : <>
      <p>{nc.error ? serverText(nc.error) : t("Nextcloud could not be reached.")}</p>
      <div className="row"><button className="btn" disabled={busy} onClick={onRetry}>{t("Try again")}</button></div>
    </>;
  return (
    <div className="note stack">
      <div className="icon-label"><Icon name="cloud" size={16} /><b>{t("Through Nextcloud")}</b></div>
      {body}
    </div>
  );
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
  const [offline, setOffline] = useState<string | null>(null); // when the filters shown were loaded, while offline
  const [conflict, setConflict] = useState(false);
  const ncRun = useRun();
  const [conn, setConn] = useState({ host: "", port: 4190, security: "starttls", separate: false, username: "", password: "" });
  const { run, busy, note, setErr } = useRun();
  const saved = useSaved();
  const connRun = useRun();
  const unsaved = changes(cfg, base);
  useUnsaved(unsaved.dirty, unsaved.what, unsaved.message);

  const load = async () => {
    const s = await api<State>(`/accounts/${account.id}/sieve`);
    // offline (or Nextcloud and the mail server out of reach): the filters as last loaded, to look at
    if (!s.available && !navigator.onLine) {
      try {
        const kept = JSON.parse(localStorage.getItem(cacheKey(account.id)) ?? "null") as { at: string; st: State } | null;
        if (kept?.st?.config) { setSt(kept.st); setCfg(kept.st.config); setBase(kept.st.config); setOffline(kept.at); return; }
      } catch { /* nothing kept */ }
    }
    setOffline(null); setConflict(false);
    if (s.available && s.config) { try { localStorage.setItem(cacheKey(account.id), JSON.stringify({ at: new Date().toISOString(), st: s })); } catch { /* full */ } }
    setSt(s);
    setConn({ host: s.connection.host, port: s.connection.port, security: s.connection.security, separate: s.connection.separate, username: s.connection.username, password: "" });
    if (s.config) { setCfg(s.config); setBase(s.config); }
  };
  useEffect(() => {
    const again = () => { load().catch(() => {}); };
    window.addEventListener("online", again);
    return () => window.removeEventListener("online", again);
  }, [account.id]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    load().catch((e) => setErr(e.message));
    cload<Folder[]>(`/accounts/${account.id}/folders`).then(setFolders).catch(() => {}); // the folder list only fills the "Move to folder" choices
  }, [account.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const save = async (over = false) => {
    if (cfg) {
      const bad = cfg.rules.find((r) => r.enabled && (r.conditions.some((c) => (c.op !== "exists" && !c.value.trim()) || (c.field === "header" && !HEADER_NAME.test(c.header ?? ""))) || r.actions.some((a) => (a.type === "move" || a.type === "copy" || a.type === "label" || a.type === "forward") && !a.value.trim())));
      if (bad) { setErr(t("The rule “{name}” is not finished: fill in every condition (a header's name has no spaces or colon), and choose the folder, label or address for each action.", { name: bad.name || t("(unnamed)") })); return; }
      if (cfg.vacation.enabled && !cfg.vacation.body.trim()) { setErr(t("Write the message for the out-of-office reply, or switch it off.")); return; }
    }
    setWarnings([]); setConflict(false);
    // through Nextcloud: saved only over the filters loaded here, unless the person chose to save over changes made there
    const body = st?.via === "nextcloud" && !over ? { ...cfg, version: st.nc?.version } : cfg;
    let clash = false;
    const ok = await run(async () => {
      try {
        const r = await api<{ script: string; warnings?: string[] }>(`/accounts/${account.id}/sieve`, { method: "PUT", body: json(body) });
        setWarnings(r.warnings ?? []); if (script) setScript(r.script); await load();
      } catch (e) {
        if (e instanceof Error && e.message === serverText(CHANGED)) { clash = true; setConflict(true); return; }
        throw e;
      }
    });
    if (ok && !clash) saved(st?.via === "nextcloud" ? t("Saved through Nextcloud and switched on at your mail server") : t("Saved and switched on at your mail server"));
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
  const setRoute = (route: Route) => connRun.run(async () => {
    await api(`/accounts/${account.id}/sieve/route`, { method: "PUT", body: json({ route }) });
    await load();
  });
  const enableNc = () => ncRun.run(async () => { await api(`/accounts/${account.id}/sieve/nextcloud`, { method: "POST" }); await load(); }, t("Filters are switched on in Nextcloud Mail"));
  const retry = () => ncRun.run(load);
  // a rule made from a message: added (unsaved) to the end of the list, once, and shown
  const drafted = useRef(0);
  useEffect(() => {
    if (!draft || !cfg || drafted.current === draft.n) return;
    drafted.current = draft.n;
    setCfg({ ...cfg, rules: [...cfg.rules, { ...newRule(), name: draft.name.slice(0, 80), match: draft.match, conditions: draft.conditions }] });
    requestAnimationFrame(() => document.querySelector(".filter-rules .subcard:last-of-type")?.scrollIntoView({ block: "center", behavior: "smooth" }));
  }, [draft, cfg]);
  if (!st) return note ?? <Skeleton label={t("Connecting to your mail server…")} lines={4} />;

  const route = st.route ?? "auto";
  const connForm = (
    <div className="form-grid g1">
      <Field group label={t("Reach the filters")}>
        <label className="check-row"><input type="radio" name="sieve-route" checked={route === "auto"} disabled={connRun.busy} onChange={() => setRoute("auto")} /><span>{t("Automatically")} <span className="field-hint">{t("Directly on the mail server; through Nextcloud Mail when the mail server can't be reached from here.")}</span></span></label>
        <label className="check-row"><input type="radio" name="sieve-route" checked={route === "direct"} disabled={connRun.busy} onChange={() => setRoute("direct")} /><span>{t("Only directly")}</span></label>
        <label className="check-row"><input type="radio" name="sieve-route" checked={route === "nextcloud"} disabled={connRun.busy} onChange={() => setRoute("nextcloud")} /><span>{t("Only through Nextcloud")} {st.nc?.host && <span className="field-hint">{st.nc.main === false ? t("Nextcloud Mail in {name}, this account's Nextcloud.", { name: ncName(st.nc) }) : t("Nextcloud Mail on {host}.", { host: st.nc.host })}</span>}</span></label>
      </Field>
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
      <NcHelp st={st} accountId={account.id} busy={ncRun.busy} onEnable={enableNc} onRetry={retry} />
      {ncRun.note}
      {st.nc?.state && !["ok", "unknown"].includes(st.nc.state) ? (
        <details className="manual"><summary><Icon name="chevronRight" size={14} />{t("Connection to the Sieve service")}</summary>
          <div className="stack">{connForm}<div><button className="btn" disabled={connRun.busy} onClick={saveConn}>{t("Try again")}</button></div>{connRun.note}</div>
        </details>
      ) : <>
        {connForm}
        <div><button className="btn" disabled={connRun.busy} onClick={saveConn}>{t("Try again")}</button></div>
        {connRun.note}
      </>}
    </section></div>
  );

  const setRule = (i: number, r: Rule) => setCfg({ ...cfg, rules: cfg.rules.map((x, j) => (j === i ? r : x)) });
  const move = (i: number, d: number) => { const rs = [...cfg.rules]; const [x] = rs.splice(i, 1); rs.splice(i + d, 0, x!); setCfg({ ...cfg, rules: rs }); };
  const v = cfg.vacation;
  const picks = folders.filter((f) => f.selectable);

  return (
    <div className="stack">
      <RouteLine st={st} />
      {offline && <div className="note warning icon-label"><Icon name="alert" size={16} /><span>{t("You're offline. These are your filters as they were at {time}; you can change them again once you're back online.", { time: fmtTime(new Date(offline)) })}</span></div>}
      {st.via === "nextcloud" && st.nc?.ncVacation && <div className="note warning">{t("Nextcloud Mail's own out-of-office reply is also switched on for this account. Switch one of them off, or senders may get two replies.")}</div>}
      {st.via === "nextcloud" && !!st.nc?.ncFilters && <p className="hint">{tn("Nextcloud Mail has {count} filter of its own for this account. It is kept, and runs after the rules here.", "Nextcloud Mail has {count} filters of its own for this account. They are kept, and run after the rules here.", st.nc.ncFilters)}</p>}
      {st.otherActive && (st.via === "nextcloud"
        ? <div className="note warning">{t("Your mail server's active filter script has rules that weren't made in Brevduva. Saving here replaces them with the rules below; Nextcloud Mail's own filters and out-of-office reply are kept.")}</div>
        : <div className="note warning">{tNode("Another filter script, {script}, is active on your mail server. Saving here switches it off and uses the rules below instead.", { script: <b>{st.otherActive}</b> })}</div>)}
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

      <FilterInWords accountId={account.id} folders={picks} onAdd={(r) => {
        setCfg({ ...cfg, rules: [...cfg.rules, { ...newRule(), name: r.name.slice(0, 80), match: r.match, conditions: r.conditions, actions: r.actions }] });
        requestAnimationFrame(() => document.querySelector(".filter-rules .subcard:last-of-type")?.scrollIntoView({ block: "center", behavior: "smooth" }));
      }} />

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
                {(a.type === "move" || a.type === "copy") && <select aria-label={t("Folder")} value={a.value} onChange={(e) => setRule(i, { ...r, actions: r.actions.map((x, j) => (j === k ? { ...x, value: e.target.value } : x)) })}><option value="">{t("Choose a folder…")}</option>{sortFolders(picks).map((f) => <option key={f.id} value={f.path}>{folderPath(f)}</option>)}</select>}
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
      {conflict && (
        <div className="note warning stack" role="alert">
          <span>{t("Your filters were changed in Nextcloud Mail after you opened them here. Nothing was saved.")}</span>
          <div className="row"><button className="btn" disabled={busy} onClick={() => { setConflict(false); setErr(""); run(load); }}>{t("Show the changed filters")}</button><button className="btn danger" disabled={busy} onClick={() => save(true)}>{t("Save mine over them")}</button></div>
        </div>
      )}
      {warnings.length > 0 && (
        <div className="note warning" role="status">
          {t("Your mail server saved the filters, but warns that they may not work as written:")}
          <ul>{warnings.map((w, i) => <li key={i}>{serverText(w)}</li>)}</ul>
        </div>
      )}
      {/* saved rules: switch them on (or off) and see the script; edits bring up the bar to save or discard them */}
      {!unsaved.dirty && !offline && (
        <div className="row">
          {!st.oursActive && <p className="hint full">{t("Your mail server isn't using these rules or the out-of-office reply yet.")}</p>}
          {!st.oursActive && <button className="btn primary" disabled={busy} onClick={() => save()}>{busy ? t("Saving…") : t("Switch on filters")}</button>}
          {st.oursActive && <button className="btn" disabled={busy} onClick={switchOff}>{t("Switch off…")}</button>}
          <button className="btn link" onClick={toggleScript}>{script ? t("Hide the Sieve script") : t("Show the Sieve script")}</button>
        </div>
      )}
      {script && <pre className="source card">{script}</pre>}
      <details className="manual">
        <summary><Icon name="chevronRight" size={14} />{t("Connection to the Sieve service")}<span className="field-hint summary-aside">{st.via === "nextcloud" ? t("through Nextcloud ({host})", { host: ncName(st.nc) }) : t("directly ({server})", { server: `${st.connection.host}:${st.connection.port}` })}</span></summary>
        <div className="stack">
          {connForm}
          <div><button className="btn sm" disabled={connRun.busy} onClick={saveConn}>{t("Save connection")}</button></div>
          {connRun.note}
        </div>
      </details>
      {unsaved.dirty && !offline && (
        <SaveBar busy={busy} onDiscard={() => { setCfg(base); setErr(""); setConflict(false); }} onSave={() => save()}
          saveLabel={st.oursActive ? t("Save") : t("Save and switch on")} />
      )}
    </div>
  );
}
