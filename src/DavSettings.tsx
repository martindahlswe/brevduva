import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { useNc } from "./nc.ts";
import { Icon } from "./icons.tsx";
import { useDialog, useToast } from "./ui.tsx";
import type { AccountSummary } from "@ncmail/shared";
import { InvitationSettings } from "./CalendarSettings.tsx";

/**
 * Settings > Calendars and contacts: the CalDAV and CardDAV servers whose calendars show in the calendar and whose contacts are
 * suggested as recipients. Your Nextcloud (through its existing connection, connected by itself when Nextcloud is) first, then
 * which calendar each mail account's invitations go to, then any other server, found from its address.
 */
interface DavCalendar { id: string; name: string; color: string; enabled: boolean; readOnly: boolean; invitationsFor: string[] }
interface DavBook { id: string; name: string; enabled: boolean; contacts: number; error: string | null }
interface DavAccount { id: string; name: string; url: string; username: string; useNextcloud: boolean; calendars: DavCalendar[]; addressBooks: DavBook[] }

const PROVIDERS: { label: string; url: string; hint: string }[] = [
  { label: "Fastmail", url: "https://caldav.fastmail.com", hint: "Use an app password (Settings > Privacy & Security > App passwords)." },
  { label: "iCloud", url: "https://caldav.icloud.com", hint: "Use your Apple ID and an app-specific password (appleid.apple.com)." },
  { label: "mailbox.org", url: "https://dav.mailbox.org", hint: "Your mailbox.org address and password." },
  { label: "Posteo", url: "https://posteo.de:8443", hint: "Your Posteo address and password." },
];

export function DavSettings({ accounts }: { accounts: AccountSummary[] }) {
  const toast = useToast();
  const nc = useNc();
  const [list, setList] = useState<DavAccount[] | null>(null);
  const [adding, setAdding] = useState(false);
  const [err, setErr] = useState("");
  const [version, setVersion] = useState(0);
  const load = () => api<DavAccount[]>("/dav/accounts").then((l) => { setList(l); setVersion((v) => v + 1); }).catch((e) => setErr(e.message));
  useEffect(() => { load(); }, []);
  const hasNc = list?.some((a) => a.useNextcloud);

  const connectNextcloud = async () => {
    setErr("");
    try { await api("/dav/accounts", { method: "POST", body: JSON.stringify({ useNextcloud: true }) }); toast({ kind: "success", message: "Your Nextcloud calendars and contacts are connected" }); load(); }
    catch (e: any) { setErr(e.message); }
  };

  const ncAccounts = list?.filter((a) => a.useNextcloud) ?? [], others = list?.filter((a) => !a.useNextcloud) ?? [];
  return (
    <div className="stack">
      {err && <div className="note error">{err}</div>}
      {ncAccounts.map((a) => <AccountCard key={a.id} account={a} onChanged={load} />)}
      {nc.connected && list && !hasNc && (
        <section className="card">
          <h3>Your Nextcloud</h3>
          <p className="hint" style={{ margin: 0 }}>Use the calendars and contacts of <b>{nc.user}</b> at {nc.baseUrl}, through the connection you already have. No password needed.</p>
          <div className="row"><button className="btn primary" onClick={connectNextcloud}><Icon name="cloud" size={15} /> Use my Nextcloud calendars and contacts</button></div>
        </section>
      )}
      {list && list.length === 0 && !nc.connected && !adding && (
        <section className="card">
          <h3>Nothing connected yet</h3>
          <p className="hint" style={{ margin: 0 }}>Connect a calendar server to see your calendars next to your mail, and an address book to get its people suggested when you write.</p>
        </section>
      )}
      {list && <InvitationSettings accounts={accounts} version={version} />}
      <h3 className="settings-subhead">Other servers</h3>
      {others.map((a) => <AccountCard key={a.id} account={a} onChanged={load} />)}
      {adding ? <AddServer onDone={() => { setAdding(false); load(); }} onCancel={() => setAdding(false)} />
        : <div className="row"><button className="btn" onClick={() => setAdding(true)}><Icon name="plus" size={15} /> Connect a CalDAV or CardDAV server</button></div>}
    </div>
  );
}

