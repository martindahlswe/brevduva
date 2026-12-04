import { useEffect, useState } from "react";
import type { AccountSummary } from "@ncmail/shared";
import { api } from "./api.ts";
import { useToast } from "./ui.tsx";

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
  useEffect(() => { api<Cal[]>("/calendar/calendars").then((l) => setCals(l.filter((c) => !c.readOnly))).catch(() => setCals([])); }, [version]);
  if (!accounts.length || !cals?.length) return null; // nothing to choose from yet: the page says to connect a calendar
  return (
    <section className="card">
      <h3>Invitations</h3>
      <p className="hint" style={{ margin: 0 }}>
        When an email with a calendar invitation arrives (in any folder but Sent, Drafts, Junk and Trash), it is added to a calendar
        as a <b>tentative</b> entry, with your answer left open. Invitations as .ics files, older .vcs files and Outlook's winmail.dat
        are all read. If the calendar cannot be reached, it is tried again later. Answer it in the calendar (Going, Maybe or Not
        going): your server sends the reply to the organizer, and the invitation mail is marked as read (and archived when you
        decline). Entries you delete are not added back.
      </p>
      {accounts.map((a) => <AccountInvitations key={a.id} account={a} cals={cals} version={version} />)}
    </section>
  );
}

function AccountInvitations({ account, cals, version }: { account: AccountSummary; cals: Cal[]; version: number }) {
  const toast = useToast();
  const [s, setS] = useState<State | null>(null);
  const [cal, setCal] = useState("");
  const [auto, setAuto] = useState(true);
  const [busy, setBusy] = useState(false), [err, setErr] = useState("");
  const load = async () => {
    const x = await api<State>(`/accounts/${account.id}/calendar`);
    setS(x); setAuto(x.autoImport);
    setCal(x.collectionId ?? cals.find((c) => x.isDefault && c.name === x.calendarName)?.id ?? cals[0]?.id ?? "");
  };
  useEffect(() => { load().catch((e) => setErr(e.message)); }, [account.id, version]);

  const save = async () => {
    setBusy(true); setErr("");
    try {
      await api(`/accounts/${account.id}/calendar/collection`, { method: "PUT", body: JSON.stringify({ collectionId: cal, autoImport: auto }) });
      toast({ kind: "success", message: `Invitations to ${account.name} go to this calendar` });
      await load();
    } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const stop = async () => { setBusy(true); await api(`/accounts/${account.id}/calendar`, { method: "DELETE" }).catch(() => {}); await load(); setBusy(false); };
  if (!s) return err ? <div className="note error">{err}</div> : null;
  const changed = !s.linked || s.isDefault || s.legacy || cal !== s.collectionId || auto !== s.autoImport;

  return (
    <div className="invite-account">
      <div className="nav-heading" style={{ margin: "6px 0 0" }}>
        {account.name} <span className="hint" style={{ textTransform: "none", fontWeight: 400 }}>{account.email}</span>
        {s.linked && s.autoImport && <span className="chip ok" style={{ marginLeft: 8 }}>On</span>}
      </div>
      <div className="form-grid g1">
        <label className="field"><span className="field-label">Add invitations to</span>
          <select aria-label={`Calendar for invitations to ${account.name}`} value={cal} onChange={(e) => setCal(e.target.value)}>
            {cals.map((c) => <option key={c.id} value={c.id}>{c.name} ({c.account})</option>)}
          </select>
          <span className="field-hint">Read-only calendars are not listed.</span></label>
        <label className="check-row"><input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />
          <span><b>Add new invitations automatically</b><span className="field-hint">Invitations that arrive from now on (sent in the last two weeks). You can still add one yourself from the message.</span></span></label>
      </div>
      {s.isDefault && (
        <div className="note">
          No calendar has been chosen for this account, so invitations go to <b>{s.calendarName}</b>, your own default calendar.
          Choose one above to keep it that way, or another.
        </div>
      )}
      {s.legacy && (
        <div className="note warning">
          Invitations go to <b>{s.calendarName || "a calendar"}</b> at {s.baseUrl}{s.username ? ` (${s.username})` : ""}, set up before calendars were connected
          here. That keeps working; choose a calendar above to switch.
        </div>
      )}
      {err && <div className="note error">{err}</div>}
      <div className="row">
        <button className="btn primary" disabled={busy || !cal || !changed} onClick={save}>{s.linked && !s.legacy && !s.isDefault ? "Save changes" : "Use this calendar"}</button>
        {s.linked && s.autoImport && <button className="btn danger" disabled={busy} onClick={stop}>Stop adding invitations</button>}
      </div>
    </div>
  );
}
