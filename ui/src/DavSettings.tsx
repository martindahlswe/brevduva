import { useState } from "react";
import { api } from "./api.ts";
import { ncAt, ncName, useNc } from "./nc.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, useDialog, useToast } from "./ui.tsx";
import type { AccountSummary } from "@brevduva/shared";
import { InvitationSettings, ReminderSettings } from "./CalendarSettings.tsx";
import { SubscriptionSettings } from "./Subscriptions.tsx";
import { BookingPages } from "./ShareCalendar.tsx";
import { Field, useLoad, useRun } from "./settingsKit.tsx";
import { otherServer } from "./davAddress.ts";
import { N_, serverText, t, tNode, tn } from "./i18n.ts";

/**
 * Settings > Calendars and contacts: the CalDAV and CardDAV servers whose calendars show in the calendar and whose contacts are
 * suggested as recipients. Your Nextcloud (through its existing connection, connected by itself when Nextcloud is) first, then
 * which calendar each mail account's invitations go to, then any other server, found from its address.
 */
interface DavCalendar { id: string; name: string; color: string; enabled: boolean; readOnly: boolean; invitationsFor: string[]; tasks?: boolean; events?: boolean }
interface DavBook { id: string; name: string; enabled: boolean; contacts: number; error: string | null }
interface DavAccount { id: string; name: string; url: string; username: string; useNextcloud: boolean; /** why it isn't used at all, when it isn't */ error?: string | null; calendars: DavCalendar[]; addressBooks: DavBook[] }

const PROVIDERS: { label: string; url: string; hint: string }[] = [
  { label: "Fastmail", url: "https://caldav.fastmail.com", hint: N_("Use an app password (Settings > Privacy & Security > App passwords).") },
  { label: "iCloud", url: "https://caldav.icloud.com", hint: N_("Use your Apple ID and an app-specific password (appleid.apple.com).") },
  { label: "mailbox.org", url: "https://dav.mailbox.org", hint: N_("Your mailbox.org address and password.") },
  { label: "Posteo", url: "https://posteo.de:8443", hint: N_("Your Posteo address and password.") },
];

export function DavSettings({ accounts }: { accounts: AccountSummary[] }) {
  const nc = useNc();
  const [list, setList] = useState<DavAccount[] | null>(null);
  const [adding, setAdding] = useState(false);
  const [version, setVersion] = useState(0);
  const { run, busy, note, setErr } = useRun();
  const load = () => api<DavAccount[]>("/dav/accounts").then((l) => { setList(l); setVersion((v) => v + 1); });
  const loaded = useLoad(load, []);
  const reload = () => { load().catch((e) => setErr(e.message)); };
  // each connected Nextcloud whose calendars and contacts are not used yet
  const unused = list ? nc.connections.filter((c) => !list.some((a) => a.useNextcloud && ncAt(nc, a.url)?.id === c.id)) : [];
  const many = nc.connections.length > 1;

  const connectNextcloud = (id: string, main: boolean) => run(async () => { await api("/dav/accounts", { method: "POST", body: JSON.stringify({ useNextcloud: true, ...(main ? {} : { nextcloud: id }) }) }); await load(); }, t("Your Nextcloud calendars and contacts are connected"));

  const ncAccounts = list?.filter((a) => a.useNextcloud) ?? [], others = list?.filter((a) => !a.useNextcloud) ?? [];
  return (
    <div className="stack">
      {!list && loaded.view(t("Loading calendar and contact servers…"))}
      {note}
      {ncAccounts.map((a) => <AccountCard key={a.id} account={a} host={many ? ncAt(nc, a.url)?.host : undefined} onChanged={reload} />)}
      {unused.map((c) => (
        <section key={c.id} className="card">
          <h3>{many ? ncName(c) : t("Your Nextcloud")}</h3>
          <p className="hint">{tNode("Use the calendars and contacts of {user} at {url}, through the connection you already have. No password needed.", { user: <b>{c.user}</b>, url: c.baseUrl })}</p>
          <div className="row"><button className="btn primary" disabled={busy} onClick={() => connectNextcloud(c.id, c.main)}><Icon name="cloud" size={16} /> {many ? t("Use its calendars and contacts") : t("Use my Nextcloud calendars and contacts")}</button></div>
        </section>
      ))}
      {list && list.length === 0 && !nc.connected && !adding && (
        <EmptyState small icon="calendar" title={t("Nothing connected yet")} text={t("Connect a calendar server to see your calendars next to your mail, and an address book to get its people suggested when you write.")} />
      )}
      {list && <InvitationSettings accounts={accounts} version={version} />}
      {list && list.length > 0 && <ReminderSettings />}
      {list && <SubscriptionSettings />}
      {list && <BookingPages />}
      {/* "other" only when there is a Nextcloud above to be other than */}
      <h3 className="settings-subhead">{ncAccounts.length > 0 || unused.length > 0 ? t("Other servers") : t("Servers")}</h3>
      {others.map((a) => <AccountCard key={a.id} account={a} onChanged={reload} />)}
      {adding ? <AddServer onDone={() => { setAdding(false); reload(); }} onCancel={() => setAdding(false)} />
        : <div className="row"><button className="btn" onClick={() => setAdding(true)}><Icon name="plus" size={16} /> {t("Connect a CalDAV or CardDAV server")}</button></div>}
    </div>
  );
}

