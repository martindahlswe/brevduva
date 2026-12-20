import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { ncName, ncOfAccount, refreshNc, setNc, useNc, type NcConn, type NcState } from "./nc.ts";
import { Icon } from "./icons.tsx";
import { useDialog, useToast } from "./ui.tsx";
import { desktop } from "./embed.ts";
import { Field, useRun } from "./settingsKit.tsx";
import { t, tNode } from "./i18n.ts";
import { usePref } from "./prefs.ts";

/** Sign in to a Nextcloud with its login flow (or an app password typed in): the main one, one connected before, or a new one. */
type Target = { id?: string; url?: string };
function useSignIn(onDone: (id: string | undefined) => void) {
  const [busy, setBusy] = useState(false), [err, setErr] = useState(""), [waiting, setWaiting] = useState(false);
  const timer = useRef<ReturnType<typeof setInterval> | undefined>(undefined);
  useEffect(() => () => clearInterval(timer.current), []);
  const start = async (target: Target) => {
    setErr(""); setBusy(true);
    try {
      const { id, loginUrl } = await api<{ id: string; loginUrl: string }>("/nextcloud/connect", { method: "POST", body: JSON.stringify(target) });
      window.open(loginUrl, "_blank", "noopener");
      setWaiting(true);
      let tries = 0;
      clearInterval(timer.current);
      timer.current = setInterval(async () => {
        if (++tries > 600) { clearInterval(timer.current); setWaiting(false); setErr(t("The sign-in took too long. Try again.")); return; }
        try { const r = await api<{ connected: boolean; id?: string }>("/nextcloud/connect/poll", { method: "POST", body: JSON.stringify({ id }) }); if (r.connected) { clearInterval(timer.current); setWaiting(false); await refreshNc(); onDone(r.id); } }
        catch (e: any) { clearInterval(timer.current); setWaiting(false); setErr(e.message); }
      }, 2000);
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const withPassword = async (target: Target, username: string, password: string) => {
    setErr(""); setBusy(true);
    try { const r = await api<{ id?: string } | undefined>("/nextcloud/connect-password", { method: "POST", body: JSON.stringify({ ...target, username, password }) }); await refreshNc(); onDone(r?.id); return true; }
    catch (e: any) { setErr(e.message); return false; }
    finally { setBusy(false); }
  };
  const cancel = () => { clearInterval(timer.current); setWaiting(false); };
  return { busy, err, setErr, waiting, start, withPassword, cancel };
}

/** The sign-in button, what to do in the browser while it waits, and the app password form. */
function SignIn({ s, target, label }: { s: ReturnType<typeof useSignIn>; target: Target; label: string }) {
  const [user, setUser] = useState(""), [pw, setPw] = useState("");
  return (
    <>
      <div className="row"><button className="btn primary" disabled={s.busy || s.waiting} onClick={() => s.start(target)}><Icon name="cloud" size={16} /> {s.waiting ? t("Waiting for you to approve in Nextcloud…") : label}</button></div>
      {s.waiting && <p className="hint">{desktop
        ? tNode("Nextcloud opened in your web browser. Sign in there if asked and choose {grant}, then come back here.", { grant: <b>{t("Grant access")}</b> })
        : tNode("A Nextcloud tab opened. Sign in there if asked and choose {grant}. If no tab opened, allow pop-ups for this site and try again.", { grant: <b>{t("Grant access")}</b> })}</p>}
      <details className="manual">
        <summary><Icon name="chevronRight" size={14} />{t("Or enter an app password yourself")}</summary>
        <form className="form-grid g2" onSubmit={async (e) => { e.preventDefault(); if (await s.withPassword(target, user, pw)) setPw(""); }}>
          <Field label={t("User name")}><input value={user} onChange={(e) => setUser(e.target.value)} autoComplete="off" /></Field>
          <Field label={t("App password")}><input type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="new-password" /></Field>
          <div><button className="btn" disabled={s.busy || !user || !pw}>{t("Connect")}</button></div>
        </form>
      </details>
    </>
  );
}

/**
 * Settings > Nextcloud: the connections (made with Nextcloud's login flow), and what Brevduva uses them for. One card a
 * Nextcloud: with one, its address, how it is connected and one way to end it; with more, each has a card of its own and
 * the main one carries its address. Talk's app choice sits with Talk under Used for.
 */
export function NextcloudSettings({ accounts, onCalendars, talk }: { accounts: AccountSummary[]; onCalendars: () => void; talk: React.ReactNode }) {
  const [showStatus, setShowStatus] = usePref("ncStatus");
  const nc = useNc();
  const [adding, setAdding] = useState(false);
  const many = nc.connections.length > 1;
  const addButton = nc.connected && !adding && (
    <div className="row"><button className={`btn${many ? "" : " ghost"}`} onClick={() => setAdding(true)}><Icon name="plus" size={16} /> {t("Add another Nextcloud…")}</button></div>
  );
  const add = adding && <AddNextcloud accounts={accounts} onClose={() => setAdding(false)} />;

  return (
    <div className="stack">
      {!many && (desktop || nc.available) && <OneNextcloud />}
      {many && nc.connections.map((c) => <ConnectionCard key={c.id} c={c} accounts={accounts} />)}
      {/* one place whatever the count, so adding the second one keeps its card through the change to the list */}
      {addButton}{add}
      {nc.available ? <section className="card">
        <h3>{t("Used for")}</h3>
        <dl className="used-for">
          <dt><Icon name="paperclip" size={16} /> {t("Files")}</dt><dd>{t("Attach a file from Nextcloud, or save an attachment to it.")}</dd>
          <dt><Icon name="calendar" size={16} /> {t("Calendars and contacts")}</dt>
          <dd>{t("Your Nextcloud calendars next to your mail and for invitations, and your contacts as recipient suggestions (and “Add to contacts”).")}{" "}
            <button className="btn link inline" onClick={onCalendars}>{t("Choose calendars and address books")}</button></dd>
          <dt><Icon name="video" size={16} /> Talk</dt>
          <dd>{t("Join meeting links in mail and invitations, sharing a mail to a conversation, and Message in Talk for people on your Nextcloud.")}
            {talk && <div className="nc-talk">{talk}</div>}</dd>
        </dl>
        <label className="check-row">
          <input type="checkbox" checked={showStatus} onChange={(e) => setShowStatus(e.target.checked)} />
          <span><b>{t("Show people's status from Nextcloud")}</b>
            <span className="field-hint">{t("A dot on the picture of people who have an account on your Nextcloud (online, away, do not disturb), and their status message on their contact card. Their own Nextcloud settings decide what you see.")}</span></span>
        </label>
        {many && <p className="hint">{t("Each mail account uses one Nextcloud for Files, Talk and “Add to contacts”: the main one, unless you choose another under the account's Account and servers. Calendars and contacts come from every Nextcloud.")}</p>}
      </section> : talk && <section className="card"><h3>Nextcloud Talk</h3>{talk}</section>}
    </div>
  );
}

/**
 * The one Nextcloud: its address (entered here in the desktop app, which has no administrator to set it up), how it is
 * connected, and one way to end it. Connected, that is Disconnect (the address stays, to connect again); not connected,
 * the address can be changed or removed.
 */
function OneNextcloud() {
  const nc = useNc();
  const toast = useToast();
  const dialog = useDialog();
  const main = useSignIn(() => toast({ kind: "success", message: t("Connected to Nextcloud") }));
  const off = useRun();
  const address = useAddress();
  const revoked = nc.connected && nc.valid === false;
  const disconnect = async () => {
    if (!(await dialog.confirm({ title: t("Disconnect from Nextcloud?"), message: t("Attaching from Files, saving to Files, and your Nextcloud calendars and contacts stop until you connect again. Brevduva gives its app password back."), confirmLabel: t("Disconnect"), danger: true }))) return;
    await off.run(async () => { await api("/nextcloud", { method: "DELETE" }); await refreshNc(); }, t("Disconnected from Nextcloud"));
  };
  // no address yet (or changing it): what a Nextcloud is for, and where it is
  if (!nc.available || address.editing) return (
    <section className="card">
      <h3>{t("Your Nextcloud")}</h3>
      <p className="hint">
        {t("Optional. With a Nextcloud you can attach files from it, save attachments to it, get recipient suggestions from your Nextcloud contacts, and have calendar invitations added to your Nextcloud calendar. Enter the address you open Nextcloud at.")}
      </p>
      {address.form}
    </section>
  );
  return (
    <section className="card">
      <div className="nc-conn-head">
        <div className="shrink">
          <h3>{t("Your Nextcloud")}</h3>
          <div className="hint sm nc-conn-host">{nc.baseUrl}</div>
        </div>
        {nc.connected && (revoked ? <span className="chip warn">{t("Needs reconnecting")}</span> : <span className="chip ok">{t("Connected as {user}", { user: nc.user })}</span>)}
      </div>
      {nc.connected && !revoked && <p className="hint">{t("Nextcloud gives Brevduva an app password, not your own, and you can revoke it any time under Nextcloud settings → Security.")}</p>}
      {revoked && <div className="note warning">{t("Nextcloud no longer accepts Brevduva's app password (it was probably revoked in Nextcloud). Files, and your Nextcloud calendars and contacts, stop working until you connect again.")}</div>}
      {(!nc.connected || revoked) && <SignIn s={main} target={{}} label={revoked ? t("Reconnect to Nextcloud") : t("Connect to Nextcloud")} />}
      <div className="row">
        {nc.connected
          ? <button className="btn danger" disabled={off.busy} onClick={disconnect}>{t("Disconnect…")}</button>
          : desktop && <>
            {address.changeButton}
            <button className="btn" disabled={address.busy} onClick={address.remove}>{t("Remove address")}</button>
          </>}
      </div>
      {main.err && <div className="note error" role="alert">{main.err}</div>}
      {address.err}
      {off.note}
    </section>
  );
}

/** A mail account's name, and its address when that differs. */
const accountLabel = (a: AccountSummary) => (a.name && a.name !== a.email ? a.name : a.email);

/** One Nextcloud, when there are several: its name, address and user, the mail accounts that use it, and what can be done. */
function ConnectionCard({ c, accounts }: { c: NcConn; accounts: AccountSummary[] }) {
  const nc = useNc();
  const toast = useToast();
  const dialog = useDialog();
  const off = useRun();
  const again = useSignIn(() => toast({ kind: "success", message: t("Connected to {name}", { name: ncName(c) }) }));
  const address = useAddress(true);
  const revoked = c.valid === false;
  const users = accounts.filter((a) => ncOfAccount(nc, a.id)?.id === c.id);
  const change = (body: { label?: string; main?: boolean }, ok: string) => off.run(async () => setNc(await api<NcState>(`/nextcloud/connections/${encodeURIComponent(c.id)}`, { method: "PATCH", body: JSON.stringify(body) })), ok);
  const rename = async () => {
    const label = await dialog.prompt({ title: t("Rename {name}", { name: ncName(c) }), label: t("Name"), message: t("The name is shown where you choose a Nextcloud, and on its calendars and address books."), initial: c.label || ncName(c), confirmLabel: t("Rename") });
    if (label != null && label !== c.label) await change({ label }, t("Renamed"));
  };
  const disconnect = async () => {
    const message = c.main
      ? t("Brevduva gives its app password back. Its calendars and contacts go from Brevduva, and accounts that used it use {next} instead, which becomes the main Nextcloud.", { next: ncName(nc.connections.find((x) => !x.main)!) })
      : t("Brevduva gives its app password back. Its calendars and contacts go from Brevduva, and accounts that used it use the main Nextcloud instead.");
    if (!(await dialog.confirm({ title: t("Disconnect from {name}?", { name: ncName(c) }), message, confirmLabel: t("Disconnect"), danger: true }))) return;
    await off.run(async () => { await api(`/nextcloud?nc=${encodeURIComponent(c.id)}`, { method: "DELETE" }); await refreshNc(); }, t("Disconnected from {name}", { name: ncName(c) }));
  };
  return (
    <section className="card nc-conn">
      <div className="nc-conn-head">
        <div className="shrink">
          <h3 className="icon-label">{ncName(c)} {c.main && <span className="chip on">{t("Main|nextcloud")}</span>}</h3>
          <div className="hint sm nc-conn-host">{c.host}</div>
        </div>
        {revoked ? <span className="chip warn">{t("Needs reconnecting")}</span> : <span className="chip ok">{t("Connected as {user}", { user: c.user })}</span>}
      </div>
      {revoked && <div className="note warning">{t("This Nextcloud no longer accepts Brevduva's app password (it was probably revoked there). What uses it stops working until you connect again.")}</div>}
      <dl className="used-for">
        <dt><Icon name="mail" size={16} /> {t("Mail accounts")}</dt>
        <dd>{users.length ? <span className="chips nc-conn-accounts">{users.map((a) => <span key={a.id} className="chip">{accountLabel(a)}</span>)}</span> : <span className="hint">{t("None yet: choose it under an account's Account and servers.")}</span>}</dd>
      </dl>
      {revoked && <SignIn s={again} target={{ id: c.id }} label={t("Reconnect")} />}
      {address.editing && address.form}
      <div className="row">
        <button className="btn sm" disabled={off.busy} aria-label={t("Rename {name}…", { name: ncName(c) })} onClick={rename}>{t("Rename…")}</button>
        {c.main && desktop && !address.editing && address.changeButton}
        {!c.main && <button className="btn sm" disabled={off.busy} onClick={() => change({ main: true }, t("{name} is now your main Nextcloud", { name: ncName(c) }))}>{t("Make main")}</button>}
        <button className="btn sm danger" disabled={off.busy} onClick={disconnect}>{t("Disconnect…")}</button>
      </div>
      {again.err && <div className="note error" role="alert">{again.err}</div>}
      {address.err}
      {off.note}
    </section>
  );
}

/** The domain of an address, and whether a Nextcloud's host is on it ("cloud.example.com" for "me@example.com"). */
const domainOf = (email: string) => email.split("@")[1]?.toLowerCase() ?? "";
export const onDomain = (host: string, email: string) => { const d = domainOf(email), h = host.toLowerCase().split(":")[0]!; return !!d && (h === d || h.endsWith(`.${d}`)); };

/** Adding another Nextcloud: its address, the sign-in, then its name and which mail accounts use it. */
function AddNextcloud({ accounts, onClose }: { accounts: AccountSummary[]; onClose: () => void }) {
  const nc = useNc();
  const toast = useToast();
  const [url, setUrl] = useState("");
  const [made, setMade] = useState<string | null>(null);
  const s = useSignIn((id) => setMade(id ?? null));
  const conn = nc.connections.find((c) => c.id === made);
  // first the address; the sign-in starts from it
  if (!conn) return (
    <section className="card">
      <h3>{t("Add another Nextcloud")}</h3>
      <p className="hint">{t("Enter the address you open it at. You approve the sign-in in your web browser, as for your first Nextcloud.")}</p>
      <form className="row" onSubmit={(e) => { e.preventDefault(); s.start({ url: url.trim() }); }}>
        <input className="grow" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://cloud.example.com" aria-label={t("Nextcloud address")} autoFocus spellCheck={false} autoCapitalize="off" disabled={s.waiting} />
        <button className="btn primary" disabled={s.busy || s.waiting || !url.trim()}>{s.busy ? t("Checking…") : s.waiting ? t("Waiting…") : t("Continue")}</button>
        <button type="button" className="btn" onClick={() => { s.cancel(); onClose(); }}>{t("Cancel")}</button>
      </form>
      {s.waiting && <p className="hint">{desktop
        ? tNode("Nextcloud opened in your web browser. Sign in there if asked and choose {grant}, then come back here.", { grant: <b>{t("Grant access")}</b> })
        : tNode("A Nextcloud tab opened. Sign in there if asked and choose {grant}. If no tab opened, allow pop-ups for this site and try again.", { grant: <b>{t("Grant access")}</b> })}</p>}
      {url.trim() && !s.waiting && <AppPasswordFor s={s} url={url.trim()} />}
      {s.err && <div className="note error" role="alert">{s.err}</div>}
    </section>
  );
  return <AddAccounts conn={conn} accounts={accounts} onDone={() => { toast({ kind: "success", message: t("Connected to {name}", { name: ncName(conn) }) }); onClose(); }} />;
}

/** The app password form for a new Nextcloud (instead of the browser sign-in). */
function AppPasswordFor({ s, url }: { s: ReturnType<typeof useSignIn>; url: string }) {
  const [user, setUser] = useState(""), [pw, setPw] = useState("");
  return (
    <details className="manual">
      <summary><Icon name="chevronRight" size={14} />{t("Or enter an app password yourself")}</summary>
      <form className="form-grid g2" onSubmit={async (e) => { e.preventDefault(); if (await s.withPassword({ url }, user, pw)) setPw(""); }}>
        <Field label={t("User name")}><input value={user} onChange={(e) => setUser(e.target.value)} autoComplete="off" /></Field>
        <Field label={t("App password")}><input type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="new-password" /></Field>
        <div><button className="btn" disabled={s.busy || !user || !pw}>{t("Connect")}</button></div>
      </form>
    </details>
  );
}

/** Once connected: what to call it, and the mail accounts that use it (those on its domain ticked to begin with). */
function AddAccounts({ conn, accounts, onDone }: { conn: NcConn; accounts: AccountSummary[]; onDone: () => void }) {
  const nc = useNc();
  const off = useRun();
  const [label, setLabel] = useState(ncName(conn));
  const [picked, setPicked] = useState(() => new Set(accounts.filter((a) => onDomain(conn.host, a.email)).map((a) => a.id)));
  const toggle = (id: string) => setPicked((p) => { const n = new Set(p); if (n.has(id)) n.delete(id); else n.add(id); return n; });
  const done = () => off.run(async () => {
    if (label.trim() !== conn.label) await api(`/nextcloud/connections/${encodeURIComponent(conn.id)}`, { method: "PATCH", body: JSON.stringify({ label: label.trim() }) });
    for (const id of picked) await api(`/nextcloud/accounts/${encodeURIComponent(id)}`, { method: "PUT", body: JSON.stringify({ nextcloud: conn.id }) });
    await refreshNc();
    onDone();
  });
  return (
    <section className="card">
      <h3 className="icon-label"><Icon name="check" size={16} /> {t("Connected to {host} as {user}", { host: conn.host, user: conn.user })}</h3>
      <div className="form-grid g2">
        <Field label={t("Name")}><input value={label} onChange={(e) => setLabel(e.target.value)} placeholder={conn.host} /></Field>
      </div>
      {accounts.length > 0 && <>
        <p className="nc-add-q"><b>{t("Which mail accounts should use it for Files, Talk and “Add to contacts”?")}</b></p>
        <div className="stack nc-add-accounts">
          {accounts.map((a) => {
            const now = ncOfAccount(nc, a.id);
            return (
              <label key={a.id} className="check-row">
                <input type="checkbox" checked={picked.has(a.id)} onChange={() => toggle(a.id)} />
                <span className="nc-add-account">
                  <span>{accountLabel(a)}{a.name && a.name !== a.email && <span className="hint"> · {a.email}</span>}</span>
                  {onDomain(conn.host, a.email) ? <span className="chip on">{t("Same domain")}</span>
                    : now ? <span className="hint sm">{t("Uses {name} now", { name: ncName(now) })}</span> : null}
                </span>
              </label>
            );
          })}
        </div>
      </>}
      <p className="hint">{tNode("Its calendars and address books are added under Calendars and contacts, named {name}.", { name: <b>{label.trim() || conn.host}</b> })}</p>
      <div className="row"><button className="btn primary" disabled={off.busy} onClick={done}>{t("Done")}</button></div>
      {off.note}
    </section>
  );
}

/**
 * Settings > a mail account > Account and servers: the Nextcloud it uses for Files, Talk and "Add to contacts". Shown only
 * with two or more Nextclouds; a Nextcloud on the account's own domain is suggested while the account uses the main one.
 */
export function AccountNextcloud({ account }: { account: AccountSummary }) {
  const nc = useNc();
  const off = useRun();
  if (nc.connections.length < 2) return null;
  const main = nc.connections.find((c) => c.main) ?? nc.connections[0]!;
  const set = nc.accounts[account.id];
  const value = set === "none" ? "none" : nc.connections.some((c) => c.id === set) ? set! : main.id;
  const suggest = !set && !onDomain(main.host, account.email) ? nc.connections.find((c) => !c.main && onDomain(c.host, account.email)) : undefined;
  const choose = (v: string) => off.run(async () => setNc(await api<NcState>(`/nextcloud/accounts/${encodeURIComponent(account.id)}`, { method: "PUT", body: JSON.stringify({ nextcloud: v }) })), t("Saved"));
  const name = (c: NcConn) => `${ncName(c)} · ${c.host}`;
  return (
    <section className="card">
      <h3 className="icon-label"><Icon name="cloud" size={16} /> Nextcloud</h3>
      <Field label={t("Uses")} hint={t("Attaching from Nextcloud, saving attachments, Talk and “Add to contacts” use this one when you work in this account.")}>
        <select className="w-auto" value={value} disabled={off.busy} onChange={(e) => choose(e.target.value)}>
          <option value={main.id}>{t("{name} (main)", { name: name(main) })}</option>
          {nc.connections.filter((c) => c.id !== main.id).map((c) => <option key={c.id} value={c.id}>{name(c)}</option>)}
          <option value="none">{t("None")}</option>
        </select>
      </Field>
      {suggest && (
        <div className="note nc-suggest">
          <span className="grow">{tNode("{name} is on the same domain as {address}.", { name: <b>{ncName(suggest)}</b>, address: <b>{account.email}</b> })}</span>
          <button className="btn sm primary" disabled={off.busy} onClick={() => choose(suggest.id)}>{t("Use it")}</button>
        </div>
      )}
      {off.note}
    </section>
  );
}

/**
 * The main Nextcloud's address, which the desktop app's user enters (there is no administrator to set it up): the form to
 * enter or change it, and removing it. Changing or removing it ends the connection made to the old one (its app password
 * is given back).
 */
function useAddress(compact = false) {
  const nc = useNc();
  const toast = useToast();
  const dialog = useDialog();
  const [url, setUrl] = useState(""), [editing, setEditing] = useState(false), [busy, setBusy] = useState(false), [msg, setMsg] = useState("");
  const save = async () => {
    setMsg(""); setBusy(true);
    try {
      const r = await api<{ url: string; name: string }>("/desktop/nextcloud", { method: "PUT", body: JSON.stringify({ url }) });
      setEditing(false); setUrl(""); await refreshNc();
      toast({ kind: "success", message: t("Found {name} at {url}. Now connect to it below.", { name: r.name, url: r.url }) });
    } catch (e: any) { setMsg(e.message); }
    setBusy(false);
  };
  const remove = async () => {
    if (nc.connected && !(await dialog.confirm({ title: t("Remove your Nextcloud?"), message: t("Brevduva disconnects from it: attaching from Files, saving to Files and contact suggestions stop until you connect again."), confirmLabel: t("Remove"), danger: true }))) return;
    setMsg(""); setBusy(true);
    try { await api("/desktop/nextcloud", { method: "DELETE" }); await refreshNc(); } catch (e: any) { setMsg(e.message); }
    setBusy(false);
  };
  const form = (
    <form className="row" onSubmit={(e) => { e.preventDefault(); save(); }}>
      <input className="grow" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://cloud.example.com" aria-label={t("Nextcloud address")} autoFocus={editing} spellCheck={false} autoCapitalize="off" />
      <button className="btn primary" disabled={busy || !url.trim()}>{busy ? t("Checking…") : t("Continue")}</button>
      {editing && <button type="button" className="btn" onClick={() => { setEditing(false); setMsg(""); }}>{t("Cancel")}</button>}
    </form>
  );
  const changeButton = <button className={`btn${compact ? " sm" : ""}`} disabled={busy} onClick={() => { setUrl(nc.baseUrl); setEditing(true); }}>{t("Change address…")}</button>;
  return { editing, busy, form, remove, changeButton, err: msg ? <div className="note error" role="alert">{msg}</div> : null };
}
