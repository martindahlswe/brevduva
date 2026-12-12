import { useEffect, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api, folderPath, type Folder } from "./api.ts";
import { desktop } from "./embed.ts";
import { Icon } from "./icons.tsx";
import { useRun } from "./settingsKit.tsx";
import { addVips, removeVips, useVips } from "./vips.tsx";

/** Quiet hours (core notices.rs): every evening from `from` to `to` of `days`, and all of each of `allDay`; 0 is Sunday. */
export interface Quiet { on: boolean; from: string; to: string; days: number[]; allDay: number[]; vipsThrough: boolean }
/** The desktop app's notification settings (`/api/desktop/notify`). */
export interface NotifySettings {
  mutedAccounts: string[]; vipOnlyAccounts: string[];
  /** Folder id → announced or not, where it differs from the default (an Inbox: on; any other folder: off). */
  folders: Record<string, boolean>;
  quiet: Quiet; eventReminders: boolean; replyDelay: number;
}

/** Monday first, as the week is shown elsewhere in the app; the numbers are the service's (0 Sunday). */
const DAYS: { n: number; short: string; long: string }[] = [
  { n: 1, short: "Mon", long: "Monday" }, { n: 2, short: "Tue", long: "Tuesday" }, { n: 3, short: "Wed", long: "Wednesday" }, { n: 4, short: "Thu", long: "Thursday" },
  { n: 5, short: "Fri", long: "Friday" }, { n: 6, short: "Sat", long: "Saturday" }, { n: 0, short: "Sun", long: "Sunday" },
];

const isInbox = (f: Folder) => f.specialUse === "\\Inbox" && (f.namespace ?? "personal") === "personal";
/** Whether a folder's new mail is announced: its own choice, else on for an Inbox of your own. */
const folderOn = (s: NotifySettings, f: Folder) => s.folders[f.id] ?? isInbox(f);

/** Days picked as toggle buttons. */
function DayPicker({ label, value, onChange }: { label: string; value: number[]; onChange: (days: number[]) => void }) {
  return (
    <div className="seg" role="group" aria-label={label}>
      {DAYS.map((d) => {
        const on = value.includes(d.n);
        return <button key={d.n} type="button" className={on ? "on" : ""} aria-pressed={on} title={d.long}
          onClick={() => onChange(on ? value.filter((x) => x !== d.n) : [...value, d.n])}>{d.short}</button>;
      })}
    </div>
  );
}

/** Which of an account's folders announce new mail: the Inbox unless switched off, any other (a shared one) when switched on. */
function FolderChoices({ account, settings, change }: { account: AccountSummary; settings: NotifySettings; change: (folders: Record<string, boolean>) => void }) {
  const [folders, setFolders] = useState<Folder[] | null>(null);
  const [open, setOpen] = useState(false);
  useEffect(() => { if (open && !folders) api<Folder[]>(`/accounts/${account.id}/folders`).then(setFolders).catch(() => setFolders([])); }, [open, folders, account.id]);
  const chosen = Object.keys(settings.folders).length;
  const skip = new Set(["\\Sent", "\\Drafts", "\\Trash", "\\Junk", "\\All"]);
  const list = (folders ?? []).filter((f) => f.selectable && !skip.has(f.specialUse ?? ""));
  return (
    <details className="notify-folders" onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
      <summary className="btn link">Choose folders{chosen ? "" : "…"}</summary>
      {open && !folders && <p className="hint">Loading folders…</p>}
      {folders && (
        <div className="check-sub" role="group" aria-label={`Folders of ${account.name} that notify`}>
          {list.map((f) => (
            <label key={f.id} className="check-row">
              <input type="checkbox" checked={folderOn(settings, f)} onChange={(e) => {
                const next = { ...settings.folders };
                // only what differs from the default is kept
                if (e.target.checked === isInbox(f)) delete next[f.id]; else next[f.id] = e.target.checked;
                change(next);
              }} />
              <span>{isInbox(f) ? "Inbox" : folderPath(f)}{f.namespace && f.namespace !== "personal" && <span className="field-hint">{f.sharedOwner ? `Shared by ${f.sharedOwner}` : "Shared folder"}</span>}</span>
            </label>
          ))}
          {!list.length && <p className="hint">No folders yet.</p>}
        </div>
      )}
    </details>
  );
}