function AddServer({ onDone, onCancel }: { onDone: () => void; onCancel: () => void }) {
  const toast = useToast();
  const [url, setUrl] = useState(""), [username, setUsername] = useState(""), [password, setPassword] = useState(""), [name, setName] = useState("");
  const [hint, setHint] = useState("");
  const { run, busy, note } = useRun();
  // another server the one asked sends calendar and contacts requests to: the user decides whether the password goes there
  const [elsewhere, setElsewhere] = useState<{ to: string } | null>(null);
  const submit = (address = url) => run(async () => {
    setElsewhere(null);
    let a: DavAccount;
    try {
      a = await api<DavAccount>("/dav/accounts", { method: "POST", body: JSON.stringify({ url: address, username, password, name: name.trim() || undefined }) });
    } catch (e: any) {
      const to = otherServer(e?.message ?? "");
      if (to && to !== address) { setElsewhere({ to }); return; }
      throw e;
    }
    toast({ kind: "success", message: t("Connected: {calendars}, {books}", { calendars: tn("{count} calendar", "{count} calendars", a.calendars.length), books: tn("{count} address book", "{count} address books", a.addressBooks.length) }) });
    onDone();
  });
  return (
    <section className="card">
      <h3>{t("Connect a CalDAV or CardDAV server")}</h3>
      <p className="hint">{tNode("Enter the server's address, or your email address to look the server up. If that does not work, enter the full address your provider gives for CalDAV (for example {example}).", { example: <code>https://dav.example.com/dav/</code> })}</p>
      <div className="row" role="group" aria-label={t("Fill in for a provider")}>
        {PROVIDERS.map((p) => <button key={p.label} type="button" className="btn sm" aria-pressed={url === p.url} onClick={() => { setUrl(p.url); setHint(t(p.hint)); if (!name) setName(p.label); }}>{p.label}</button>)}
      </div>
      <form className="form-grid g2" onSubmit={(e) => { e.preventDefault(); void submit(); }}>
        <Field className="span-all" label={t("Server address")} hint={hint || undefined}>
          <input value={url} onChange={(e) => { setUrl(e.target.value); setElsewhere(null); }} placeholder="https://dav.example.com" autoComplete="off" spellCheck={false} required />
        </Field>
        <Field label={t("User name")}><input value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="off" spellCheck={false} required /></Field>
        <Field label={t("Password")} hint={t("Stored encrypted. An app password where your provider offers one.")}><input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" required /></Field>
        <Field label={t("Name")} optional hint={t("Shown above its calendars.")}><input value={name} onChange={(e) => setName(e.target.value)} /></Field>
        <div className="row span-all">
          <button className="btn primary" disabled={busy || !url || !username || !password}>{busy ? t("Looking for calendars…") : t("Connect")}</button>
          <button type="button" className="btn" onClick={onCancel}>{t("Cancel")}</button>
        </div>
      </form>
      {elsewhere && (
        <div className="note warning stack" role="alert">
          <span>{tNode("Calendar and contacts requests for this address go to another server, {address}. Use that server instead? Your user name and password will be sent to it.", { address: <b>{elsewhere.to}</b> })}</span>
          <div className="row">
            <button type="button" className="btn primary" disabled={busy} onClick={() => { const to = elsewhere.to; setUrl(to); submit(to); }}>{t("Use this server")}</button>
            <button type="button" className="btn" disabled={busy} onClick={() => setElsewhere(null)}>{t("Don't use it")}</button>
          </div>
        </div>
      )}
      {note}
    </section>
  );
}

function AccountCard({ account: a, host, onChanged }: { account: DavAccount; host?: string; onChanged: () => void }) {
  const toast = useToast();
  const dialog = useDialog();
  const { run: run0, busy, note } = useRun();
  const run = async (fn: () => Promise<unknown>, ok?: string) => { if (await run0(fn, ok)) onChanged(); };
  // a calendar or address book switched on or off, or a new colour: saved at once
  const patch = (id: string, body: object) => run(() => api(`/dav/collections/${id}`, { method: "PATCH", body: JSON.stringify(body) }), t("Saved"));
  const refresh = () => run(async () => { const r = await api<{ synced: number | null }>(`/dav/accounts/${a.id}/refresh`, { method: "POST" }); if (r.synced !== null) toast({ kind: "success", message: t("Up to date · {contacts}", { contacts: tn("{count} contact", "{count} contacts", r.synced) }) }); });
  const rename = async () => { const n = await dialog.prompt({ title: t("Rename calendar server"), label: t("Name"), initial: a.name, confirmLabel: t("Rename") }); if (n?.trim() && n.trim() !== a.name) run(() => api(`/dav/accounts/${a.id}`, { method: "PATCH", body: JSON.stringify({ name: n.trim() }) }), t("Renamed")); };
  const password = async () => { const p = await dialog.prompt({ title: t("New password for {user}", { user: a.username }), label: t("Password"), type: "password", confirmLabel: t("Save") }); if (p) run(() => api(`/dav/accounts/${a.id}`, { method: "PATCH", body: JSON.stringify({ password: p }) }), t("Password saved")); };
  const remove = async () => {
    if (await dialog.confirm({ title: t("Disconnect {name}?", { name: a.name }), message: t("Its calendars leave the calendar here and its contacts leave the suggestions. Nothing is deleted on the server."), confirmLabel: t("Disconnect"), danger: true }))
      run(() => api(`/dav/accounts/${a.id}`, { method: "DELETE" }), t("Disconnected {name}", { name: a.name }));
  };
  return (
    <section className="card">
      <div className="row spread">
        <div className="shrink">
          <h3>{a.name}</h3>
          <span className="hint sm">{a.useNextcloud ? `${t("Your Nextcloud connection ({user})", { user: a.username })}${host ? ` · ${host}` : ""}` : `${a.username} · ${a.url}`}</span>
        </div>
        <div className="row">
          <button className="btn sm" disabled={busy} onClick={refresh}><Icon name="refresh" size={14} /> {t("Refresh")}</button>
          <button className="btn sm" disabled={busy} aria-label={t("Rename {name}…", { name: a.name })} onClick={rename}>{t("Rename…")}</button>
          {!a.useNextcloud && <button className="btn sm" disabled={busy} onClick={password}>{t("New password…")}</button>}
          <button className="btn sm danger" disabled={busy} onClick={remove}>{t("Disconnect…")}</button>
        </div>
      </div>
      {a.error && <div className="note error" role="alert">{serverText(a.error)}</div>}
      {a.calendars.length > 0 && <h4 className="settings-subhead">{t("Calendars")}</h4>}
      {a.calendars.map((c) => (
        <div key={c.id} className="dav-row">
          <label className="check-row grow">
            <input type="checkbox" checked={c.enabled} disabled={busy} onChange={(e) => patch(c.id, { enabled: e.target.checked })} />
            <span>{c.name}{c.tasks && <span className="hint"> · {c.events === false ? t("task list (in Tasks)") : t("also tasks")}</span>}{c.readOnly && <span className="hint"> · {t("read-only")}</span>}{c.invitationsFor.length > 0 && <span className="hint"> · {t("invitations from {accounts}", { accounts: c.invitationsFor.join(", ") })}</span>}</span>
          </label>
          <input type="color" className="color-input" aria-label={t("Colour of {name}", { name: c.name })} value={c.color || "#1c58d9"} disabled={busy} onChange={(e) => patch(c.id, { color: e.target.value })} />
        </div>
      ))}
      {a.addressBooks.length > 0 && <h4 className="settings-subhead">{t("Address books")}</h4>}
      {a.addressBooks.map((b) => (
        <div key={b.id}>
          <label className="check-row dav-row">
            <input type="checkbox" checked={b.enabled} disabled={busy} onChange={(e) => patch(b.id, { enabled: e.target.checked })} />
            <span className="grow">{b.name}</span><span className="hint sm">{b.enabled ? tn("{count} contact", "{count} contacts", b.contacts) : t("not used")}</span>
          </label>
          {b.error && <div className="note error">{t("Could not be read: {error}", { error: serverText(b.error) })}</div>}
        </div>
      ))}
      {a.calendars.length === 0 && a.addressBooks.length === 0 && <EmptyState small icon="calendar" title={t("No calendars or address books")} text={t("The server lists none for this user.")} />}
      {note}
    </section>
  );
}
