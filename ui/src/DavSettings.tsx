import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { useNc } from "./nc.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, useDialog, useToast } from "./ui.tsx";
import type { AccountSummary } from "@brevduva/shared";
import { InvitationSettings, ReminderSettings } from "./CalendarSettings.tsx";
import { Field, useRun } from "./settingsKit.tsx";

/**
 * Settings > Calendars and contacts: the CalDAV and CardDAV servers whose calendars show in the calendar and whose contacts are
 * suggested as recipients. Your Nextcloud (through its existing connection, connected by itself when Nextcloud is) first, then
 * which calendar each mail account's invitations go to, then any other server, found from its address.
 */
interface DavCalendar { id: string; name: string; color: string; enabled: boolean; readOnly: boolean; invitationsFor: string[]; tasks?: boolean; events?: boolean }
interface DavBook { id: string; name: string; enabled: boolean; contacts: number; error: string | null }
interface DavAccount { id: string; name: string; url: string; username: string; useNextcloud: boolean; calendars: DavCalendar[]; addressBooks: DavBook[] }

const PROVIDERS: { label: string; url: string; hint: string }[] = [
  { label: "Fastmail", url: "https://caldav.fastmail.com", hint: "Use an app password (Settings > Privacy & Security > App passwords)." },
  { label: "iCloud", url: "https://caldav.icloud.com", hint: "Use your Apple ID and an app-specific password (appleid.apple.com)." },
  { label: "mailbox.org", url: "https://dav.mailbox.org", hint: "Your mailbox.org address and password." },
  { label: "Posteo", url: "https://posteo.de:8443", hint: "Your Posteo address and password." },
];

