import { useEffect, useRef, useState } from "react";
import { api } from "./api.ts";
import { refreshNc, useNc } from "./nc.ts";
import { Icon } from "./icons.tsx";
import { useDialog, useToast } from "./ui.tsx";
import { desktop } from "./embed.ts";
import { Field, useRun } from "./settingsKit.tsx";
import { t, tNode } from "./i18n.ts";

/** Settings > Nextcloud: the connection (made with Nextcloud's login flow), and what Mail uses it for. */
export function NextcloudSettings({ onCalendars, talk }: { onCalendars: () => void; talk: React.ReactNode }) {
  const nc = useNc();
  const toast = useToast();
  const dialog = useDialog();
  const [busy, setBusy] = useState(false), [err, setErr] = useState(""), [waiting, setWaiting] = useState(false);
  const [user, setUser] = useState(""), [pw, setPw] = useState("");
  const off = useRun();
  const timer = useRef<ReturnType<typeof setInterval> | undefined>(undefined);
  useEffect(() => () => clearInterval(timer.current), []);

  const connect = async () => {
    setErr(""); setBusy(true);
    try {
      const { id, loginUrl } = await api<{ id: string; loginUrl: string }>("/nextcloud/connect", { method: "POST" });
      window.open(loginUrl, "_blank", "noopener");
      setWaiting(true);
      let tries = 0;
      timer.current = setInterval(async () => {
        if (++tries > 600) { clearInterval(timer.current); setWaiting(false); setErr(t("The sign-in took too long. Try again.")); return; }
        try { const r = await api<{ connected: boolean }>("/nextcloud/connect/poll", { method: "POST", body: JSON.stringify({ id }) }); if (r.connected) { clearInterval(timer.current); setWaiting(false); await refreshNc(); toast({ kind: "success", message: t("Connected to Nextcloud") }); } }
        catch (e: any) { clearInterval(timer.current); setWaiting(false); setErr(e.message); }
      }, 2000);
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const withPassword = async () => {
    setErr(""); setBusy(true);
    try { await api("/nextcloud/connect-password", { method: "POST", body: JSON.stringify({ username: user, password: pw }) }); setPw(""); await refreshNc(); toast({ kind: "success", message: t("Connected to Nextcloud") }); }
    catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const disconnect = async () => {
    if (!(await dialog.confirm({ title: t("Disconnect from Nextcloud?"), message: t("Attaching from Files, saving to Files, and your Nextcloud calendars and contacts stop until you connect again. Mail takes its app password back."), confirmLabel: t("Disconnect"), danger: true }))) return;
    await off.run(async () => { await api("/nextcloud", { method: "DELETE" }); await refreshNc(); }, t("Disconnected from Nextcloud"));
  };
  const revoked = nc.connected && nc.valid === false;

  const signIn = (label: string) => (
    <>
      <div className="row"><button className="btn primary" disabled={busy || waiting} onClick={connect}><Icon name="cloud" size={16} /> {waiting ? t("Waiting for you to approve in Nextcloud…") : label}</button></div>
      {waiting && <p className="hint">{desktop
        ? tNode("Nextcloud opened in your web browser. Sign in there if asked and choose {grant}, then come back here.", { grant: <b>{t("Grant access")}</b> })
        : tNode("A Nextcloud tab opened. Sign in there if asked and choose {grant}. If no tab opened, allow pop-ups for this site and try again.", { grant: <b>{t("Grant access")}</b> })}</p>}
      <details className="manual">
        <summary><Icon name="chevronRight" size={14} />{t("Or enter an app password yourself")}</summary>
        <form className="form-grid g2" onSubmit={(e) => { e.preventDefault(); withPassword(); }}>
          <Field label={t("User name")}><input value={user} onChange={(e) => setUser(e.target.value)} autoComplete="off" /></Field>
          <Field label={t("App password")}><input type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="new-password" /></Field>
          <div><button className="btn" disabled={busy || !user || !pw}>{t("Connect")}</button></div>
        </form>
      </details>
    </>
  );

  return (
    <div className="stack">
      {desktop && <NextcloudAddress />}
      {nc.available && <section className="card">
        <h3 className="icon-label">{t("Connection")} {nc.connected && (revoked ? <span className="chip warn">{t("Needs reconnecting")}</span> : <span className="chip ok">{t("Connected as {user}", { user: nc.user })}</span>)}</h3>
        <p className="hint">
          {t("Nextcloud gives Mail an app password, not your own, and you can revoke it any time under Nextcloud settings → Security.")}
        </p>
        {revoked && (
          <div className="note warning">{t("Nextcloud no longer accepts Mail's app password (it was probably revoked in Nextcloud). Files, and your Nextcloud calendars and contacts, stop working until you connect again.")}</div>
        )}
        {nc.connected ? (
          <>
            {revoked && signIn(t("Reconnect to Nextcloud"))}
            <div className="row"><button className="btn danger" disabled={off.busy} onClick={disconnect}>{t("Disconnect…")}</button></div>
          </>
        ) : signIn(t("Connect to Nextcloud"))}
        {err && <div className="note error" role="alert">{err}</div>}
        {off.note}
      </section>}
      {nc.available && <section className="card">
        <h3>{t("Used for")}</h3>
        <dl className="used-for">
          <dt><Icon name="paperclip" size={16} /> {t("Files")}</dt><dd>{t("Attach a file from Nextcloud, or save an attachment to it.")}</dd>
          <dt><Icon name="calendar" size={16} /> {t("Calendars and contacts")}</dt>
          <dd>{t("Your Nextcloud calendars next to your mail and for invitations, and your contacts as recipient suggestions (and “Add to contacts”).")}{" "}
            <button className="btn link inline" onClick={onCalendars}>{t("Choose calendars and address books")}</button></dd>
          <dt><Icon name="video" size={16} /> Talk</dt><dd>{t("Join meeting links in mail and invitations.")}</dd>
        </dl>
      </section>}
      {talk}
    </div>
  );
}

/**
 * The desktop app has no administrator to set up the Nextcloud: the user enters its address here. Changing or removing it
 * ends the connection made to the old one (its app password is taken back).
 */
function NextcloudAddress() {
  const nc = useNc();
  const toast = useToast();
  const dialog = useDialog();
  const [url, setUrl] = useState(""), [editing, setEditing] = useState(false), [busy, setBusy] = useState(false), [err, setErr] = useState("");
  const save = async () => {
    setErr(""); setBusy(true);
    try {
      const r = await api<{ url: string; name: string }>("/desktop/nextcloud", { method: "PUT", body: JSON.stringify({ url }) });
      setEditing(false); setUrl(""); await refreshNc();
      toast({ kind: "success", message: t("Found {name} at {url}. Now connect to it below.", { name: r.name, url: r.url }) });
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const remove = async () => {
    if (nc.connected && !(await dialog.confirm({ title: t("Remove your Nextcloud?"), message: t("Mail disconnects from it: attaching from Files, saving to Files and contact suggestions stop until you connect again."), confirmLabel: t("Remove"), danger: true }))) return;
    setErr(""); setBusy(true);
    try { await api("/desktop/nextcloud", { method: "DELETE" }); await refreshNc(); } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const form = (
    <form className="row" onSubmit={(e) => { e.preventDefault(); save(); }}>
      <input className="grow" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://cloud.example.com" aria-label={t("Nextcloud address")} autoFocus={editing} spellCheck={false} autoCapitalize="off" />
      <button className="btn primary" disabled={busy || !url.trim()}>{busy ? t("Checking…") : t("Continue")}</button>
      {editing && <button type="button" className="btn" onClick={() => { setEditing(false); setErr(""); }}>{t("Cancel")}</button>}
    </form>
  );
  return (
    <section className="card">
      <h3>{t("Your Nextcloud")}</h3>
      {nc.available && !editing ? (
        <>
          <p className="hint">{tNode("Mail uses the Nextcloud at {url}.", { url: <b>{nc.baseUrl}</b> })}</p>
          <div className="row">
            <button className="btn" disabled={busy} onClick={() => { setUrl(nc.baseUrl); setEditing(true); }}>{t("Change address")}</button>
            <button className="btn danger" disabled={busy} onClick={remove}>{nc.connected ? t("Remove…") : t("Remove")}</button>
          </div>
        </>
      ) : (
        <>
          <p className="hint">
            {t("Optional. With a Nextcloud you can attach files from it, save attachments to it, get recipient suggestions from your Nextcloud contacts, and have calendar invitations added to your Nextcloud calendar. Enter the address you open Nextcloud at.")}
          </p>
          {form}
        </>
      )}
      {err && <div className="note error">{err}</div>}
    </section>
  );
}
