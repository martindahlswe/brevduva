import { useEffect, useRef, useState } from "react";
import { api } from "./api.ts";
import { refreshNc, useNc } from "./nc.ts";
import { Icon } from "./icons.tsx";
import { useDialog, useToast } from "./ui.tsx";
import { desktop } from "./embed.ts";

function SignedIn() {
  const [me, setMe] = useState<{ authRequired: boolean; user: string | null } | null>(null);
  useEffect(() => { fetch("/api/auth/me").then((r) => r.json()).then(setMe).catch(() => {}); }, []);
  if (!me?.authRequired || !me.user) return null;
  return (
    <section className="card">
      <h3>Signed in</h3>
      <p className="hint" style={{ margin: 0 }}>Signed in as <b>{me.user}</b>. The mail accounts you add belong to this user and are not visible to anyone else.</p>
      <p className="hint" style={{ margin: 0 }}>Mail signs out when you sign out of Nextcloud.</p>
    </section>
  );
}

/** Settings > Nextcloud: the connection (made with Nextcloud's login flow), and what Mail uses it for. */
export function NextcloudSettings({ onCalendars, talk }: { onCalendars: () => void; talk: React.ReactNode }) {
  const nc = useNc();
  const toast = useToast();
  const dialog = useDialog();
  const [busy, setBusy] = useState(false), [err, setErr] = useState(""), [waiting, setWaiting] = useState(false);
  const [manual, setManual] = useState(false), [user, setUser] = useState(""), [pw, setPw] = useState("");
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
        if (++tries > 600) { clearInterval(timer.current); setWaiting(false); setErr("The sign-in took too long. Try again."); return; }
        try { const r = await api<{ connected: boolean }>("/nextcloud/connect/poll", { method: "POST", body: JSON.stringify({ id }) }); if (r.connected) { clearInterval(timer.current); setWaiting(false); await refreshNc(); toast({ kind: "success", message: "Connected to Nextcloud" }); } }
        catch (e: any) { clearInterval(timer.current); setWaiting(false); setErr(e.message); }
      }, 2000);
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const withPassword = async () => {
    setErr(""); setBusy(true);
    try { await api("/nextcloud/connect-password", { method: "POST", body: JSON.stringify({ username: user, password: pw }) }); setPw(""); await refreshNc(); toast({ kind: "success", message: "Connected to Nextcloud" }); }
    catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const disconnect = async () => {
    if (!(await dialog.confirm({ title: "Disconnect from Nextcloud?", message: "Attaching from Files, saving to Files, and your Nextcloud calendars and contacts stop until you connect again. Mail takes its app password back.", confirmLabel: "Disconnect", danger: true }))) return;
    await api("/nextcloud", { method: "DELETE" }); await refreshNc();
  };
  const revoked = nc.connected && nc.valid === false;

  const signIn = (label: string) => (
    <>
      <div className="row"><button className="btn primary" disabled={busy || waiting} onClick={connect}><Icon name="cloud" size={15} /> {waiting ? "Waiting for you to approve in Nextcloud…" : label}</button></div>
      {waiting && <p className="hint" style={{ margin: 0 }}>{desktop
        ? <>Nextcloud opened in your web browser. Sign in there if asked and choose <b>Grant access</b>, then come back here.</>
        : <>A Nextcloud tab opened. Sign in there if asked and choose <b>Grant access</b>. If no tab opened, allow pop-ups for this site and try again.</>}</p>}
      <div><button className="btn link" onClick={() => setManual(!manual)}>{manual ? "Hide" : "Or enter an app password yourself"}</button></div>
      {manual && (
        <form className="form-grid g2" onSubmit={(e) => { e.preventDefault(); withPassword(); }}>
          <label className="field"><span className="field-label">User name</span><input value={user} onChange={(e) => setUser(e.target.value)} autoComplete="off" /></label>
          <label className="field"><span className="field-label">App password</span><input type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="new-password" /></label>
          <div><button className="btn" disabled={busy || !user || !pw}>Connect</button></div>
        </form>
      )}
    </>
  );

  return (
    <div className="stack">
      <SignedIn />
      {desktop && <NextcloudAddress />}
      {nc.available && <section className="card">
        <h3>Connection {nc.connected && (revoked ? <span className="chip warn" style={{ marginLeft: 8 }}>Needs reconnecting</span> : <span className="chip ok" style={{ marginLeft: 8 }}>Connected as {nc.user}</span>)}</h3>
        <p className="hint" style={{ margin: 0 }}>
          Nextcloud gives Mail an app password, not your own, and you can revoke it any time under Nextcloud settings → Security.
        </p>
        {revoked && (
          <div className="note warning">Nextcloud no longer accepts Mail's app password (it was probably revoked in Nextcloud). Files, and your Nextcloud calendars and contacts, stop working until you connect again.</div>
        )}
        {nc.connected ? (
          <>
            {revoked && signIn("Reconnect to Nextcloud")}
            <div className="row"><button className="btn danger" onClick={disconnect}>Disconnect</button></div>
          </>
        ) : signIn("Connect to Nextcloud")}
        {err && <div className="note error">{err}</div>}
      </section>}
      {nc.available && <section className="card">
        <h3>Used for</h3>
        <dl className="used-for">
          <dt><Icon name="paperclip" size={15} /> Files</dt><dd>Attach a file from Nextcloud, or save an attachment to it.</dd>
          <dt><Icon name="calendar" size={15} /> Calendars and contacts</dt>
          <dd>Your Nextcloud calendars next to your mail and for invitations, and your contacts as recipient suggestions (and "Add to contacts").{" "}
            <button className="btn link" style={{ padding: 0, height: "auto" }} onClick={onCalendars}>Choose calendars and address books</button></dd>
          <dt><Icon name="video" size={15} /> Talk</dt><dd>Join meeting links in mail and invitations.</dd>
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
      toast({ kind: "success", message: `Found ${r.name} at ${r.url}. Now connect to it below.` });
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const remove = async () => {
    if (nc.connected && !(await dialog.confirm({ title: "Remove your Nextcloud?", message: "Mail disconnects from it: attaching from Files, saving to Files and contact suggestions stop until you connect again.", confirmLabel: "Remove", danger: true }))) return;
    setErr(""); setBusy(true);
    try { await api("/desktop/nextcloud", { method: "DELETE" }); await refreshNc(); } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const form = (
    <form className="row" onSubmit={(e) => { e.preventDefault(); save(); }}>
      <input style={{ flex: 1, minWidth: 220 }} value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://cloud.example.com" aria-label="Nextcloud address" autoFocus={editing} spellCheck={false} autoCapitalize="off" />
      <button className="btn primary" disabled={busy || !url.trim()}>{busy ? "Checking…" : "Continue"}</button>
      {editing && <button type="button" className="btn" onClick={() => { setEditing(false); setErr(""); }}>Cancel</button>}
    </form>
  );
  return (
    <section className="card">
      <h3>Your Nextcloud</h3>
      {nc.available && !editing ? (
        <>
          <p className="hint" style={{ margin: 0 }}>Mail uses the Nextcloud at <b>{nc.baseUrl}</b>.</p>
          <div className="row">
            <button className="btn" disabled={busy} onClick={() => { setUrl(nc.baseUrl); setEditing(true); }}>Change address</button>
            <button className="btn danger" disabled={busy} onClick={remove}>Remove</button>
          </div>
        </>
      ) : (
        <>
          <p className="hint" style={{ margin: 0 }}>
            Optional. With a Nextcloud you can attach files from it, save attachments to it, get recipient suggestions from your
            Nextcloud contacts, and have calendar invitations added to your Nextcloud calendar. Enter the address you open Nextcloud at.
          </p>
          {form}
        </>
      )}
      {err && <div className="note error">{err}</div>}
    </section>
  );
}
