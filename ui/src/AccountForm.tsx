import { useEffect, useRef, useState } from "react";
import type { AccountSummary, ServerConfig, TestResult } from "@brevduva/shared";
import { presets } from "@brevduva/shared/src/presets.ts";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { Field, SECURITY_OPTIONS, SaveBar, useSaved, useUnsaved } from "./settingsKit.tsx";
import { serverText, t, tNode } from "./i18n.ts";

interface MailServer { host: string; port: number; security: ServerConfig["security"] }
interface MailPresets {
  allowCustom: boolean; suggested: string | null; user: { uid: string; email: string; name: string };
  servers: { id: string; name: string; domains: string[]; username: "email" | "local" | "uid"; imap: MailServer; smtp: MailServer; sieve?: MailServer }[];
}

const blank = (port: number, security: ServerConfig["security"]): ServerConfig => ({ host: "", port, security, username: "", password: "" });
const fromSummary = (s: AccountSummary["imap"]): ServerConfig => ({ ...s, password: "" });

/** Two fields beside each other, or (`apart`) each a row of the card. */
const Pair = ({ apart, children }: { apart?: boolean; children: React.ReactNode }) => (apart ? <>{children}</> : <div className="form-grid g2">{children}</div>);

function ServerFields({ title, help, v, set, keepPassword, children }: { title: string; help: string; v: ServerConfig; set: (s: ServerConfig) => void; keepPassword?: boolean; children?: React.ReactNode }) {
  const f = (k: keyof ServerConfig) => (e: React.ChangeEvent<HTMLInputElement | HTMLSelectElement>) =>
    set({ ...v, [k]: k === "port" ? Number(e.target.value) : e.target.value });
  const side = keepPassword ? "side" : undefined; // an account's settings: the control beside its name
  const portField = <Field label={t("Port")}><input aria-label={t("{title} port", { title })} type="number" value={v.port} onChange={f("port")} /></Field>;
  const securityField = (
    <Field label={t("Security")}>
      <select aria-label={t("{title} security", { title })} value={v.security} onChange={f("security")}>
        {SECURITY_OPTIONS.map(([v, l]) => <option key={v} value={v}>{t(l)}</option>)}
      </select>
    </Field>
  );
  return (
    <section className="card">
      <h3>{title}</h3>
      {!keepPassword && <p className="hint">{help}</p>}
      {/* an account's servers (keepPassword): the port and security are folded away, as they rarely change, unless the
          connection isn't encrypted; a new account's are entered with the server */}
      {keepPassword ? <>
        <Field className="side" label={t("Server")}><input aria-label={t("{title} server", { title })} placeholder="mail.example.com" value={v.host} onChange={f("host")} /></Field>
        <details className="manual" open={v.security === "none" || undefined}>
          <summary><Icon name="chevronRight" size={14} />{t("Port and security")}<span className="summary-aside hint">{v.port} · {t(SECURITY_OPTIONS.find(([k]) => k === v.security)?.[1] ?? v.security)}</span></summary>
          <div className="form-grid g2">{portField}{securityField}</div>
        </details>
      </> : (
        <div className="form-grid g3 servers">
          <Field label={t("Server")}><input aria-label={t("{title} server", { title })} placeholder="mail.example.com" value={v.host} onChange={f("host")} /></Field>
          {portField}{securityField}
        </div>
      )}
      <Pair apart={keepPassword}>
        <Field className={side} label={t("User name")}><input aria-label={t("{title} user name", { title })} value={v.username} onChange={f("username")} autoComplete="off" /></Field>
        <Field className={side} label={t("Password")} hint={keepPassword ? t("Leave blank to keep the current password") : undefined}>
          <input aria-label={t("{title} password", { title })} type="password" autoComplete="new-password" value={v.password} onChange={f("password")} />
        </Field>
      </Pair>
      {children}
    </section>
  );
}

export type AccountFormMode = "add" | "details" | "servers" | "edit";

/**
 * One form, four jobs:
 *  - add:      everything, for a new account
 *  - details:  the account's label and primary address
 *  - servers:  IMAP/SMTP settings (blank passwords keep the stored ones; changes must be tested before saving)
 *  - edit:     details and servers together, with one bar to save or discard them (Settings > Account and servers)
 */