function AddServer({ onDone, onCancel }: { onDone: () => void; onCancel: () => void }) {
  const toast = useToast();
  const [url, setUrl] = useState(""), [username, setUsername] = useState(""), [password, setPassword] = useState(""), [name, setName] = useState("");
  const [busy, setBusy] = useState(false), [err, setErr] = useState(""), [hint, setHint] = useState("");
  const submit = async () => {
    setErr(""); setBusy(true);
    try {
      const a = await api<DavAccount>("/dav/accounts", { method: "POST", body: JSON.stringify({ url, username, password, name: name.trim() || undefined }) });
      toast({ kind: "success", message: `Connected: ${a.calendars.length} calendar${a.calendars.length === 1 ? "" : "s"}, ${a.addressBooks.length} address book${a.addressBooks.length === 1 ? "" : "s"}` });
      onDone();
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  return (
    <section className="card">
      <h3>Connect a CalDAV or CardDAV server</h3>
      <p className="hint" style={{ margin: 0 }}>The calendars and address books are found from the server's address. If that does not work, enter the full address your provider gives for CalDAV (for example <code>https://dav.example.com/dav/</code>).</p>
      <div className="row">
        {PROVIDERS.map((p) => <button key={p.label} type="button" className="chip" onClick={() => { setUrl(p.url); setHint(p.hint); if (!name) setName(p.label); }}>{p.label}</button>)}
      </div>
      <form className="form-grid g2" onSubmit={(e) => { e.preventDefault(); submit(); }}>
        <label className="field" style={{ gridColumn: "1 / -1" }}><span className="field-label">Server address</span>
          <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://dav.example.com" autoComplete="off" spellCheck={false} required />
          {hint && <span className="field-hint">{hint}</span>}</label>
        <label className="field"><span className="field-label">User name</span><input value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="off" spellCheck={false} required /></label>
        <label className="field"><span className="field-label">Password</span><input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" required />
          <span className="field-hint">Stored encrypted. An app password where your provider offers one.</span></label>
        <label className="field"><span className="field-label">Name <span className="hint">(optional)</span></span><input value={name} onChange={(e) => setName(e.target.value)} placeholder="Shown above its calendars" /></label>
        <div className="row" style={{ gridColumn: "1 / -1" }}>
          <button className="btn primary" disabled={busy || !url || !username || !password}>{busy ? "Looking for calendars…" : "Connect"}</button>
          <button type="button" className="btn" onClick={onCancel}>Cancel</button>
        </div>
      </form>
      {err && <div className="note error">{err}</div>}
    </section>
  );
}

function AccountCard({ account: a, onChanged }: { account: DavAccount; onChanged: () => void }) {
  const toast = useToast();
  const dialog = useDialog();
  const [busy, setBusy] = useState(false), [err, setErr] = useState("");
  const run = async (fn: () => Promise<unknown>, ok?: string) => {
    setErr(""); setBusy(true);
    try { await fn(); if (ok) toast({ kind: "success", message: ok }); onChanged(); } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const patch = (id: string, body: object) => run(() => api(`/dav/collections/${id}`, { method: "PATCH", body: JSON.stringify(body) }));
  const rename = async () => { const n = await dialog.prompt({ title: "Rename", label: "Name", initial: a.name, confirmLabel: "Rename" }); if (n?.trim()) run(() => api(`/dav/accounts/${a.id}`, { method: "PATCH", body: JSON.stringify({ name: n.trim() }) })); };
  const password = async () => { const p = await dialog.prompt({ title: `New password for ${a.username}`, label: "Password", confirmLabel: "Save" }); if (p) run(() => api(`/dav/accounts/${a.id}`, { method: "PATCH", body: JSON.stringify({ password: p }) }), "Password saved"); };
  const remove = async () => {
    if (await dialog.confirm({ title: `Disconnect ${a.name}?`, message: "Its calendars leave the calendar here and its contacts leave the suggestions. Nothing is deleted on the server.", confirmLabel: "Disconnect", danger: true }))
      run(() => api(`/dav/accounts/${a.id}`, { method: "DELETE" }));
  };
  return (
    <section className="card">
      <div className="row" style={{ justifyContent: "space-between" }}>
        <div style={{ minWidth: 0 }}>
          <h3 style={{ margin: 0 }}>{a.name}</h3>
          <span className="hint" style={{ fontSize: 13 }}>{a.useNextcloud ? `Your Nextcloud connection (${a.username})` : `${a.username} · ${a.url}`}</span>
        </div>
        <div className="row">
          <button className="btn sm" disabled={busy} onClick={() => run(async () => { const r = await api<{ synced: number | null }>(`/dav/accounts/${a.id}/refresh`, { method: "POST" }); if (r.synced !== null) toast({ kind: "success", message: `Up to date · ${r.synced} contacts` }); })}><Icon name="refresh" size={14} /> Refresh</button>
          <button className="btn sm" disabled={busy} onClick={rename}>Rename</button>
          {!a.useNextcloud && <button className="btn sm" disabled={busy} onClick={password}>Password</button>}
          <button className="btn sm danger" disabled={busy} onClick={remove}>Disconnect</button>
        </div>
      </div>
      {a.calendars.length > 0 && <div className="nav-heading" style={{ margin: "6px 0 0" }}>Calendars</div>}
      {a.calendars.map((c) => (
        <div key={c.id} className="dav-row">
          <label className="check-row" style={{ flex: 1, alignItems: "center" }}>
            <input type="checkbox" checked={c.enabled} disabled={busy} onChange={(e) => patch(c.id, { enabled: e.target.checked })} />
            <span>{c.name}{c.readOnly && <span className="hint"> · read-only</span>}{c.invitationsFor.length > 0 && <span className="hint"> · invitations from {c.invitationsFor.join(", ")}</span>}</span>
          </label>
          <input type="color" aria-label={`Colour of ${c.name}`} value={c.color || "#1c58d9"} disabled={busy} onChange={(e) => patch(c.id, { color: e.target.value })} />
        </div>
      ))}
      {a.addressBooks.length > 0 && <div className="nav-heading" style={{ margin: "6px 0 0" }}>Address books</div>}
      {a.addressBooks.map((b) => (
        <div key={b.id}>
          <label className="check-row dav-row" style={{ alignItems: "center" }}>
            <input type="checkbox" checked={b.enabled} disabled={busy} onChange={(e) => patch(b.id, { enabled: e.target.checked })} />
            <span style={{ flex: 1 }}>{b.name}</span><span className="hint" style={{ fontSize: 13 }}>{b.enabled ? `${b.contacts} contact${b.contacts === 1 ? "" : "s"}` : "not used"}</span>
          </label>
          {b.error && <div className="note error" style={{ margin: "2px 0 6px" }}>Could not be read: {b.error}</div>}
        </div>
      ))}
      {a.calendars.length === 0 && a.addressBooks.length === 0 && <p className="hint" style={{ margin: 0 }}>The server lists no calendars or address books for this user.</p>}
      {err && <div className="note error">{err}</div>}
    </section>
  );
}
