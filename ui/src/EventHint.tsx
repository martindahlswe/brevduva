import { lazy, Suspense, useEffect, useState } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { IconButton, useToast } from "./ui.tsx";
import { t } from "./i18n.ts";
import { runJob, useSmartFeature } from "./smart.ts";
import { addDays, myZone, parseDay, ymd } from "./calendarDates.ts";
import { fmtTimeRange, fmtWeekday, fmtShortDate } from "./format.ts";
import type { CalEvent, CalInfo } from "./Calendar.tsx";

// the calendar's own event form, for Edit… (the calendar's code loads only when it is opened)
const EventEditor = lazy(() => import("./Calendar.tsx").then((m) => ({ default: m.EventEditor })));

/**
 * "Add this to your calendar?": one quiet line under the sender when the message proposes a meeting or a time (smart
 * features, the model on this computer). The model only points at the message's own words; the day and time are worked
 * out from them by the service (core smart/when.rs), and a time it guessed (an end nobody named) says so. Add puts it in
 * the first calendar you can write to, Edit… opens the usual event form filled in, × hides it for this message.
 */
export interface ProposedEvent {
  title: string;
  /** "2026-12-31" */
  date: string;
  /** "14:00", or null: all day */
  start: string | null; end: string | null;
  /** the end isn't in the message: an hour after the start */
  endGuessed: boolean;
  place: string;
  /** the message's own words for when */
  whenWords: string;
}
export interface EventResult { event: ProposedEvent | null }

const HIDDEN_KEY = "brevduva.eventHint.hidden";
const MAX_HIDDEN = 300;
/** Messages whose hint was hidden or used: not shown again. */
export function hiddenHints(): string[] {
  try { const v = JSON.parse(localStorage.getItem(HIDDEN_KEY) ?? "[]"); return Array.isArray(v) ? v.filter((x) => typeof x === "string") : []; } catch { return []; }
}
export function hideHint(id: string) {
  const l = hiddenHints().filter((x) => x !== id);
  l.push(id);
  try { localStorage.setItem(HIDDEN_KEY, JSON.stringify(l.slice(-MAX_HIDDEN))); } catch { /* full: shown again next time */ }
}

/** The event's start and end as the calendar takes them: times as moments, a whole day as that day and the next. */
export function eventTimes(e: ProposedEvent): { allDay: boolean; start: string; end: string } {
  if (!e.start || !e.end) return { allDay: true, start: e.date, end: ymd(addDays(parseDay(e.date), 1)) };
  return { allDay: false, start: new Date(`${e.date}T${e.start}`).toISOString(), end: new Date(`${e.date}T${e.end}`).toISOString() };
}

/** What overlaps the proposed time in your calendars (not all-day events, not ones you said no to). */
export function clashes(e: ProposedEvent, events: CalEvent[]): CalEvent[] {
  const w = eventTimes(e);
  if (w.allDay) return [];
  const a = new Date(w.start).getTime(), b = new Date(w.end).getTime();
  return events.filter((x) => !x.allDay && x.myStatus !== "DECLINED" && x.status !== "CANCELLED" && new Date(x.start).getTime() < b && new Date(x.end).getTime() > a);
}

/** "Thu 31 Dec, 14:00–15:00" (the end "about", when it was guessed). */
export function whenLine(e: ProposedEvent): string {
  const day = parseDay(e.date);
  const d = `${fmtWeekday(day)} ${fmtShortDate(day)}`;
  if (!e.start || !e.end) return d;
  const [sh, sm] = e.start.split(":").map(Number), [eh, em] = e.end.split(":").map(Number);
  const range = fmtTimeRange(new Date(day.getFullYear(), day.getMonth(), day.getDate(), sh, sm), new Date(day.getFullYear(), day.getMonth(), day.getDate(), eh, em));
  return `${d}, ${range}`;
}

