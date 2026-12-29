import { useEffect, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { Field, useLoad, useRun } from "./settingsKit.tsx";
import { t, tNode } from "./i18n.ts";
import { REMINDERS } from "./calendarDates.ts";

/** Settings > Calendars and contacts > Reminders: the reminder new events start with (saved as it is chosen). */
export function ReminderSettings() {
  const [value, setValue] = useState<string | null>(null);
  const { run, busy, note } = useRun();
  const loaded = useLoad(() => api<{ defaultReminder: number | null }>("/calendar/settings").then((s) => setValue(String(s.defaultReminder))), []);
  const change = (v: string) => {
    const before = value;
    setValue(v);
    run(async () => { await api("/calendar/settings", { method: "PATCH", body: JSON.stringify({ defaultReminder: v === "null" ? null : Number(v) }) }); }, t("Default reminder saved"))
      .then((ok) => { if (!ok) setValue(before); });
  };
  return (
    <section className="card">
      <h3 className="same">{t("Reminders")}</h3>
      {loaded.view(t("Loading reminders…"))}
      {value !== null && (
          <Field label={t("Default reminder for new events")} hint={t("All-day events start without one. You can change it for each event.")}>
            <select value={value} disabled={busy} onChange={(e) => change(e.target.value)}>
              {REMINDERS.map((r) => <option key={String(r.value)} value={String(r.value)}>{t(r.label)}</option>)}
            </select>
          </Field>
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
      <p className="hint">{t("Invitations in your mail are added to a calendar as unanswered. Answer in the message or in the calendar; the reply is sent for you.")}</p>
      {accounts.map((a) => <AccountInvitations key={a.id} account={a} cals={cals} version={version} />)}
    </section>
  );
}

/** One account's choice, saved as it is made: a calendar, or not to add them (they can still be added from the message). */
function AccountInvitations({ account, cals, version }: { account: AccountSummary; cals: Cal[]; version: number }) {
  const [s, setS] = useState<State | null>(null);
  const { run, busy, note, setErr } = useRun();
  const load = async () => setS(await api<State>(`/accounts/${account.id}/calendar`));
  useEffect(() => { load().catch((e) => setErr(e.message)); }, [account.id, version]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!s) return note;
  const link = `/accounts/${account.id}/calendar`;
  const into = s.collectionId ?? (s.isDefault ? cals.find((c) => c.name === s.calendarName)?.id : undefined);
  // KEPT: a calendar that isn't among those here (one set up before they were connected here, or read-only by now)
  const value = !s.linked || !s.autoImport ? NONE : cals.some((c) => c.id === into) ? into! : KEPT;
  const change = (v: string) => run(async () => {
    if (v === NONE) await api(link, { method: "DELETE" });
    else await api(`${link}/collection`, { method: "PUT", body: JSON.stringify({ collectionId: v, autoImport: true }) });
    await load();
  }, v === NONE ? t("Invitations are no longer added") : t("Invitations to {account} go to this calendar", { account: account.name }));
  const twice = (c: Cal) => cals.some((k) => k.id !== c.id && k.name === c.name);
  return (
    <>
      <Field label={account.name} hint={account.name !== account.email ? account.email : undefined}>
        <select aria-label={t("Calendar for invitations to {account}", { account: account.name })} value={value} disabled={busy} onChange={(e) => change(e.target.value)}>
          {value === KEPT && <option value={KEPT} disabled>{t("Add to {calendar}", { calendar: s.calendarName || t("a calendar") })}</option>}
          {cals.map((c) => <option key={c.id} value={c.id}>{t("Add to {calendar}", { calendar: twice(c) ? `${c.name} (${c.account})` : c.name })}</option>)}
          <option value={NONE}>{t("Don't add")}</option>
        </select>
      </Field>
      {s.legacy && s.autoImport && (
        <div className="note warning">
          {tNode("Invitations go to {calendar} at {server}, set up before calendars were connected here. That keeps working; choose a calendar above to switch.", { calendar: <b>{s.calendarName || t("a calendar")}</b>, server: `${s.baseUrl}${s.username ? ` (${s.username})` : ""}` })}
        </div>
      )}
      {note}
    </>
  );
}
const NONE = "none", KEPT = "kept";