export function AccountForm({ account, mode, onDone, onCancel }: {
  account?: AccountSummary; mode: AccountFormMode; onDone: (a: AccountSummary) => void; onCancel?: () => void;
}) {
  const [label, setLabel] = useState(account?.name ?? "");
  const [senderName, setSenderName] = useState("");
  const [email, setEmail] = useState(account?.email ?? "");
  const [imap, setImap] = useState<ServerConfig>(account ? fromSummary(account.imap) : blank(993, "tls"));
  const [smtp, setSmtp] = useState<ServerConfig>(account ? fromSummary(account.smtp) : blank(465, "tls"));
  const [result, setResult] = useState<TestResult | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const saved = useSaved();
  // adding: the servers are looked up from the address; entering them by hand is folded away until needed
  const [manual, setManual] = useState(false);

  // Servers an administrator set up for this installation: the user then only needs their address and password.
  const [pre, setPre] = useState<MailPresets | null>(null);
  const [pid, setPid] = useState("");
  useEffect(() => {
    if (mode !== "add") return;
    api<MailPresets>("/mail-presets").then((p) => {
      setPre(p);
      setPid(p.suggested ?? (!p.allowCustom ? p.servers[0]?.id ?? "" : ""));
      if (p.user.email) setEmail((e) => e || p.user.email);
      if (p.user.name) setSenderName((n) => n || p.user.name);
    }).catch((e) => setErr(e.message));
  }, [mode]);
  const chosen = pre?.servers.find((x) => x.id === pid);
  const loginFor = (c: MailPresets["servers"][number], mail: string) => (c.username === "uid" ? pre!.user.uid : c.username === "local" ? mail.split("@")[0]! : mail);
  useEffect(() => {
    if (!chosen) return;
    lookups.current++; setLookup(null); // an answer still on its way is not for these servers
    setImap((v) => ({ ...v, host: chosen.imap.host, port: chosen.imap.port, security: chosen.imap.security, username: loginFor(chosen, email) }));
    setSmtp((v) => ({ ...v, host: chosen.smtp.host, port: chosen.smtp.port, security: chosen.smtp.security, username: loginFor(chosen, email) }));
  }, [pid, email, pre]); // eslint-disable-line react-hooks/exhaustive-deps

  const showServers = mode !== "details";
  const showIdentity = mode !== "servers";
  // A test result only describes the settings it was run with.
  useEffect(() => setResult(null), [imap, smtp]);

  const connChanged = mode === "add" || (!!account && (["host", "port", "security", "username"] as const).some((k) => imap[k] !== account.imap[k] || smtp[k] !== account.smtp[k])) || !!imap.password || !!smtp.password;
  const tested = !!result?.imap.ok && !!result?.smtp.ok;
  const dirty = mode === "add" || label !== account?.name || email !== account?.email || connChanged;
  const canSave = !!label && !!email && (!showServers || !connChanged || tested) && dirty;
  // adding takes the address, a password and a name: the servers come from the lookup (or are entered by hand), and the
  // connection is tested on the way
  const canAdd = !!email.includes("@") && !!senderName.trim() && !!imap.password && !!imap.host && !!smtp.host && !!imap.username && !!smtp.username;
  const mailboxWillReset = (mode === "servers" || mode === "edit") && account && (imap.host.toLowerCase() !== account.imap.host.toLowerCase() || imap.username.toLowerCase() !== account.imap.username.toLowerCase());

  const preset = (k: string) => {
    const p = presets[k]; if (!p) return;
    filled.current = { ...filled.current, imap: "", smtp: "" }; // picked by hand
    setImap({ ...imap, host: p.imap[0], port: p.imap[1], security: "tls" });
    setSmtp({ ...smtp, host: p.smtp[0], port: p.smtp[1], security: p.smtp[1] === 465 ? "tls" : "starttls" });
  };
  // The servers for the address, looked up as mail apps do (the domain's autoconfig file, Thunderbird's list, its DNS records,
  // its autodiscover file, then mail servers answering at the usual names), when no server set up by the administrator
  // applies and the servers are still empty. The password is not sent anywhere for this.
  const [lookup, setLookup] = useState<{ state: "busy" | "found" | "none" | "error"; text: string } | null>(null);
  // What a lookup or the address filled in, which goes when the address changes: it was for the address before. The count
  // tells a late answer from the latest one.
  const filled = useRef({ user: "", imap: "", smtp: "" });
  const lookups = useRef(0);
  const changeEmail = (mail: string) => {
    setEmail(mail);
    if (mode !== "add" || chosen || mail === email) return;
    lookups.current++; setLookup(null);
    const was = filled.current;
    filled.current = { user: "", imap: "", smtp: "" };
    // servers and user names entered by hand stay
    const without = (v: ServerConfig, host: string, empty: ServerConfig): ServerConfig => ({
      ...v,
      ...(host && v.host === host ? { host: "", port: empty.port, security: empty.security } : {}),
      ...(was.user && v.username === was.user ? { username: "" } : {}),
    });
    setImap((v) => without(v, was.imap, blank(993, "tls")));
    setSmtp((v) => without(v, was.smtp, blank(465, "tls")));
  };
  const lookUp = async (mail = email, force = false) => {
    if (mode !== "add" || chosen || !mail.includes("@") || (pre && !pre.allowCustom)) return;
    if (!force && imap.host) return;
    const mine = ++lookups.current;
    setLookup({ state: "busy", text: t("Looking up the mail servers for {domain}…", { domain: mail.split("@").pop() }) });
    try {
      const r = await api<{ domain: string; found: null | { source: string; from: string; name?: string; username: "email" | "local"; imap: { host: string; port: number; security: ServerConfig["security"] }; smtp: { host: string; port: number; security: ServerConfig["security"] } } }>(`/mail-presets/lookup?email=${encodeURIComponent(mail)}`);
      if (mine !== lookups.current) return;
      if (!r.found) { setManual(true); setLookup({ state: "none", text: t("No published settings for {domain}. Choose a provider or enter the servers below; your mail provider's help pages list them.", { domain: r.domain }) }); return; }
      const f = r.found, login = f.username === "local" ? mail.split("@")[0]! : mail;
      filled.current = { user: login, imap: f.imap.host, smtp: f.smtp.host };
      setImap((v) => ({ ...v, host: f.imap.host, port: f.imap.port, security: f.imap.security, username: login }));
      setSmtp((v) => ({ ...v, host: f.smtp.host, port: f.smtp.port, security: f.smtp.security, username: login }));
      const where = t("{imap} and {smtp}", { imap: `${f.imap.host}:${f.imap.port}`, smtp: `${f.smtp.host}:${f.smtp.port}` });
      if (f.imap.security === "none" || f.smtp.security === "none") {
        // unencrypted: the password would cross the network readable. Never taken silently: shown, with a warning.
        setManual(true);
        setLookup({ state: "none", text: t("The servers found for {domain} ({where}) don't encrypt the connection, so your password would cross the network readable. Check them below, or choose encrypted servers, before adding the account.", { domain: r.domain, where }) });
        return;
      }
      if (f.source === "guess") {
        // nothing published: hosts that answered as mail servers. Shown, to be checked.
        setManual(true);
        setLookup({ state: "found", text: t("No published settings for {domain}, but mail servers answered at {where}. Check them below before adding the account.", { domain: r.domain, where }) });
        return;
      }
      if (f.source === "srv-elsewhere") {
        // the DNS records name servers outside the domain, which anyone who can change DNS answers could do. Shown, to be checked.
        setManual(true);
        setLookup({ state: "found", text: t("The DNS records of {domain} point to servers elsewhere ({where}). Check them below before adding the account.", { domain: r.domain, where }) });
        return;
      }
      if (f.source === "autodiscover-elsewhere") {
        // the settings came from a host outside the domain that a plain-http redirect or a DNS record named. Shown, to be checked.
        setManual(true);
        setLookup({ state: "found", text: t("{domain} sent the settings lookup to {host}, outside the domain, which named the servers {where}. Check them below before adding the account.", { domain: r.domain, host: f.from, where }) });
        return;
      }
      const from = f.source === "autoconfig" ? t("its own settings file ({file})", { file: f.from })
        : f.source === "srv" ? t("its DNS records")
        : f.source === "autodiscover" ? t("its Microsoft autodiscover file ({file})", { file: f.from })
        : f.from ? serverText(f.from) : t("Thunderbird's list of mail providers");
      setLookup({ state: "found", text: f.name ? t("Found the servers for {name} ({where}) in {from}.", { name: f.name, where, from }) : t("Found the servers ({where}) in {from}.", { where, from }) });
    } catch (e: any) { if (mine !== lookups.current) return; setManual(true); setLookup({ state: "error", text: e.message }); }
  };
  const autofill = () => {
    if (mode !== "add" || chosen) return;
    if (!filled.current.user) filled.current.user = email;
    setImap((s) => ({ ...s, username: s.username || email }));
    setSmtp((s) => ({ ...s, username: s.username || email, password: s.password || imap.password }));
    void lookUp();
  };
  const reset = () => {
    if (!account) return;
    setLabel(account.name); setEmail(account.email); setImap(fromSummary(account.imap)); setSmtp(fromSummary(account.smtp)); setResult(null); setErr("");
  };
  const run = async (fn: () => Promise<void>) => { setBusy(true); setErr(""); try { await fn(); } catch (e: any) { setErr(e.message); } setBusy(false); };
  // leaving with edits asks first (Settings > confirmDiscard)
  useUnsaved(mode === "add" ? !!imap.password : dirty,
    mode === "add" ? t("the new account") : mode === "details" ? t("the account details") : mode === "servers" ? t("the server settings") : t("the account settings"),
    mode === "add" ? t("You started adding an account but haven't added it.") : t("You changed them but haven't saved them."));

  const test = () => run(async () => setResult(await api<TestResult>("/accounts/test", { method: "POST", body: JSON.stringify({ accountId: account?.id, imap, smtp }) })));
  const save = () => run(async () => {
    if (mode === "add") {
      // test first (unless just done): only an account whose servers both answer is added
      let r = tested ? result! : null;
      if (!r) { r = await api<TestResult>("/accounts/test", { method: "POST", body: JSON.stringify({ imap, smtp }) }); setResult(r); }
      if (!r.imap.ok || !r.smtp.ok) { if (!chosen) setManual(true); return; }
      const a = await api<AccountSummary>("/accounts", { method: "POST", body: JSON.stringify({ name: label.trim() || email, senderName, email, imap, smtp }) });
      await api(`/accounts/${a.id}/sync`, { method: "POST" });
      onDone(a);
    } else {
      const a = await api<AccountSummary>(`/accounts/${account!.id}`, { method: "PATCH", body: JSON.stringify({
        name: label, email,
        imap: showServers ? imap : fromSummary(account!.imap), smtp: showServers ? smtp : fromSummary(account!.smtp),
      }) });
      const detailsChanged = label !== account!.name || email !== account!.email;
      saved(mode === "servers" || (mode === "edit" && !detailsChanged) ? t("Server settings saved") : mode === "edit" && connChanged ? t("Account saved") : t("Account details saved")); setResult(null); setImap((s) => ({ ...s, password: "" })); setSmtp((s) => ({ ...s, password: "" }));
      onDone(a);
    }
  });

  const password = (
    <input aria-label={t("Mail password")} type="password" autoComplete="new-password" value={imap.password}
      onChange={(e) => { setImap({ ...imap, password: e.target.value }); setSmtp({ ...smtp, password: e.target.value }); }} />
  );
  const providerPick = mode === "add" && !chosen && (
    <Field label={t("Start from a provider")}>
      <select aria-label={t("Provider preset")} onChange={(e) => preset(e.target.value)} defaultValue="">
        <option value="" disabled>{t("Choose a provider to fill in the servers…")}</option>
        {Object.keys(presets).map((k) => <option key={k}>{k}</option>)}
      </select>
    </Field>
  );
  const servers = showServers && !chosen && (
    <>
      <ServerFields title={t("Incoming mail (IMAP)")} help={t("Where your mail is read from.")} v={imap} set={setImap} keepPassword={mode !== "add"} />
      <ServerFields title={t("Outgoing mail (SMTP)")} help={t("Where your mail is sent through.")} v={smtp} set={setSmtp} keepPassword={mode !== "add"}>
        {/* with changes, it is in the bar that saves them */}
        {mode !== "add" && !dirty && (
          <div className="set-row">
            <span className="field-hint">{t("Checks that both servers answer and take the sign-in above.")}</span>
            <button className="btn" type="button" disabled={busy} onClick={test}>{busy ? t("Working…") : t("Test connection")}</button>
          </div>
        )}
      </ServerFields>
    </>
  );
  const results = result && (
    <>
      <div className={`note ${result.imap.ok ? "success" : "error"}`}>
        <b>{t("Incoming (IMAP)")}</b> {result.imap.ok ? t("connected") : t("failed: {error}", { error: serverText(result.imap.error) })}
        {result.imap.capabilities && <div className="chips">{Object.entries(result.imap.capabilities).map(([k, v]) => <span key={k} className={`chip${v ? " on" : ""}`}>{k.toUpperCase()}{v ? "" : " ✕"}</span>)}</div>}
      </div>
      <div className={`note ${result.smtp.ok ? "success" : "error"}`}><b>{t("Outgoing (SMTP)")}</b> {result.smtp.ok ? t("connected") : t("failed: {error}", { error: serverText(result.smtp.error) })}</div>
    </>
  );

  if (mode === "add") return (
    <div className="stack">
      {!!pre?.servers.length && (
        <Field label={t("Mail servers")}>
          <select aria-label={t("Mail servers")} value={pid} onChange={(e) => setPid(e.target.value)}>
            {pre.allowCustom && <option value="">{t("Other (enter the servers myself)")}</option>}
            {pre.servers.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}
          </select>
        </Field>
      )}
      <section className="card">
        <h3>{chosen ? chosen.name : t("Your account")}</h3>
        {chosen && <p className="hint">{tNode("The mail servers are set up for you. Sign in as {user}.", { user: <b>{imap.username || "…"}</b> })}</p>}
        <Field className="side" label={t("Email address")} hint={t("Becomes your first sender address.")}>
          <input aria-label={t("Email address")} type="email" placeholder={t("name@example.com")} value={email} onChange={(e) => changeEmail(e.target.value)} onBlur={autofill} />
        </Field>
        <Field className="side" label={t("Password")}>{password}</Field>
        <div className="form-grid g2">
          <Field label={t("Your name")} hint={t("What recipients see when you send mail. You can add more sender addresses later.")}>
            <input aria-label={t("Your name")} placeholder={t("Alex Example")} value={senderName} onChange={(e) => setSenderName(e.target.value)} />
          </Field>
          <Field label={t("Account name")} hint={t("Only for you, e.g. “Work”. Left empty, the address is used.")}>
            <input aria-label={t("Account name")} placeholder={t("Work")} value={label} onChange={(e) => setLabel(e.target.value)} />
          </Field>
        </div>
        {!chosen && lookup && (
          <div className={`lookup-line ${lookup.state}`} role="status">
            <Icon name={lookup.state === "found" ? "check" : lookup.state === "busy" ? "refresh" : "info"} size={14} />
            <span>{lookup.text}</span>
            {lookup.state === "found" && !manual && <button className="btn sm" type="button" onClick={() => setManual(true)}>{t("Check or change")}</button>}
          </div>
        )}
      </section>
      {!chosen && (pre?.allowCustom ?? true) && (
        <details className="manual" open={manual} onToggle={(e) => setManual((e.target as HTMLDetailsElement).open)}>
          <summary><Icon name="chevronRight" size={14} />{t("Set up servers manually")}</summary>
          {manual && (
            <div className="stack">
              <div className="row bottom">
                <div className="grow">{providerPick}</div>
                <button className="btn" type="button" disabled={lookup?.state === "busy" || !email.includes("@")} onClick={() => lookUp(email, true)}>{t("Look up the servers")}</button>
              </div>
              {servers}
              <div><button className="btn" disabled={busy} onClick={test}>{busy ? t("Working…") : t("Test connection")}</button></div>
            </div>
          )}
        </details>
      )}
      <div className="row">
        <button className="btn primary" disabled={busy || !canAdd} onClick={save}>{busy ? t("Connecting…") : t("Add account")}</button>
        {onCancel && <button className="btn" disabled={busy} onClick={onCancel}>{t("Cancel")}</button>}
        {!canAdd && email.includes("@") && !imap.host && lookup?.state !== "busy" && <span className="hint">{t("Enter the servers under Set up servers manually.")}</span>}
      </div>
      {results}
      {err && <div className="note error" role="alert">{err}</div>}
    </div>
  );

  return (
    <div className="stack">
      {showIdentity && (
        <section className="card">
          <h3>{t("Account")}</h3>
            <Field className="side" label={t("Account name")} hint={t("Only for you: how this account is labelled in the sidebar and in settings, e.g. “Work”.")}>
              <input aria-label={t("Account name")} placeholder={t("Work")} value={label} onChange={(e) => setLabel(e.target.value)} />
            </Field>
          <Field className="side" label={t("Email address")} hint={t("The address you log in with. A matching sender address is updated too.")}>
            <input aria-label={t("Email address")} type="email" placeholder={t("name@example.com")} value={email} onChange={(e) => setEmail(e.target.value)} />
          </Field>
        </section>
      )}
      {servers}
      {mailboxWillReset && (
        <div className="note warning">
          {t("You changed the IMAP server or login. This account's local mail index will be rebuilt from the new mailbox. Mail on the servers is not touched.")}
        </div>
      )}
      {/* nothing to save, nothing shown (but testing the servers); changes bring up the bar to save or discard them */}
      {dirty ? (
        <SaveBar busy={busy} canSave={canSave} onDiscard={reset} onSave={save}
          text={showServers && connChanged && !tested ? t("Test the new connection settings, then save") : t("You have unsaved changes")}>
          {showServers && <button type="button" className="btn" disabled={busy} onClick={test}>{t("Test connection")}</button>}
        </SaveBar>
      ) : null}
      {results}
      {err && <div className="note error" role="alert">{err}</div>}
    </div>
  );
}
