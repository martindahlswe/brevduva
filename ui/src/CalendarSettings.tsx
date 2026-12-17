import { useEffect, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { useDialog } from "./ui.tsx";
import { Field, SaveBar, useRun, useUnsaved } from "./settingsKit.tsx";
import { N_, t, tNode } from "./i18n.ts";

/** The reminders the event editor offers (minutes before the start; null: none). Labels are shown with t(). */
export const REMINDERS: { value: number | null; label: string }[] = [
  { value: null, label: N_("None") }, { value: 0, label: N_("At the start") }, { value: 5, label: N_("5 minutes before") }, { value: 10, label: N_("10 minutes before") },
  { value: 15, label: N_("15 minutes before") }, { value: 30, label: N_("30 minutes before") }, { value: 60, label: N_("1 hour before") }, { value: 120, label: N_("2 hours before") },
  { value: 1440, label: N_("1 day before") }, { value: 2880, label: N_("2 days before") },
];

/** Settings > Calendars and contacts > Reminders: the reminder new events start with (saved as it is chosen). */
export function ReminderSettings() {
  const [value, setValue] = useState<string | null>(null);
  const { run, busy, note, setErr } = useRun();
  useEffect(() => { api<{ defaultReminder: number | null }>("/calendar/settings").then((s) => setValue(String(s.defaultReminder))).catch((e) => setErr(e.message)); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const change = (v: string) => {
    const before = value;
    setValue(v);
    run(async () => { await api("/calendar/settings", { method: "PATCH", body: JSON.stringify({ defaultReminder: v === "null" ? null : Number(v) }) }); }, t("Default reminder saved"))
      .then((ok) => { if (!ok) setValue(before); });
  };
  return (
    <section className="card">
      <h3>{t("Reminders")}</h3>
      {value !== null && (
        <div className="form-grid g1">
          <Field label={t("Default reminder for new events")} hint={t("All-day events start without one. You can change it for each event.")}>
            <select value={value} disabled={busy} onChange={(e) => change(e.target.value)}>
              {REMINDERS.map((r) => <option key={String(r.value)} value={String(r.value)}>{t(r.label)}</option>)}
            </select>
          </Field>
        </div>
      )}
      {note}
    </section>
  );
}

interface State { linked: boolean; isDefault: boolean; collectionId: string | null; legacy: boolean; baseUrl: string; username: string; calendarName: string; autoImport: boolean }
interface Cal { id: string; name: string; color: string; enabled: boolean; readOnly: boolean; account: string }

/**
 * Settings > Calendars and contacts > Invitations: which calendar each mail account's invitations go into. The calendars are
 * the ones connected on the same page, the same ones the calendar shows; with none chosen, the user's own default calendar.
 * A link made before that (its own server and password) keeps working until another calendar is chosen here.
 * `version` changes when the calendars above change, so the lists are read again.
 */
export function InvitationSettings({ accounts, version }: { accounts: AccountSummary[]; version: number }) {
  const [cals, setCals] = useState<Cal[] | null>(null);
  const [err, setErr] = useState("");
  useEffect(() => { api<Cal[]>("/calendar/calendars").then((l) => { setErr(""); setCals(l.filter((c) => !c.readOnly)); }).catch((e) => { setErr(e.message); setCals([]); }); }, [version]);
  if (err) return <section className="card"><h3>{t("Invitations")}</h3><div className="note error" role="alert">{err}</div></section>;
  if (!accounts.length || !cals?.length) return null; // nothing to choose from yet: the page says to connect a calendar
  return (
    <section className="card">
      <h3>{t("Invitations")}</h3>
      <p className="hint">
        {tNode("When an email with a calendar invitation arrives (in any folder but Sent, Drafts, Junk and Trash), it is added to a calendar as a {tentative} entry, with your answer left open. Invitations as .ics files, older .vcs files and Outlook's winmail.dat are all read. If the calendar cannot be reached, it is tried again later. Answer it in the calendar (Going, Maybe or Not going): your server sends the reply to the organizer, and the invitation mail is marked as read and moved to the trash, so the inbox only holds what is still unanswered. Entries you delete are not added back.", { tentative: <b>{t("tentative")}</b> })}
      </p>
      {accounts.map((a) => <AccountInvitations key={a.id} account={a} cals={cals} version={version} />)}
    </section>
  );
}

function AccountInvitations({ account, cals, version }: { account: AccountSummary; cals: Cal[]; version: number }) {
  const dialog = useDialog();
  const [s, setS] = useState<State | null>(null);
  const [cal, setCal] = useState("");
  const [auto, setAuto] = useState(true);
  const [stored, setStored] = useState({ cal: "", auto: true }); // what the server has, to tell edits apart
  const { run, busy, note, setErr } = useRun();
  const load = async () => {
    const x = await api<State>(`/accounts/${account.id}/calendar`);
    const c = x.collectionId ?? cals.find((k) => x.isDefault && k.name === x.calendarName)?.id ?? cals[0]?.id ?? "";
    setS(x); setAuto(x.autoImport); setCal(c); setStored({ cal: c, auto: x.autoImport });
  };
  useEffect(() => { load().catch((e) => setErr(e.message)); }, [account.id, version]); // eslint-disable-line react-hooks/exhaustive-deps
  const dirty = !!s && (cal !== stored.cal || auto !== stored.auto);
  useUnsaved(dirty, t("the invitations for {account}", { account: account.name }), t("You changed where its invitations go but haven't saved it."));

  const save = () => run(async () => {
    await api(`/accounts/${account.id}/calendar/collection`, { method: "PUT", body: JSON.stringify({ collectionId: cal, autoImport: auto }) });
    await load();
  }, t("Invitations to {account} go to this calendar", { account: account.name }));
  const stop = async () => {
    if (await dialog.confirm({ title: t("Stop adding invitations to {account}?", { account: account.name }), message: t("New invitations are no longer added to a calendar. Entries already added stay, and you can still add one yourself from the message."), confirmLabel: t("Stop adding"), danger: true }))
      await run(async () => { await api(`/accounts/${account.id}/calendar`, { method: "DELETE" }); await load(); }, t("Invitations are no longer added"));
  };
  if (!s) return note;
  // not chosen here yet (the default calendar, or a link from before): one click makes the choice
  const unchosen = !s.linked || s.isDefault || s.legacy;

  return (
    <div className="invite-account">
      <h4 className="settings-subhead icon-label">
        {account.name}{account.name !== account.email && <> <span className="hint">{account.email}</span></>}
        {s.linked && s.autoImport && <span className="chip ok">{t("On")}</span>}
      </h4>
      <div className="form-grid g1">
        <Field label={t("Add invitations to")} hint={t("Read-only calendars are not listed.")}>
          <select aria-label={t("Calendar for invitations to {account}", { account: account.name })} value={cal} onChange={(e) => setCal(e.target.value)}>
            {cals.map((c) => <option key={c.id} value={c.id}>{c.name} ({c.account})</option>)}
          </select>
        </Field>
        <label className="check-row"><input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />
          <span><b>{t("Add new invitations automatically")}</b><span className="field-hint">{t("Invitations that arrive from now on (sent in the last two weeks). You can still add one yourself from the message.")}</span></span></label>
      </div>
      {s.isDefault && (
        <div className="note">
          {tNode("No calendar has been chosen for this account, so invitations go to {calendar}, your own default calendar. Choose one above to keep it that way, or another.", { calendar: <b>{s.calendarName}</b> })}
        </div>
      )}
      {s.legacy && (
        <div className="note warning">
          {tNode("Invitations go to {calendar} at {server}, set up before calendars were connected here. That keeps working; choose a calendar above to switch.", { calendar: <b>{s.calendarName || t("a calendar")}</b>, server: `${s.baseUrl}${s.username ? ` (${s.username})` : ""}` })}
        </div>
      )}
      {note}
      {dirty ? (
        <SaveBar busy={busy} canSave={!!cal} onDiscard={() => { setCal(stored.cal); setAuto(stored.auto); setErr(""); }} onSave={save} />
      ) : (unchosen || (s.linked && s.autoImport)) && (
        <div className="row">
          {unchosen && <button className="btn primary" disabled={busy || !cal} onClick={save}>{t("Use this calendar")}</button>}
          {s.linked && s.autoImport && <button className="btn danger" disabled={busy} onClick={stop}>{t("Stop adding invitations…")}</button>}
        </div>
      )}
    </div>
  );
}
