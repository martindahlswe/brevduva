import { Fragment, useEffect, useState } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { useToast } from "./ui.tsx";
import { openTalk, talkLinkIn } from "./talk.ts";
import { meetingIn, openMeeting, placeWithout } from "./meetingLink.ts";
import { ncBaseUrls, useNc } from "./nc.ts";
import { fmtDayTimes, fmtFullDate, fmtWith } from "./format.ts";
import { N_, serverText, t, tn } from "./i18n.ts";
import { openSettingsWindow } from "./popout.ts";

/** Settings › Calendars and contacts, where a calendar for invitations is connected or chosen; in a window of its own
 *  from a message that has one (as MakeFilter's editor). */
function openCalendarSettings() {
  if (new URLSearchParams(location.search).has("message")) openSettingsWindow({ kind: "dav" });
  else window.dispatchEvent(new CustomEvent("brevduva:open-settings", { detail: { kind: "dav" } }));
}

interface Invite {
  method: string; summary: string; start: string; end: string; allDay: boolean; location: string; status: string;
  organizer: { email: string; name: string } | null; attendees: number; invited?: Person[]; startAt?: number | null; endAt?: number | null; newer?: boolean; description?: string; linked: boolean; calendarName: string; imported: string | null; answer: string; calendarAppUrl: string | null; inApp?: boolean;
}

interface Person { email: string; name: string; answer: string; organizer: boolean }

const STAMP: Intl.DateTimeFormatOptions = { day: "numeric", month: "short", year: "numeric", hour: "numeric", minute: "2-digit" };

/** When it is, in this computer's time: the core works the moment out with the invitation's own time zones
 * (`startAt`/`endAt`). Without one (all-day, floating, unreadable) the time as written: "2026-12-01T10:00:00Z",
 * "2026-12-01T10:00:00 Europe/Stockholm" (shown as that zone's wall clock, with its name) or "2026-12-01". */
export function when(i: Pick<Invite, "start" | "end" | "startAt" | "endAt">) {
  if (i.startAt != null) { // within one day, the usual case: the day once, then the times
    const a = new Date(i.startAt), b = i.endAt != null ? new Date(i.endAt) : null;
    if (!b || b.toDateString() === a.toDateString()) return fmtDayTimes(a, b);
  }
  const f = (s: string, at: number | null | undefined) => {
    if (at != null) return fmtWith(new Date(at), STAMP);
    if (!s) return "";
    // a date alone is a day, not a moment: read in this computer's zone so it doesn't move to the day before
    const day = s.match(/^(\d{4})-(\d{2})-(\d{2})$/);
    if (day) return fmtFullDate(new Date(+day[1]!, +day[2]! - 1, +day[3]!));
    const zoned = s.match(/^(.*?)(?: (.+))?$/)!;
    const utc = zoned[1]!.endsWith("Z");
    // the wall clock as written: read as UTC and shown as UTC, so this computer's zone doesn't shift it
    const d = new Date(utc || !zoned[2] ? zoned[1]! : zoned[1]! + "Z");
    if (isNaN(+d)) return s;
    return fmtWith(d, { ...STAMP, ...(zoned[2] && !utc ? { timeZone: "UTC" } : {}) }) + (zoned[2] ? ` (${zoned[2]})` : "");
  };
  return i.end && i.end !== i.start ? t("{start} to {end}", { start: f(i.start, i.startAt), end: f(i.end, i.endAt) }) : f(i.start, i.startAt);
}

const ANSWER_WORDS: Record<string, string> = { accepted: N_("going"), tentative: N_("maybe"), declined: N_("not going"), delegated: N_("delegated") };

/** Who is invited, the organizer first, each with their answer as the invitation has it. */
function People({ people }: { people: Person[] }) {
  return (
    <ul className="invite-people" style={{ margin: "4px 0 0", paddingLeft: 18 }}>
      {people.map((p) => (
        <li key={p.email + (p.organizer ? "*" : "")} className="hint">
          <span title={p.email}>{p.name || p.email}</span>
          {p.organizer ? ` (${t("organizer")})` : ANSWER_WORDS[p.answer] ? ` (${t(ANSWER_WORDS[p.answer]!)})` : ""}
        </li>
      ))}
    </ul>
  );
}

type Answer = "accepted" | "tentative" | "declined";
/** The same words as the calendar's own answer buttons. */
const ANSWERS: { value: Answer; label: string }[] = [{ value: "accepted", label: N_("Going") }, { value: "tentative", label: N_("Maybe") }, { value: "declined", label: N_("Not going") }];

