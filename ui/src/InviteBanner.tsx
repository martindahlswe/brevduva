import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { useToast } from "./ui.tsx";
import { openTalk, talkLinkIn } from "./talk.ts";
import { meetingIn, openMeeting, placeWithout } from "./meetingLink.ts";
import { useNc } from "./nc.ts";
import { fmtFullDate, fmtWith } from "./format.ts";

interface Invite {
  method: string; summary: string; start: string; end: string; allDay: boolean; location: string; status: string;
  organizer: { email: string; name: string } | null; attendees: number; description?: string; linked: boolean; calendarName: string; imported: string | null; answer: string; calendarAppUrl: string | null; inApp?: boolean;
}

/** "2026-12-01T10:00:00Z" / "2026-12-01T10:00:00 Europe/Stockholm" / "2026-12-01" -> readable */
function when(i: Invite) {
  const f = (s: string) => {
    if (!s) return "";
    const day = /^\d{4}-\d{2}-\d{2}$/.test(s);
    const zoned = s.match(/^(.*?)(?: (.+))?$/)!;
    const d = new Date(zoned[1]!);
    if (isNaN(+d)) return s;
    return day ? fmtFullDate(d) : fmtWith(d, { day: "numeric", month: "short", year: "numeric", hour: "numeric", minute: "2-digit", ...(zoned[2] && !zoned[1]!.endsWith("Z") ? { timeZone: "UTC" } : {}) }) + (zoned[2] ? ` (${zoned[2]})` : "");
  };
  return i.end && i.end !== i.start ? `${f(i.start)} to ${f(i.end)}` : f(i.start);
}

type Answer = "accepted" | "tentative" | "declined";
/** The same words as the calendar's own answer buttons. */
const ANSWERS: { value: Answer; label: string }[] = [{ value: "accepted", label: "Going" }, { value: "tentative", label: "Maybe" }, { value: "declined", label: "Not going" }];

/** A calendar invitation in a message: what it is, and whether it is in your calendar yet. */
export function InviteBanner({ messageId }: { messageId: string }) {
  const toast = useToast();
  const [inv, setInv] = useState<Invite | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const nc = useNc();
  const load = () => api<Invite | null>(`/messages/${messageId}/invite`).then(setInv).catch(() => setInv(null));
  useEffect(() => { load(); const h = () => load(); window.addEventListener("brevduva:refresh", h); return () => window.removeEventListener("brevduva:refresh", h); }, [messageId]);
  if (!inv) return null;
  const cancelled = inv.method === "CANCEL" || inv.status === "CANCELLED";
  const meeting = cancelled ? null : talkLinkIn(nc.baseUrl, inv.location, inv.description); // a Talk meeting on the user's own Nextcloud
  const online = cancelled || meeting ? null : meetingIn(inv.location, inv.description); // or a Teams or Google Meet one
  const place = meeting && inv.location.trim() === meeting ? "Talk meeting" : online ? [placeWithout(inv.location, online), online.short].filter(Boolean).join(" · ") : inv.location;
  const add = async () => {
    setBusy(true);
    try { await api(`/messages/${messageId}/invite/add`, { method: "POST" }); toast({ kind: "success", message: "Added to your calendar as tentative." }); await load(); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
    setBusy(false);
  };
  // answering also adds it to the calendar first when it is not there; the calendar server sends the reply to the organizer
  const answer = async (a: Answer) => {
    setBusy(true);
    try { await api(`/messages/${messageId}/invite/answer`, { method: "POST", body: JSON.stringify({ answer: a }) }); toast({ kind: "success", message: `Answered: ${ANSWERS.find((x) => x.value === a)!.label}.` }); await load(); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
    setBusy(false);
  };
  const removed = inv.answer === "removed";
  const canAnswer = inv.linked && !cancelled && inv.imported !== "cancelled";
  return (
    <div className={`sec ${cancelled ? "bad" : "ok"}`} style={{ alignItems: "center", flexWrap: "wrap" }}>
      <Icon name="calendar" size={18} />
      <div style={{ flex: 1, minWidth: 0 }}>
        <b>{cancelled ? "Cancelled: " : "Invitation: "}{inv.summary || "(no title)"}</b>
        <div className="hint">{when(inv)}{place ? ` · ${place}` : ""}{inv.organizer ? ` · from ${inv.organizer.name || inv.organizer.email}` : ""}{inv.attendees > 1 ? ` · ${inv.attendees} people` : ""}</div>
        <div className="hint" style={{ marginTop: 2 }}>
          {inv.imported ? (inv.imported === "cancelled" ? "Marked as cancelled in your calendar."
            : inv.answer === "accepted" ? "You are going. It is in your calendar."
            : inv.answer === "declined" ? "You are not going."
            : inv.answer === "tentative" ? "You answered maybe. It is in your calendar."
            : removed ? "You removed it from your calendar."
            : <>In your calendar{inv.calendarName ? ` (${inv.calendarName})` : ""} as tentative, not answered yet.</>)
            : inv.linked ? (cancelled ? "Not in your calendar." : "Not in your calendar yet.") : "Choose a calendar for invitations under Settings › Calendars and contacts › Invitations to add and answer them here."}
        </div>
      </div>
      {meeting && <button className="btn sm primary" onClick={() => openTalk(meeting, toast, inv.summary)}><Icon name="video" size={14} /> Join meeting</button>}
      {online && <button className="btn sm primary" title={online.url} onClick={() => openMeeting(online.url)}><Icon name="video" size={14} /> Join meeting</button>}
      {canAnswer && (
        <div className="seg" role="group" aria-label="Your answer">
          {ANSWERS.map((a) => <button key={a.value} className={inv.answer === a.value ? "on" : ""} aria-pressed={inv.answer === a.value} disabled={busy} onClick={() => answer(a.value)}>{a.label}</button>)}
        </div>
      )}
      {inv.linked && (!inv.imported || removed) && !cancelled && <button className="btn sm" disabled={busy} onClick={add}>Add to calendar</button>}
      {inv.imported && inv.answer !== "removed" && inv.inApp && <button className="btn sm" onClick={() => window.dispatchEvent(new CustomEvent("brevduva:show-date", { detail: inv.start.slice(0, 10) }))}>Show in calendar</button>}
      {inv.imported && inv.answer !== "removed" && !inv.inApp && inv.calendarAppUrl && <a className="btn sm" href={inv.calendarAppUrl} target="_blank" rel="noreferrer">Open calendar</a>}
    </div>
  );
}