/** New mail (for each account and folder), quiet hours and calendar events' reminders as the computer's own notifications. */
export function Notifications({ accounts }: { accounts: AccountSummary[] }) {
  const [on, setOn] = useState<boolean | null>(null);
  const [more, setMore] = useState<NotifySettings | null>(null);
  const { run, note, setErr } = useRun();
  useEffect(() => {
    api<{ notifyNewMail: boolean }>("/prefs").then((p) => setOn(p.notifyNewMail)).catch((e) => setErr(e.message));
    // (only the desktop app shows notifications; an older service has no such settings)
    if (desktop) api<NotifySettings>("/desktop/notify").then(setMore).catch(() => {});
  }, [setErr]);
  if (on === null) return null;
  const change = async (v: boolean) => {
    setOn(v);
    if (!(await run(() => api("/prefs", { method: "PATCH", body: JSON.stringify({ notifyNewMail: v }) }), "Saved"))) setOn(!v);
  };
  const changeMore = async (patch: Partial<Omit<NotifySettings, "quiet">> & { quiet?: Partial<Quiet> }) => {
    if (!more) return;
    const before = more;
    setMore({ ...more, ...patch, quiet: { ...more.quiet, ...patch.quiet } });
    const saved = await run(async () => { setMore(await api<NotifySettings>("/desktop/notify", { method: "PATCH", body: JSON.stringify(patch) })); }, "Saved");
    if (!saved) setMore(before);
  };
  const muted = new Set(more?.mutedAccounts ?? []);
  const vipOnly = new Set(more?.vipOnlyAccounts ?? []);
  const toggle = (set: Set<string>, id: string, has: boolean) => { const next = new Set(set); if (has) next.add(id); else next.delete(id); return [...next]; };
  const q = more?.quiet;
  const mac = desktop?.native?.platform === "darwin";
  return (
    <>
      <section className="card">
        <h3>Notifications</h3>
        <label className="check-row">
          <input type="checkbox" checked={on} onChange={(e) => change(e.target.checked)} />
          <span><b>Show a notification for new mail</b>
            <span className="field-hint">New unread mail in your inboxes appears in your computer's notifications, with the sender and subject, and buttons to reply, archive or mark it as read{mac || desktop?.native?.platform === "win32" ? " (type your reply right in the notification: it is sent as from the composer, with your signature, and can be undone in the Outbox for as long as Undo send allows)" : ""}. It goes away once you read the message.</span></span>
        </label>
        {on && more && (
          <div className="check-sub" role="group" aria-label="New mail from these accounts">
            {accounts.map((a) => (
              <div key={a.id} className="notify-account">
                <label className="check-row">
                  <input type="checkbox" checked={!muted.has(a.id)} onChange={(e) => changeMore({ mutedAccounts: toggle(muted, a.id, !e.target.checked) })} />
                  <span>{a.name}<span className="field-hint">{a.email}</span></span>
                </label>
                {!muted.has(a.id) && (
                  <div className="notify-account-more">
                    <select aria-label={`Which new mail of ${a.name} notifies`} value={vipOnly.has(a.id) ? "vips" : "all"}
                      onChange={(e) => changeMore({ vipOnlyAccounts: toggle(vipOnly, a.id, e.target.value === "vips") })}>
                      <option value="all">All new mail</option>
                      <option value="vips">Only from VIPs</option>
                    </select>
                    <FolderChoices account={a} settings={more} change={(folders) => changeMore({ folders })} />
                  </div>
                )}
              </div>
            ))}
            <span className="field-hint">With the split inbox on, only Important mail in the Inbox notifies; mail from VIPs always does. Switch on a folder to hear about mail that a filter files there, or that arrives in a folder shared with you.</span>
          </div>
        )}
        {more && (
          <label className="check-row">
            <input type="checkbox" checked={more.eventReminders} onChange={(e) => changeMore({ eventReminders: e.target.checked })} />
            <span><b>Remind me of calendar events</b>
              <span className="field-hint">Events with a reminder set appear in your computer's notifications when it is due, with a button to join an online meeting or snooze the reminder for 5 minutes. Reminders missed while the computer was asleep come as one notification.</span></span>
          </label>
        )}
        {note}
      </section>
      {more && q && (
        <section className="card">
          <h3>Quiet hours</h3>
          <label className="check-row">
            <input type="checkbox" checked={q.on} onChange={(e) => changeMore({ quiet: { on: e.target.checked } })} />
            <span><b>No banners or sounds for new mail at these times</b>
              <span className="field-hint">{desktop?.native?.platform === "linux"
                ? "New mail isn't shown as a notification then; the unread count still shows it."
                : "New mail goes quietly into the notification list then, and the unread count still shows it."}</span></span>
          </label>
          {q.on && (
            <div className="check-sub notify-quiet">
              <div className="row" style={{ gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                <label className="row" style={{ gap: 6, alignItems: "center" }}>From <input type="time" value={q.from} required onChange={(e) => e.target.value && changeMore({ quiet: { from: e.target.value } })} /></label>
                <label className="row" style={{ gap: 6, alignItems: "center" }}>to <input type="time" value={q.to} required onChange={(e) => e.target.value && changeMore({ quiet: { to: e.target.value } })} /></label>
              </div>
              <div>
                <span className="field-label">Evenings of</span>
                <DayPicker label="Evenings with quiet hours" value={q.days} onChange={(days) => changeMore({ quiet: { days } })} />
                <span className="field-hint">When the hours end the next morning, that morning is quiet too.</span>
              </div>
              <div>
                <span className="field-label">All day on</span>
                <DayPicker label="Days that are quiet all day" value={q.allDay} onChange={(allDay) => changeMore({ quiet: { allDay } })} />
              </div>
              <label className="check-row">
                <input type="checkbox" checked={q.vipsThrough} onChange={(e) => changeMore({ quiet: { vipsThrough: e.target.checked } })} />
                <span>VIPs still get through<span className="field-hint">Mail from your VIPs notifies as usual during quiet hours.</span></span>
              </label>
            </div>
          )}
          <p className="hint">{mac
            ? "Brevduva's notifications also follow Focus and Do Not Disturb, as every app's do: set those in System Settings > Focus."
            : "These hours are Brevduva's own. Your desktop's Do Not Disturb, where it has one, holds back notifications as well."}</p>
        </section>
      )}
      <VipSettings />
    </>
  );
}

/** The VIPs: added from a sender's right-click menu or a contact's star, listed and removed here, or added by address. */
function VipSettings() {
  const vips = useVips();
  const { run, busy, note } = useRun();
  const [address, setAddress] = useState("");
  if (!vips) return null;
  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    const a = address.trim();
    if (a && (await run(() => addVips([a]), "Added to VIPs"))) setAddress("");
  };
  return (
    <section className="card">
      <h3>VIPs</h3>
      <p className="hint">The people whose mail matters most. Their mail from every account is in <b>VIPs</b> in the sidebar, is always Important in the split inbox, and can be the only mail that notifies, or the only mail that gets through quiet hours. Add someone from a sender's right-click menu, with the star on a contact, or here.</p>
      {vips.vips.length > 0 && (
        <div className="list">
          {vips.vips.map((v) => (
            <div key={v.address} className="list-row">
              <div className="list-row-main">
                <div className="list-row-title"><Icon name="star" size={13} filled className="star-on" /> <b>{v.name || v.address}</b>{v.name && <span className="hint"> {v.address}</span>}</div>
                <div className="row list-row-actions">
                  <button className="btn sm" disabled={busy} onClick={() => run(() => removeVips([v.address]), `${v.name || v.address} is no longer a VIP`)}>Remove</button>
                </div>
              </div>
            </div>
          ))}
        </div>
      )}
      <form className="row" style={{ gap: 8, marginTop: 10 }} onSubmit={add}>
        <input type="email" aria-label="Email address of a new VIP" placeholder="name@example.com" value={address} onChange={(e) => setAddress(e.target.value)} />
        <button className="btn" disabled={busy || !address.trim()}>Add VIP</button>
      </form>
      {note}
    </section>
  );
}