/** A calendar invitation in a message: what it is, and whether it is in your calendar yet. */
export function InviteBanner({ messageId, from }: { messageId: string; /** who sent the message: the organizer is named only when it is someone else */ from?: string }) {
  const toast = useToast();
  const [inv, setInv] = useState<Invite | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [showPeople, setShowPeople] = useState(false);
  const nc = useNc();
  const load = () => api<Invite | null>(`/messages/${messageId}/invite`).then(setInv).catch(() => setInv(null));
  useEffect(() => { load(); const h = () => load(); window.addEventListener("brevduva:refresh", h); return () => window.removeEventListener("brevduva:refresh", h); }, [messageId]);
  if (!inv) return null;
  const cancelled = inv.method === "CANCEL" || inv.status === "CANCELLED";
  const meeting = cancelled ? null : talkLinkIn(ncBaseUrls(nc), inv.location, inv.description); // a Talk meeting on the user's own Nextcloud
  const online = cancelled || meeting ? null : meetingIn(inv.location, inv.description); // or a Teams or Google Meet one
  const place = meeting && inv.location.trim() === meeting ? t("Talk meeting") : online ? [placeWithout(inv.location, online), online.short].filter(Boolean).join(" · ") : inv.location;
  const add = async () => {
    setBusy(true);
    try { await api(`/messages/${messageId}/invite/add`, { method: "POST" }); toast({ kind: "success", message: inv.newer ? t("Your calendar now has this version.") : t("Added to your calendar as tentative.") }); await load(); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
    setBusy(false);
  };
  // answering also adds it to the calendar first when it is not there; the organizer gets the answer from the calendar
  // server when it sends them itself, else by mail from here
  const answer = async (a: Answer) => {
    setBusy(true);
    try {
      const r = await api<{ invitationError?: string } | undefined>(`/messages/${messageId}/invite/answer`, { method: "POST", body: JSON.stringify({ answer: a }) });
      toast({ kind: "success", message: t("Answered: {answer}.", { answer: t(ANSWERS.find((x) => x.value === a)!.label) }) });
      if (r?.invitationError) toast({ kind: "error", ttl: 15000, message: serverText(r.invitationError) });
      await load();
    }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
    setBusy(false);
  };
  const removed = inv.answer === "removed";
  const canAnswer = inv.linked && !cancelled && inv.imported !== "cancelled";
  const other = inv.organizer && inv.organizer.email.toLowerCase() !== from?.toLowerCase() ? inv.organizer : null;
  const count = inv.invited?.length || (inv.attendees > 1 ? inv.attendees : 0);
  const details = [
    place,
    other && t("from {who}", { who: other.name || other.email }),
    count > 0 && (inv.invited?.length
      ? <button className="btn link inline" style={{ font: "inherit" }} aria-expanded={showPeople} onClick={() => setShowPeople((v) => !v)}>{tn("{count} person", "{count} people", count)}</button>
      : tn("{count} person", "{count} people", count)),
  ].filter(Boolean);
  const actions = [
    canAnswer && (
      <div key="answer" className="seg" role="group" aria-label={t("Your answer")}>
        {ANSWERS.map((a) => <button key={a.value} className={inv.answer === a.value ? "on" : ""} aria-pressed={inv.answer === a.value} disabled={busy} onClick={() => answer(a.value)}>{t(a.label)}</button>)}
      </div>
    ),
    meeting && <button key="talk" className="btn sm primary" onClick={() => openTalk(meeting, toast, inv.summary)}><Icon name="video" size={14} /> {t("Join meeting")}</button>,
    online && <button key="online" className="btn sm primary" title={online.url} onClick={() => openMeeting(online.url)}><Icon name="video" size={14} /> {t("Join meeting")}</button>,
    inv.linked && inv.newer && !removed && <button key="update" className="btn sm primary" disabled={busy} onClick={add}>{t("Apply update")}</button>,
    inv.linked && (!inv.imported || removed) && !cancelled && <button key="add" className="btn sm" disabled={busy} onClick={add}>{t("Add to calendar")}</button>,
    inv.imported && !removed && inv.inApp && <button key="show" className="btn sm" onClick={() => window.dispatchEvent(new CustomEvent("brevduva:show-date", { detail: inv.start.slice(0, 10) }))}>{t("Show in calendar")}</button>,
    inv.imported && !removed && !inv.inApp && inv.calendarAppUrl && <a key="open" className="btn sm" href={inv.calendarAppUrl} target="_blank" rel="noreferrer">{t("Open calendar")}</a>,
    !inv.linked && !cancelled && <button key="set-up" className="btn sm" onClick={openCalendarSettings}>{t("Calendars and contacts…")}</button>,
  ].filter(Boolean);
  return (
    <div className={`sec inv ${cancelled ? "bad" : "ok"}`} role="group" aria-label={t("Invitation")}>
      <Icon name="calendar" size={18} />
      <div className="inv-main">
        <b>{cancelled ? t("Cancelled: {title}", { title: inv.summary || t("(no title)") }) : inv.summary || t("(no title)")}</b>
        <div className="hint">{when(inv)}</div>
        {details.length > 0 && <div className="hint">{details.map((d, i) => <Fragment key={i}>{i > 0 && " · "}{d}</Fragment>)}</div>}
        {showPeople && inv.invited && <People people={inv.invited} />}
        <div className="hint inv-state">
          {inv.newer && !removed ? t("This update isn't in your calendar yet: it changes an event that's already there, and your mail server didn't confirm it comes from the organizer.")
            : inv.imported ? (inv.imported === "cancelled" ? t("Marked as cancelled in your calendar.")
            : inv.answer === "accepted" ? t("You are going. It is in your calendar.")
            : inv.answer === "declined" ? t("You are not going.")
            : inv.answer === "tentative" ? t("You answered maybe. It is in your calendar.")
            : removed ? t("You removed it from your calendar.")
            : inv.calendarName ? t("In your calendar {calendar}, not answered yet.", { calendar: inv.calendarName }) : t("In your calendar, not answered yet."))
            : inv.linked ? (cancelled ? t("Not in your calendar.") : t("Not in your calendar yet.")) : t("Set up a calendar under Calendars and contacts to add invitations to it and answer them here.")}
        </div>
        {actions.length > 0 && <div className="inv-actions">{actions}</div>}
      </div>
    </div>
  );
}