export function DavSettings({ accounts }: { accounts: AccountSummary[] }) {
  const nc = useNc();
  const [list, setList] = useState<DavAccount[] | null>(null);
  const [adding, setAdding] = useState(false);
  const [version, setVersion] = useState(0);
  const { run, busy, note, setErr } = useRun();
  const load = () => api<DavAccount[]>("/dav/accounts").then((l) => { setList(l); setVersion((v) => v + 1); });
  useEffect(() => { load().catch((e) => setErr(e.message)); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const hasNc = list?.some((a) => a.useNextcloud);
  const reload = () => { load().catch((e) => setErr(e.message)); };

  const connectNextcloud = () => run(async () => { await api("/dav/accounts", { method: "POST", body: JSON.stringify({ useNextcloud: true }) }); await load(); }, "Your Nextcloud calendars and contacts are connected");

  const ncAccounts = list?.filter((a) => a.useNextcloud) ?? [], others = list?.filter((a) => !a.useNextcloud) ?? [];
  return (
    <div className="stack">
      {note}
      {ncAccounts.map((a) => <AccountCard key={a.id} account={a} onChanged={reload} />)}
      {nc.connected && list && !hasNc && (
        <section className="card">
          <h3>Your Nextcloud</h3>
          <p className="hint">Use the calendars and contacts of <b>{nc.user}</b> at {nc.baseUrl}, through the connection you already have. No password needed.</p>
          <div className="row"><button className="btn primary" disabled={busy} onClick={connectNextcloud}><Icon name="cloud" size={16} /> Use my Nextcloud calendars and contacts</button></div>
        </section>
      )}
      {list && list.length === 0 && !nc.connected && !adding && (
        <EmptyState small icon="calendar" title="Nothing connected yet" text="Connect a calendar server to see your calendars next to your mail, and an address book to get its people suggested when you write." />
      )}
      {list && <InvitationSettings accounts={accounts} version={version} />}
      {list && list.length > 0 && <ReminderSettings />}
      <h3 className="settings-subhead">Other servers</h3>
      {others.map((a) => <AccountCard key={a.id} account={a} onChanged={reload} />)}
      {adding ? <AddServer onDone={() => { setAdding(false); reload(); }} onCancel={() => setAdding(false)} />
        : <div className="row"><button className="btn" onClick={() => setAdding(true)}><Icon name="plus" size={16} /> Connect a CalDAV or CardDAV server</button></div>}
    </div>
  );
}

function AddServer({ onDone, onCancel }: { onDone: () => void; onCancel: () => void }) {
  const toast = useToast();
  const [url, setUrl] = useState(""), [username, setUsername] = useState(""), [password, setPassword] = useState(""), [name, setName] = useState("");
  const [hint, setHint] = useState("");
  const { run, busy, note } = useRun();
  const submit = () => run(async () => {
    const a = await api<DavAccount>("/dav/accounts", { method: "POST", body: JSON.stringify({ url, username, password, name: name.trim() || undefined }) });
    toast({ kind: "success", message: `Connected: ${a.calendars.length} calendar${a.calendars.length === 1 ? "" : "s"}, ${a.addressBooks.length} address book${a.addressBooks.length === 1 ? "" : "s"}` });
    onDone();
  });
  return (
    <section className="card">
      <h3>Connect a CalDAV or CardDAV server</h3>
      <p className="hint">The calendars and address books are found from the server's address. If that does not work, enter the full address your provider gives for CalDAV (for example <code>https://dav.example.com/dav/</code>).</p>
      <div className="row" role="group" aria-label="Fill in for a provider">
        {PROVIDERS.map((p) => <button key={p.label} type="button" className="btn sm" aria-pressed={url === p.url} onClick={() => { setUrl(p.url); setHint(p.hint); if (!name) setName(p.label); }}>{p.label}</button>)}
      </div>
      <form className="form-grid g2" onSubmit={(e) => { e.preventDefault(); submit(); }}>
        <Field className="span-all" label="Server address" hint={hint || undefined}>
          <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://dav.example.com" autoComplete="off" spellCheck={false} required />
        </Field>
        <Field label="User name"><input value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="off" spellCheck={false} required /></Field>
        <Field label="Password" hint="Stored encrypted. An app password where your provider offers one."><input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" required /></Field>
        <Field label="Name" optional hint="Shown above its calendars."><input value={name} onChange={(e) => setName(e.target.value)} /></Field>
        <div className="row span-all">
          <button className="btn primary" disabled={busy || !url || !username || !password}>{busy ? "Looking for calendars…" : "Connect"}</button>
          <button type="button" className="btn" onClick={onCancel}>Cancel</button>
        </div>
      </form>
      {note}
    </section>
  );
}

function AccountCard({ account: a, onChanged }: { account: DavAccount; onChanged: () => void }) {
  const toast = useToast();
  const dialog = useDialog();
  const { run: run0, busy, note } = useRun();
  const run = async (fn: () => Promise<unknown>, ok?: string) => { if (await run0(fn, ok)) onChanged(); };
  // a calendar or address book switched on or off, or a new colour: saved at once
  const patch = (id: string, body: object) => run(() => api(`/dav/collections/${id}`, { method: "PATCH", body: JSON.stringify(body) }), "Saved");
  const refresh = () => run(async () => { const r = await api<{ synced: number | null }>(`/dav/accounts/${a.id}/refresh`, { method: "POST" }); if (r.synced !== null) toast({ kind: "success", message: `Up to date · ${r.synced} contacts` }); });
  const rename = async () => { const n = await dialog.prompt({ title: "Rename calendar server", label: "Name", initial: a.name, confirmLabel: "Rename" }); if (n?.trim() && n.trim() !== a.name) run(() => api(`/dav/accounts/${a.id}`, { method: "PATCH", body: JSON.stringify({ name: n.trim() }) }), "Renamed"); };
  const password = async () => { const p = await dialog.prompt({ title: `New password for ${a.username}`, label: "Password", type: "password", confirmLabel: "Save" }); if (p) run(() => api(`/dav/accounts/${a.id}`, { method: "PATCH", body: JSON.stringify({ password: p }) }), "Password saved"); };
  const remove = async () => {
    if (await dialog.confirm({ title: `Disconnect ${a.name}?`, message: "Its calendars leave the calendar here and its contacts leave the suggestions. Nothing is deleted on the server.", confirmLabel: "Disconnect", danger: true }))
      run(() => api(`/dav/accounts/${a.id}`, { method: "DELETE" }), `Disconnected ${a.name}`);
  };
  return (
    <section className="card">
      <div className="row spread">
        <div className="shrink">
          <h3>{a.name}</h3>
          <span className="hint sm">{a.useNextcloud ? `Your Nextcloud connection (${a.username})` : `${a.username} · ${a.url}`}</span>
        </div>
        <div className="row">
          <button className="btn sm" disabled={busy} onClick={refresh}><Icon name="refresh" size={14} /> Refresh</button>
          <button className="btn sm" disabled={busy} onClick={rename}>Rename…</button>
          {!a.useNextcloud && <button className="btn sm" disabled={busy} onClick={password}>New password…</button>}
          <button className="btn sm danger" disabled={busy} onClick={remove}>Disconnect…</button>
        </div>
      </div>
      {a.calendars.length > 0 && <h4 className="settings-subhead">Calendars</h4>}
      {a.calendars.map((c) => (
        <div key={c.id} className="dav-row">
          <label className="check-row grow">
            <input type="checkbox" checked={c.enabled} disabled={busy} onChange={(e) => patch(c.id, { enabled: e.target.checked })} />
            <span>{c.name}{c.tasks && <span className="hint"> · {c.events === false ? "task list (in Tasks)" : "also tasks"}</span>}{c.readOnly && <span className="hint"> · read-only</span>}{c.invitationsFor.length > 0 && <span className="hint"> · invitations from {c.invitationsFor.join(", ")}</span>}</span>
          </label>
          <input type="color" className="color-input" aria-label={`Colour of ${c.name}`} value={c.color || "#1c58d9"} disabled={busy} onChange={(e) => patch(c.id, { color: e.target.value })} />
        </div>
      ))}
      {a.addressBooks.length > 0 && <h4 className="settings-subhead">Address books</h4>}
      {a.addressBooks.map((b) => (
        <div key={b.id}>
          <label className="check-row dav-row">
            <input type="checkbox" checked={b.enabled} disabled={busy} onChange={(e) => patch(b.id, { enabled: e.target.checked })} />
            <span className="grow">{b.name}</span><span className="hint sm">{b.enabled ? `${b.contacts} contact${b.contacts === 1 ? "" : "s"}` : "not used"}</span>
          </label>
          {b.error && <div className="note error">Could not be read: {b.error}</div>}
        </div>
      ))}
      {a.calendars.length === 0 && a.addressBooks.length === 0 && <EmptyState small icon="calendar" title="No calendars or address books" text="The server lists none for this user." />}
      {note}
    </section>
  );
}