export function EventHint({ messageId }: { messageId: string }) {
  // the smart features on, a model ready, and this one not turned off (Settings › Smart features)
  const ready = useSmartFeature("smartEventHints");
  const toast = useToast();
  const [event, setEvent] = useState<ProposedEvent | null>(null);
  const [calendars, setCalendars] = useState<CalInfo[]>([]);
  const [clash, setClash] = useState<CalEvent[] | null>(null);
  const [hidden, setHidden] = useState(() => hiddenHints().includes(messageId));
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setEvent(null); setClash(null); setEditing(false);
    setHidden(hiddenHints().includes(messageId));
    if (!ready || hiddenHints().includes(messageId)) return;
    let live = true;
    const job = runJob<EventResult>({ kind: "event", messageIds: [messageId] }, () => {});
    (async () => {
      const j = await job.done;
      const e = j.status === "done" ? j.result?.event : null;
      // a day gone by since the answer was kept: nothing to add any more
      if (!live || !e || e.date < ymd(new Date())) return;
      const cals = (await api<CalInfo[]>("/calendar/calendars").catch(() => [] as CalInfo[])).filter((c) => c.enabled && !c.readOnly);
      if (!live || !cals.length) return;
      setCalendars(cals); setEvent(e);
      const w = eventTimes(e);
      if (w.allDay) return;
      const r = await api<{ events: CalEvent[] }>(`/calendar/events?from=${encodeURIComponent(w.start)}&to=${encodeURIComponent(w.end)}`).catch(() => null);
      if (live && r) setClash(clashes(e, r.events));
    })().catch(() => {});
    return () => { live = false; job.cancel(); };
  }, [messageId, ready]);

  if (!event || hidden || !ready) return null;
  const hide = () => { hideHint(messageId); setHidden(true); };
  const add = async () => {
    setBusy(true);
    try {
      const w = eventTimes(event);
      const r = await api<{ queued?: boolean }>("/calendar/events", { method: "POST", body: JSON.stringify({
        calendarId: calendars[0]!.id, title: event.title, location: event.place, ...w, ...(w.allDay ? {} : { timeZone: myZone() }),
      }) });
      toast({ kind: "success", message: r.queued ? t("Saved here; it goes to the calendar server when it can be reached") : t("Added to {calendar}", { calendar: calendars[0]!.name }) });
      hide();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
    setBusy(false);
  };
  const free = clash === null ? null : clash.length === 0 ? t("you're free") : t("clashes with {event}", { event: clash[0]!.title || t("an event") });
  const parts = [whenLine(event) + (event.endGuessed ? ` ${t("(end guessed)")}` : ""), event.place, free].filter(Boolean);
  return (
    <div className="smart-hint" role="group" aria-label={t("Add this to your calendar?")} title={t("Made on this computer from the words “{words}”", { words: event.whenWords })}>
      <Icon name="calendar" size={14} />
      <span className="what"><b>{event.title}</b> <span className="hint">· {parts.join(" · ")}</span></span>
      <button className="btn sm" disabled={busy} onClick={add} title={t("Adds it to {calendar}", { calendar: calendars[0]!.name })}>{t("Add to calendar")}</button>
      <button className="btn sm ghost" disabled={busy} onClick={() => setEditing(true)}>{t("Edit…")}</button>
      <IconButton icon="x" size={14} label={t("Not now")} onClick={hide} />
      {editing && (
        <Suspense fallback={null}>
          <EventEditor calendars={calendars} init={{ title: event.title, location: event.place, ...draftTimes(event) }}
            onClose={() => setEditing(false)} onSaved={() => { setEditing(false); hide(); }} />
        </Suspense>
      )}
    </div>
  );
}

/** The editor's fields for the proposed time. */
function draftTimes(e: ProposedEvent) {
  return e.start && e.end
    ? { allDay: false, startDate: e.date, startTime: e.start, endDate: e.date, endTime: e.end }
    : { allDay: true, startDate: e.date, startTime: "09:00", endDate: e.date, endTime: "10:00" };
}
