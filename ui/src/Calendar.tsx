import { Resizer } from "./Resizer.tsx";
import { ShareCalendar } from "./modals.tsx";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useHints } from "./commands.ts";
import { isMac, withHint } from "./shortcuts.ts";
import { createPortal } from "react-dom";
import { api, parseRecipients } from "./api.ts";
import { RecipientInput } from "./RecipientInput.tsx";
import { Icon } from "./icons.tsx";
import { EmptyState, IconButton, useDialog, useToast, isTyping, type MenuItem } from "./ui.tsx";
import { useContextMenu } from "./ContextMenu.tsx";
import { openTalk, talkLinkIn } from "./talk.ts";
import { mayManageConversation } from "./talkLink.ts";
import { meetingIn, notesWithout, openMeeting, placeWithout, type OnlineMeeting } from "./meetingLink.ts";
import { ncAt, ncBaseUrls, ncField, ncParam, useNc } from "./nc.ts";
import { FloatWindow, inFloat } from "./FloatWindow.tsx";
import { useIntegrations } from "./integrations.ts";
import { CopyPassword, MeetingCard, MeetingOptions, MeetingOptionsLoading, newPassword, notesOnly, passwordIn, placeOnly, talkToken, useAskAboutConversation, useCopy, useMeetingInfo, withMeeting, type MeetingInfo, type MeetingOpts } from "./TalkMeeting.tsx";
import "./calendar.css";
import { REMINDERS } from "./CalendarSettings.tsx";
import { refreshSubscription, renameSubscription, subscribe, unsubscribe, unsubscribeQuestion } from "./Subscriptions.tsx";
import { fmtDayRange, fmtDayShort, fmtHour, fmtLongDay, fmtMonth, fmtShortDate, fmtTime, fmtTimeRange, fmtWeekday, fmtWith } from "./format.ts";
import { FreeBusy } from "./FreeBusy.tsx";
import { RepeatDialog } from "./CalendarRepeat.tsx";
import { defaultForm, describeRule, parseRule, simpleOf, toRule, type RepeatForm } from "./repeat.ts";
import { keyedDebounce } from "./debounce.ts";
import { daysBetween, mayDrag, moveBody, moveByDays, moveDates, moveTimed, othersOf, snap, type MoveScope } from "./calendarDrag.ts";
import { setLastUndo } from "./undoStack.ts";
import { N_, serverText, t, tn, tNode, useLang } from "./i18n.ts";
import { TimePicker } from "./TimePicker.tsx";

/**
 * The calendar: the events of the calendars connected under Settings > Calendars and contacts (Nextcloud or any CalDAV server),
 * by day, week, month, year or as an agenda. Events are read from the servers for the range on screen (dav/routes.ts) and written
 * back there, so they stay in step with every other calendar app.
 */

/** `nextcloudId`: the connection a calendar on a connected Nextcloud is reached through, else null. */
export interface CalInfo { id: string; name: string; color: string; enabled: boolean; readOnly: boolean; account: string; nextcloudId?: string | null; subscription?: boolean; canShare?: boolean; canPublish?: boolean }
export interface CalEvent {
  id: string; calendarId: string; color: string; readOnly: boolean; uid: string; recurrenceId: string;
  title: string; start: string; end: string; allDay: boolean; location: string; description: string; status: string;
  recurring: boolean; repeat: string; organizer: string; attendees: { email: string; name: string; status: string }[];
  /** the zone its times are written in: an IANA name, "UTC", or "" (all-day, or no zone) */
  timeZone: string;
  /** its reminder, in minutes before the start (negative: after); null without one */
  reminder: number | null;
  /** your answer when you are invited (not the organizer); null otherwise */
  myStatus: string | null;
  /** the series' repeat rule (RRULE) as written; "" without one */
  rrule?: string;
  /** you organize it (one of your addresses is its organizer) */
  isOrganizer?: boolean;
}
type View = "day" | "week" | "month" | "year" | "agenda";
/** A calendar whose server could not be reached: it is shown from its copy, made at syncedAt. */
interface CalError { calendarId: string; error: string; syncedAt: string | null }
type Repeat = "none" | "daily" | "weekly" | "monthly" | "yearly";
/** Which occurrences of a series a change or delete is for. */
type Scope = "occurrence" | "following" | "series";

// ---- dates (local time; all-day events are plain dates) ----
const sod = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
const addDays = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
const sow = (d: Date) => addDays(sod(d), -((d.getDay() + 6) % 7)); // weeks start on Monday
const pad = (n: number) => String(n).padStart(2, "0");
const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const hm = (d: Date) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;
const parseDay = (s: string) => { const [y, m, d] = s.slice(0, 10).split("-").map(Number); return new Date(y!, m! - 1, d!); };
const startOf = (e: CalEvent) => (e.allDay ? parseDay(e.start) : new Date(e.start));
const endOf = (e: CalEvent) => (e.allDay ? parseDay(e.end) : new Date(e.end));
// ---- time zones (new events are written in yours; an event keeps its own) ----
const myZone = () => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"; } catch { return "UTC"; } };
const zoneList = (): string[] => { try { return (Intl as unknown as { supportedValuesOf(k: string): string[] }).supportedValuesOf("timeZone"); } catch { return []; } };
const isZone = (tz: string) => { try { new Intl.DateTimeFormat("en", { timeZone: tz }); return true; } catch { return false; } };
/** The date (YYYY-MM-DD) and time (HH:MM) a moment shows on a clock in a time zone. */
function wallIn(d: Date, tz: string): { date: string; time: string } {
  if (tz === myZone() || !isZone(tz)) return { date: ymd(d), time: hm(d) };
  const p: Record<string, string> = {};
  for (const x of new Intl.DateTimeFormat("en-US", { timeZone: tz, year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).formatToParts(d)) p[x.type] = x.value;
  return { date: `${p.year}-${p.month}-${p.day}`, time: `${p.hour}:${p.minute}` };
}
/** The moment a date and time on a clock in a time zone stand for. */
function atWall(date: string, time: string, tz: string): Date {
  if (tz === myZone() || !isZone(tz)) return new Date(`${date}T${time}`);
  const [y, mo, d] = date.split("-").map(Number), [h, mi] = time.split(":").map(Number);
  const want = Date.UTC(y!, mo! - 1, d!, h!, mi!);
  let at = want;
  for (let i = 0; i < 3; i++) { // the zone's offset at that moment, found by looking (twice is enough but at a change)
    const w = wallIn(new Date(at), tz), [wy, wmo, wd] = w.date.split("-").map(Number), [wh, wmi] = w.time.split(":").map(Number);
    const diff = want - Date.UTC(wy!, wmo! - 1, wd!, wh!, wmi!);
    if (!diff) break;
    at += diff;
  }
  return new Date(at);
}
/** "15 minutes before" and the like. */
function reminderText(m: number): string {
  const known = REMINDERS.find((r) => r.value === m);
  if (known) return t(known.label);
  const a = Math.abs(m);
  if (m < 0) return a % 1440 === 0 ? tn("{count} day after the start", "{count} days after the start", a / 1440) : a % 60 === 0 ? tn("{count} hour after the start", "{count} hours after the start", a / 60) : tn("{count} minute after the start", "{count} minutes after the start", a);
  return a % 1440 === 0 ? tn("{count} day before", "{count} days before", a / 1440) : a % 60 === 0 ? tn("{count} hour before", "{count} hours before", a / 60) : tn("{count} minute before", "{count} minutes before", a);
}
const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();

function rangeOf(view: View, anchor: Date): [Date, Date] {
  if (view === "day") return [sod(anchor), addDays(anchor, 1)];
  if (view === "week") return [sow(anchor), addDays(sow(anchor), 7)];
  if (view === "month") { const first = sow(new Date(anchor.getFullYear(), anchor.getMonth(), 1)); return [first, addDays(first, 42)]; }
  if (view === "year") return [new Date(anchor.getFullYear(), 0, 1), new Date(anchor.getFullYear() + 1, 0, 1)];
  return [sod(anchor), addDays(anchor, 30)];
}
function titleOf(view: View, anchor: Date): string {
  if (view === "day") return fmtLongDay(anchor);
  if (view === "month") return fmtMonth(anchor);
  if (view === "year") return String(anchor.getFullYear());
  const [a, b] = rangeOf(view, anchor), last = addDays(b, -1);
  return fmtDayRange(a, last);
}
function whenText(e: CalEvent): string {
  const s = startOf(e), en = endOf(e);
  if (e.allDay) {
    const last = addDays(en, -1);
    return sameDay(s, last) ? t("{day} · all day", { day: fmtLongDay(s) }) : `${fmtLongDay(s)} – ${fmtLongDay(last)}`;
  }
  return sameDay(s, en) ? `${fmtLongDay(s)}, ${fmtTimeRange(s, en)}` : `${fmtLongDay(s)} ${fmtTime(s)} – ${fmtLongDay(en)} ${fmtTime(en)}`;
}
/** When a copy was made, as people say it: "10:42", "yesterday 18:05", "3 Dec 09:12". */
function fmtSince(iso: string): string {
  const d = new Date(iso), now = new Date();
  if (sameDay(d, now)) return fmtTime(d);
  if (sameDay(d, addDays(now, -1))) return t("yesterday {time}", { time: fmtTime(d) });
  return `${fmtShortDate(d)} ${fmtTime(d)}`;
}
const REPEAT_TEXT: Record<string, string> = { daily: N_("Every day"), weekly: N_("Every week"), monthly: N_("Every month"), yearly: N_("Every year"), custom: N_("Repeats") };
/** How an event repeats, in words: "Every week", "Every 2 weeks on Monday and Wednesday", "Custom repeat". */
const repeatText = (e: CalEvent) => (e.repeat === "custom" ? describeRule(e.rrule ?? "", startOf(e)) : t(REPEAT_TEXT[e.repeat] ?? "Repeats"));
const STATUS_TEXT: Record<string, string> = { ACCEPTED: N_("Going"), DECLINED: N_("Not going"), TENTATIVE: N_("Maybe"), "NEEDS-ACTION": N_("No answer"), DELEGATED: N_("Delegated") };

const VIEW_NAMES: Record<View, string> = { day: N_("Day"), week: N_("Week"), month: N_("Month"), year: N_("Year"), agenda: N_("Agenda") };
const VIEW_KEY = "ncmail.cal.view";
const savedView = (): View => { const v = localStorage.getItem(VIEW_KEY); return v === "day" || v === "month" || v === "year" || v === "agenda" ? v : "week"; };

/** `tools`: the place in the app's header for this view's search and Refresh (the same place in every view). */
/** `ask`: open an event's panel, or New event (from a desktop app's menu bar); `onAsked` once done. */
export function CalendarApp({ navOpen, onCloseNav, onManage, showDay, onCompose, tools, ask, onAsked }: { navOpen: boolean; onCloseNav: () => void; onManage: () => void; showDay?: string | null; onCompose?: (to: string, subject: string) => void; tools?: HTMLElement | null;
  ask?: { n: number; open?: CalEvent; create?: boolean } | null; onAsked?: () => void }) {
  const hint = useHints(); // re-rendered when Settings changes a shortcut
  const toast = useToast();
  const dialog = useDialog();
  const nc = useNc();
  const lang = useLang();
  const askConversation = useAskAboutConversation();
  const [view, setViewState] = useState<View>(savedView);
  const setView = (v: View) => { setViewState(v); localStorage.setItem(VIEW_KEY, v); };
  const [anchor, setAnchor] = useState(() => sod(new Date()));
  const [calendars, setCalendars] = useState<CalInfo[] | null>(null);
  const [events, setEvents] = useState<CalEvent[]>([]);
  const [errors, setErrors] = useState<CalError[]>([]);
  const [pending, setPending] = useState(0); // changes made offline, waiting for the calendar server
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState<CalEvent | null>(null);
  const [editor, setEditor] = useState<{ event?: CalEvent; init?: Partial<Draft> } | null>(null);
  const [from, to] = useMemo(() => rangeOf(view, anchor), [view, anchor]);
  useEffect(() => { if (showDay) { setAnchor(parseDay(showDay)); if (view === "agenda") setView("week"); } }, [showDay]); // eslint-disable-line react-hooks/exhaustive-deps

  const loadCalendars = useCallback(() => api<CalInfo[]>("/calendar/calendars").then(setCalendars).catch(() => setCalendars([])), []);
  const seq = useRef(0);
  const loadEvents = useCallback(async (refresh = false) => {
    const n = ++seq.current;
    setLoading(true);
    try {
      const r = await api<{ events: CalEvent[]; errors: CalError[]; pending?: number; failed?: string[] }>(`/calendar/events?from=${encodeURIComponent(from.toISOString())}&to=${encodeURIComponent(to.toISOString())}${refresh ? "&refresh=1" : ""}`);
      if (n !== seq.current) return;
      setEvents(r.events); setErrors(r.errors); setPending(r.pending ?? 0);
      window.dispatchEvent(new Event("brevduva:calendar-loaded")); // (what a desktop app's menu bar shows may have changed)
      for (const f of r.failed ?? []) toast({ kind: "error", ttl: 15000, message: f });
      setSelected((s) => (s ? r.events.find((e) => e.id === s.id) ?? null : s));
    } catch (e: any) { if (n === seq.current) toast({ kind: "error", message: e.message }); }
    finally { if (n === seq.current) setLoading(false); }
  }, [from, to, toast]);
  useEffect(() => { loadCalendars(); }, [loadCalendars]);
  /** After subscribing, renaming or unsubscribing: the list and what it shows. */
  const reloadCalendars = async () => { await loadCalendars(); void loadEvents(); };
  const enabledKey = (calendars ?? []).filter((c) => c.enabled).map((c) => `${c.id}${c.color}`).join();
  useEffect(() => { if (calendars?.length) loadEvents(); else setEvents([]); }, [loadEvents, enabledKey, calendars?.length]);
  // what changed in other apps shows when you come back, and every few minutes
  useEffect(() => {
    const again = () => { if (!document.hidden) loadEvents(); };
    window.addEventListener("focus", again);
    const timer = setInterval(again, 3 * 60_000);
    return () => { window.removeEventListener("focus", again); clearInterval(timer); };
  }, [loadEvents]);
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented && !editor) setSelected(null); };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [editor]);

  const toggle = async (c: CalInfo) => {
    setCalendars((l) => l?.map((x) => (x.id === c.id ? { ...x, enabled: !x.enabled } : x)) ?? l);
    await api(`/dav/collections/${c.id}`, { method: "PATCH", body: JSON.stringify({ enabled: !c.enabled }) }).catch((e) => toast({ kind: "error", message: e.message }));
  };
  const step = (dir: number) => setAnchor((a) => (view === "day" ? addDays(a, dir) : view === "week" ? addDays(a, 7 * dir) : view === "month" ? new Date(a.getFullYear(), a.getMonth() + dir, 1)
    : view === "year" ? new Date(a.getFullYear() + dir, 0, 1) : addDays(a, 30 * dir)));
  const writable = (calendars ?? []).filter((c) => c.enabled && !c.readOnly);
  const newAt = (start: Date, allDay = false) => {
    if (!writable.length) { toast({ kind: "error", message: calendars?.length ? t("None of the shown calendars can be written to.") : t("Connect a calendar first.") }); return; }
    setEditor({ init: draftAt(start, allDay) });
  };
  const remove = async (e: CalEvent) => {
    // its Talk meeting, when you may delete that: the same question as "Remove meeting…" in the editor, asked before anything
    // goes (not for one occurrence of a series still using it). Only a conversation made for an event is offered: the
    // event's text can link to any conversation, and whoever wrote the text may not be the one who may delete it.
    const meeting = e.myStatus == null ? talkLinkIn(ncBaseUrls(nc), e.location, e.description) : null;
    const token = meeting && talkToken(meeting);
    const mq = ncParam(meeting ? ncAt(nc, meeting) : null);
    const room = token ? api<MeetingInfo>(`/nextcloud/talk/meeting/${token}${mq}`).catch(() => null) : Promise.resolve(null);
    let scope: Scope = "series";
    if (e.recurring) {
      const c = await dialog.choose<Scope>({ title: t("Delete “{title}”?", { title: e.title }), message: t("It repeats."), choices: [{ value: "occurrence", label: t("Only this one") },
        { value: "following", label: t("This and following") }, { value: "series", label: t("Every occurrence"), danger: true }] });
      if (!c) return;
      scope = c;
    }
    let dropRoom = false;
    const talk = token && scope === "series" ? await room : null;
    if (talk && mayManageConversation(talk, "delete")) {
      const c = await askConversation(e.title, true, talk.name);
      if (!c) return;
      dropRoom = c === "delete";
    } else if (!e.recurring && !(await dialog.confirm({ title: t("Delete “{title}”?", { title: e.title }), message: t("It is deleted from the calendar on the server, for every app that shows it."), confirmLabel: t("Delete"), danger: true }))) return;
    try {
      const r = await api<{ invitationError?: string } | undefined>(`/calendar/event?id=${encodeURIComponent(e.id)}&scope=${scope}`, { method: "DELETE" });
      setSelected(null);
      toast({ kind: "success", message: t("Event deleted") });
      if (r?.invitationError) toast({ kind: "error", ttl: 15000, message: serverText(r.invitationError) });
      loadEvents();
    } catch (err: any) { toast({ kind: "error", message: err.message }); return; }
    if (dropRoom) await api(`/nextcloud/talk/meeting/${token}${mq}`, { method: "DELETE" }).then(() => toast({ kind: "success", message: t("Talk conversation deleted") }), (err: any) => toast({ kind: "error", message: err.message }));
  };
  const answer = async (e: CalEvent, a: "ACCEPTED" | "TENTATIVE" | "DECLINED") => {
    setSelected({ ...e, myStatus: a });
    try {
      const r = await api<{ invitationError?: string } | undefined>(`/calendar/event/answer?id=${encodeURIComponent(e.id)}`, { method: "POST", body: JSON.stringify({ answer: a }) });
      toast({ kind: "success", message: a === "ACCEPTED" ? t("You are going") : a === "TENTATIVE" ? t("You answered maybe") : t("You are not going") });
      if (r?.invitationError) toast({ kind: "error", ttl: 15000, message: serverText(r.invitationError) });
      loadEvents();
    } catch (err: any) { setSelected(e); toast({ kind: "error", message: err.message }); }
  };
  const calName = (id: string) => calendars?.find((c) => c.id === id);
  const eventsNow = useRef(events);
  eventsNow.current = events;
  /**
   * An event dragged to a new time (`to`: moments, or dates for an all-day event), saved as Edit saves a change: SEQUENCE up,
   * its own time zone and length kept. A repeating one asks whether only it moves or the whole series (by as much); with
   * people invited, whether to send them the new time. Then Undo, which moves it back the same way (and, when they were
   * sent the new time, asks again whether to send them the old one). `again`: an Undo's own scope and whether to ask.
   */
  const moveEvent = async (e: CalEvent, to: { start: string; end: string }, again?: { scope: MoveScope; ask: boolean }) => {
    let scope: MoveScope = again?.scope ?? "series";
    if (e.recurring && !again) {
      const c = await dialog.choose<MoveScope>({ title: t("Move “{title}”?", { title: e.title }), message: t("It repeats. Move only this event, or all the events in the series?"),
        choices: [{ value: "occurrence", label: t("Only this one") }, { value: "series", label: t("All events in the series") }] });
      if (!c) return;
      scope = c;
    }
    let notify = true, told = false;
    const n = othersOf(e);
    if (n > 0 && (!again || again.ask)) {
      // how they would hear of it: the calendar server tells them itself (it can't be left out), or mail from here
      const by = await api<{ by: "server" | "mail" | "none" }>(`/calendar/event/telling?id=${encodeURIComponent(e.id)}`).then((r) => r.by, () => "mail" as const);
      if (by !== "none") {
        const c = await dialog.choose<"send" | "keep">({ title: tn("Send the new time to {count} person?", "Send the new time to {count} people?", n),
          message: by === "server" ? t("Your calendar server emails them the change itself.") : t("They are emailed the change, so their calendars show the new time."),
          choices: by === "server" ? [{ value: "send", label: t("Send") }] : [{ value: "send", label: t("Send") }, { value: "keep", label: t("Don't send") }] });
        if (!c) return;
        notify = c === "send";
        told = notify;
      }
    } else if (again && !again.ask) notify = false;
    // shown there at once; the calendar is read again once the server has it
    if (!e.recurring || scope === "occurrence") setEvents((l) => l.map((x) => (x.id === e.id ? { ...x, start: to.start, end: to.end } : x)));
    try {
      const r = await api<{ queued?: boolean; invitationError?: string }>(`/calendar/event?id=${encodeURIComponent(e.id)}`, { method: "PATCH", body: JSON.stringify(moveBody(e, to, scope, notify)) });
      if (r.invitationError) toast({ kind: "error", ttl: 15000, message: serverText(r.invitationError) });
      const s = e.allDay ? parseDay(to.start) : new Date(to.start);
      const when = e.allDay ? fmtWith(s, { weekday: "short", day: "numeric", month: "short" }) : `${fmtWeekday(s)} ${fmtTime(s)}`;
      if (again) toast({ kind: "success", message: t("Moved back to {when}", { when }) });
      else {
        const undo = () => {
          // the event where it is now (a series moved: its occurrences have new names)
          const now = eventsNow.current.find((x) => x.uid === e.uid && x.calendarId === e.calendarId && (e.allDay ? x.start.slice(0, 10) === to.start : +new Date(x.start) === +new Date(to.start)))
            ?? { ...e, start: to.start, end: to.end };
          void moveEvent(now, { start: e.allDay ? e.start.slice(0, 10) : startOf(e).toISOString(), end: e.allDay ? e.end.slice(0, 10) : endOf(e).toISOString() }, { scope, ask: told });
        };
        setLastUndo(undo);
        toast({ kind: "success", message: r.queued ? t("Moved to {when} (saved to the server when it can be reached)", { when }) : t("Moved to {when}", { when }), action: { label: t("Undo"), run: undo } });
      }
    } catch (err: any) { toast({ kind: "error", message: err.message }); }
    loadEvents();
  };
  const drag = useEventDrag((e, to) => { void moveEvent(e, to); });
  /** Saves an .ics file: the event (with all its occurrences), or a whole calendar. */
  const exportEvent = (e: CalEvent) => { window.location.href = `/api/calendar/event/export?id=${encodeURIComponent(e.id)}`; };
  const exportCalendar = (c: CalInfo) => { window.location.href = `/api/calendar/calendars/${encodeURIComponent(c.id)}/export`; };
  /** A calendar's colour: here, and on its server where that keeps one (other apps then show it too). */
  const colorSave = useRef(keyedDebounce(400));
  const setColor = (c: CalInfo, color: string) => {
    setCalendars((l) => l?.map((x) => (x.id === c.id ? { ...x, color } : x)) ?? l);
    setEvents((l) => l.map((x) => (x.calendarId === c.id ? { ...x, color } : x)));
    // a colour picker sends every colour it passes through: the last one is saved (each calendar's own)
    colorSave.current.run(c.id, () => {
      api<{ onServer: boolean }>(`/calendar/calendars/${encodeURIComponent(c.id)}`, { method: "PATCH", body: JSON.stringify({ color }) })
        .catch((err: any) => toast({ kind: "error", message: err.message }));
    });
  };
  // importing an .ics file: chosen, then which calendar it goes into
  const importInput = useRef<HTMLInputElement>(null);
  const [importInto, setImportInto] = useState<string | null>(null);
  const [sharing, setSharing] = useState<CalInfo | null>(null);
  const importFile = async (file: File | undefined, calId: string | null) => {
    if (!file) return;
    const target = calId ?? (writable.length === 1 ? writable[0]!.id : await dialog.choose({ title: t("Import “{file}”", { file: file.name }), message: t("Into which calendar?"), choices: writable.map((c) => ({ value: c.id, label: `${c.name} (${c.account})` })) }));
    if (!target) return;
    if (file.size > 25 * 1024 * 1024) { toast({ kind: "error", message: t("That file is too large to import (25 MB at most).") }); return; }
    try {
      const r = await api<{ added: number; updated: number; failed: number; errors: string[]; queued: boolean }>("/calendar/import", { method: "POST", body: JSON.stringify({ calendarId: target, ics: await file.text() }) });
      const done = [r.added && tn("{count} event added", "{count} events added", r.added), r.updated && tn("{count} event updated", "{count} events updated", r.updated)].filter(Boolean).join(", ");
      const cal = calName(target)?.name ?? t("the calendar");
      if (done) toast({ kind: "success", message: r.queued ? t("{done} in {calendar} (saved to the server when it can be reached)", { done, calendar: cal }) : t("{done} in {calendar}", { done, calendar: cal }) });
      if (r.failed) toast({ kind: "error", ttl: 15000, message: tn("{count} event was not imported: {errors}", "{count} events were not imported: {errors}", r.failed, { errors: r.errors.slice(0, 3).map(serverText).join("; ") }) });
      loadEvents();
    } catch (err: any) { toast({ kind: "error", message: err.message }); }
  };
  const askImport = (calId: string | null) => {
    if (!writable.length) { toast({ kind: "error", message: calendars?.length ? t("None of the shown calendars can be written to.") : t("Connect a calendar first.") }); return; }
    setImportInto(calId);
    importInput.current?.click();
  };
  const calMenu = (x: { clientX: number; clientY: number; preventDefault: () => void; stopPropagation?: () => void }, c: CalInfo) => ctx(x, [
    { label: t("Colour…"), icon: "edit", onClick: () => document.getElementById(`cal-color-${c.id}`)?.click() },
    { label: t("Export as .ics"), icon: "download", onClick: () => exportCalendar(c) },
    ...(!c.readOnly ? [{ label: t("Import an .ics file…"), icon: "upload" as const, disabled: !c.enabled, onClick: () => askImport(c.id) }] : []),
    // only where the calendar's server lets you share it (Nextcloud's do)
    ...(c.canShare || c.canPublish ? [{ label: t("Share…"), icon: "users" as const, onClick: () => setSharing(c) }] : []),
    ...(c.subscription ? [
      { divider: true, label: "" },
      { label: t("Refresh now"), icon: "refresh" as const, onClick: () => void refreshSubscription(c.id).then(() => { void loadEvents(); toast({ kind: "success", message: t("{name} is up to date", { name: c.name }) }); }).catch((err) => toast({ kind: "error", message: err.message })) },
      { label: t("Rename…"), icon: "edit" as const, onClick: async () => { const n = await dialog.prompt({ title: t("Rename subscribed calendar"), label: t("Name"), initial: c.name, confirmLabel: t("Rename") }); if (n?.trim() && n.trim() !== c.name) renameSubscription(c.id, n.trim()).then(reloadCalendars).catch((err) => toast({ kind: "error", message: err.message })); } },
      { label: t("Unsubscribe…"), icon: "trash" as const, danger: true, onClick: async () => { if (await dialog.confirm(unsubscribeQuestion(c.name))) unsubscribe(c.id).then(reloadCalendars).catch((err) => toast({ kind: "error", message: err.message })); } },
    ] : []),
  ]);
  /** Subscribe to a calendar by its web address (the list's "Subscribe to a calendar…"). */
  const askSubscribe = async () => {
    const url = await dialog.prompt({ title: t("Subscribe to a calendar"), label: t("Calendar address"), confirmLabel: t("Subscribe"), message: t("Paste the address of a calendar to follow, such as public holidays or a team's fixtures. It starts with https:// or webcal://. The calendar is read-only here and checked for changes every hour.") });
    if (!url) return;
    try { const s = await subscribe(url); await reloadCalendars(); toast({ kind: "success", message: t("Subscribed to {name}", { name: s.name }) }); }
    catch (err: any) { toast({ kind: "error", message: err.message }); }
  };
  /** New event (the button and "c"): the next whole hour today, or 9:00 on the day shown. */
  const newEvent = () => { const n = new Date(); n.setMinutes(0, 0, 0); n.setHours(n.getHours() + 1); newAt(sameDay(anchor, new Date()) ? n : new Date(anchor.getFullYear(), anchor.getMonth(), anchor.getDate(), 9)); onCloseNav(); };
  // from a desktop app's menu bar: an event's panel (its day is shown through showDay), or New event once the calendars are known
  useEffect(() => {
    if (!ask) return;
    if (ask.open) { setEditor(null); setSelected(ask.open); onAsked?.(); }
    else if (ask.create && calendars !== null) { newEvent(); onAsked?.(); }
  }, [ask?.n, calendars]); // eslint-disable-line react-hooks/exhaustive-deps
  const ctx = useContextMenu();
  const eventMenu = (e: CalEvent): MenuItem[] => {
    const meeting = talkLinkIn(ncBaseUrls(nc), e.location, e.description);
    const online = meeting ? null : meetingIn(e.location, e.description); // Talk first, when an event has both
    const live = e.status !== "CANCELLED";
    const others = [...new Set([e.organizer, ...e.attendees.map((a) => a.email)].filter(Boolean))];
    return [
      { label: t("Open"), icon: "calendar", hint: "Enter", onClick: () => setSelected(e) },
      ...(meeting && live ? [{ label: t("Join meeting"), icon: "video" as const, onClick: () => openTalk(meeting, toast, e.title) }] : []),
      ...(online && live ? [{ label: t("Join meeting"), icon: "video" as const, onClick: () => openMeeting(online.url) }] : []),
      ...(!e.readOnly ? [{ label: t("Edit"), icon: "edit" as const, hint: hint("calEdit"), onClick: () => setEditor({ event: e }) }] : []),
      ...(onCompose && others.length ? [{ label: t("Email the attendees"), icon: "mail" as const, onClick: () => onCompose(others.join(", "), e.title) }] : []),
      { label: t("Export as .ics"), icon: "download" as const, onClick: () => exportEvent(e) },
      ...(!e.readOnly ? [{ divider: true, label: "" }, { label: t("Delete…"), icon: "trash" as const, hint: hint("calDelete"), danger: true, onClick: () => remove(e) }] : []),
    ];
  };
  /** Right-click: an event's actions, or a new event at the time (or on the day) clicked. Elsewhere the browser's own menu. */
  const onMenu = (x: React.MouseEvent) => {
    const target = x.target as HTMLElement;
    const evEl = target.closest<HTMLElement>("[data-ev]");
    if (evEl) { const ev = events.find((e) => e.id === evEl.dataset.ev); if (ev) ctx(x, eventMenu(ev)); return; }
    const cell = target.closest<HTMLElement>("[data-day]");
    if (!cell || target !== cell) return;
    const d = parseDay(cell.dataset.day!);
    const allDay = cell.dataset.allday !== undefined;
    let start = new Date(d.getFullYear(), d.getMonth(), d.getDate(), 9);
    if (!allDay && cell.dataset.month === undefined) { const half = Math.floor(x.nativeEvent.offsetY / (HOUR / 2)); start = new Date(d.getFullYear(), d.getMonth(), d.getDate(), Math.floor(half / 2), (half % 2) * 30); }
    ctx(x, [
      { label: allDay || cell.dataset.month !== undefined ? t("New event on {day}", { day: fmtLongDay(d) }) : t("New event at {time}", { time: fmtTime(start) }), icon: "plus", hint: hint("calNew"), disabled: !writable.length, onClick: () => newAt(start, allDay) },
      { label: t("Go to today"), icon: "calendar", hint: hint("calToday"), onClick: () => setAnchor(sod(new Date())) },
    ]);
  };
  // search: the events loaded for the range on screen, by title, place and notes; shown as a list while there is a query
  const [q, setQ] = useState("");
  const searchRef = useRef<HTMLInputElement>(null);
  const found = useMemo(() => {
    const words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) return null;
    return events.filter((e) => {
      const url = talkLinkIn(ncBaseUrls(nc), e.location, e.description), online = url ? null : meetingIn(e.location, e.description);
      const hay = `${e.title} ${placeWithout(placeOnly(e.location, url), online)} ${notesWithout(notesOnly(e.description, url), online)}`.toLowerCase();
      return words.every((w) => hay.includes(w));
    });
  }, [q, events, ncBaseUrls(nc).join(" ")]);
  /** The events with an online meeting (a camera on their chips, saying which), and their place without it. */
  const meetIds = useMemo(() => {
    const out: Meetings = new Map();
    for (const e of events) {
      if (talkLinkIn(ncBaseUrls(nc), e.location, e.description)) { out.set(e.id, { title: t("Talk meeting"), place: "" }); continue; }
      const m = meetingIn(e.location, e.description);
      if (m) out.set(e.id, { title: m.short, place: placeWithout(e.location, m) });
    }
    return out;
  }, [events, nc.baseUrl, lang]);
  const refresh = () => { loadCalendars(); loadEvents(true); };

  /** g: a day to go to, asked for. */
  const goToDate = async () => {
    const day = await dialog.prompt({ title: t("Go to a date"), label: t("Date"), type: "date", initial: ymd(anchor), confirmLabel: t("Go") });
    if (day && /^\d{4}-\d{2}-\d{2}$/.test(day)) setAnchor(parseDay(day));
  };
  // keys: t or ⌘T today, g to a date, j/k and arrows to move, d/w/m/a for the view, c for a new event, / or ⌘F to search,
  // Enter or e to open or edit and # or Delete for the open event
  const keyLive = useRef<(e: KeyboardEvent) => void>(() => {});
  keyLive.current = (e) => {
    const el = e.target as HTMLElement | null;
    // (⌘ on a Mac, where Ctrl keys are the text fields' own: Ctrl F moves on a character)
    const mod = (isMac ? e.metaKey && !e.ctrlKey : e.metaKey || e.ctrlKey) && !e.altKey, k = e.key.toLowerCase();
    // ⌘R / Ctrl+R, F5 and ⇧⌘N (a Mac) refresh (as in Apple's Calendar; main.tsx keeps the web view from reloading)
    if ((mod && !e.shiftKey && k === "r") || (e.key === "F5" && !mod) || (isMac && e.metaKey && e.shiftKey && !e.altKey && !e.ctrlKey && k === "n")) { e.preventDefault(); if (!editor) refresh(); return; }
    if (e.defaultPrevented || inFloat(e.target) || document.querySelector(".modal-backdrop, .ctx, .menu-pop")) return;
    // ⌘T / Ctrl+T today, ⌘F / Ctrl+F search (as in Apple's Calendar; also while typing in a field)
    if (mod && !e.shiftKey && (k === "t" || k === "f") && !editor) { e.preventDefault(); if (k === "t") setAnchor(sod(new Date())); else searchRef.current?.focus(); return; }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (isTyping(el)) return;
    if (editor) return;
    const views: Record<string, View> = { d: "day", w: "week", m: "month", y: "year", a: "agenda" };
    // Enter on a button (an event, the panel's buttons) is that button's own
    if (e.key === "Enter") { if (!selected || el?.closest("button, a, [role=button]")) return; if (!selected.readOnly) setEditor({ event: selected }); }
    else if (e.key === "t") setAnchor(sod(new Date()));
    else if (e.key === "g") goToDate();
    else if (e.key === "j" || e.key === "ArrowRight") step(1);
    else if (e.key === "k" || e.key === "ArrowLeft") step(-1);
    else if (views[e.key]) setView(views[e.key]!);
    else if (e.key === "c") { if (writable.length) newEvent(); }
    else if (e.key === "/") searchRef.current?.focus();
    else if (e.key === "e" && selected && !selected.readOnly) setEditor({ event: selected });
    else if ((e.key === "#" || e.key === "Delete" || e.key === "Backspace") && selected && !selected.readOnly) remove(selected);
    else return;
    e.preventDefault();
  };
  useEffect(() => { const h = (e: KeyboardEvent) => keyLive.current(e); window.addEventListener("keydown", h); return () => window.removeEventListener("keydown", h); }, []);
  // subscribed calendars together, under one heading, after the servers'
  const SUBS = "\u0000subscriptions";
  const groupOf = (c: CalInfo) => (c.subscription ? SUBS : c.account);
  const accounts = [...new Set((calendars ?? []).map(groupOf))].sort((a, b) => Number(a === SUBS) - Number(b === SUBS));

  return (
    <>
      <nav className="nav cal-nav" aria-label={t("Calendars")}>
        {/* nothing to add to before a calendar is connected: the button waits until there is one */}
        {(!calendars || calendars.length > 0) && <button className="btn primary new" title={withHint(t("New event"), hint("calNew"))} disabled={!writable.length} onClick={newEvent}>
          <Icon name="plus" size={16} /> {t("New event")}
        </button>}
        <MiniMonth anchor={anchor} from={view === "day" || view === "week" ? from : anchor} to={view === "day" || view === "week" ? to : anchor} onPick={(d) => { setAnchor(d); onCloseNav(); }} />
        <div className="nav-scroll">
          {accounts.map((acc) => (
            <div key={acc} className="cal-group">
              <div className="nav-heading">{acc === SUBS ? t("Subscribed") : acc}</div>
              {(calendars ?? []).filter((c) => groupOf(c) === acc).map((c) => (
                <div key={c.id} className="cal-toggle" title={c.subscription ? t("{name} (subscribed, read-only)", { name: c.name }) : c.readOnly ? t("{name} (read-only)", { name: c.name }) : c.name} onContextMenu={(x) => { x.preventDefault(); x.stopPropagation(); calMenu(x, c); }}>
                  <input type="checkbox" id={`cal-on-${c.id}`} checked={c.enabled} onChange={() => toggle(c)} style={{ accentColor: c.color || undefined }} />
                  <label className="cal-swatch cal-color" style={{ background: c.color || "var(--c-primary)" }} title={t("Colour of {name}", { name: c.name })}>
                    <input type="color" id={`cal-color-${c.id}`} aria-label={t("Colour of {name}", { name: c.name })} value={c.color || "#1c58d9"} onChange={(e) => setColor(c, e.target.value)} />
                  </label>
                  <label className="nav-name" htmlFor={`cal-on-${c.id}`}>{c.name}</label>
                  {c.readOnly && <Icon name="lock" size={12} />}
                  <button type="button" className="btn sm ghost icon cal-more" aria-label={t("More for {name}", { name: c.name })} title={t("More")} onClick={(x) => {
                    const r = x.currentTarget.getBoundingClientRect();
                    calMenu({ clientX: r.left, clientY: r.bottom, preventDefault: () => x.preventDefault(), stopPropagation: () => x.stopPropagation() }, c);
                  }}><Icon name="more" size={13} /></button>
                </div>
              ))}
            </div>
          ))}
        </div>
        <div className="nav-footer">
          {writable.length > 0 && <button className="nav-item" onClick={() => askImport(null)}><Icon name="upload" size={16} /><span className="nav-name">{t("Import an .ics file…")}</span></button>}
          <button className="nav-item" onClick={askSubscribe}><Icon name="link" size={16} /><span className="nav-name">{t("Subscribe to a calendar…")}</span></button>
          <button className="nav-item" onClick={onManage}><Icon name="calendar" size={16} /><span className="nav-name">{t("Calendars and contacts")}</span></button>
          {sharing && <ShareCalendar calendar={sharing} onClose={() => setSharing(null)} />}
          <input ref={importInput} type="file" accept=".ics,.ical,.ifb,.icalendar,text/calendar" hidden onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ""; void importFile(f, importInto); }} />
        </div>
      </nav>
      <Resizer cssVar="--nav-w" storageKey="ncmail.w.nav" min={200} max={440} label={t("Resize calendar list")} />
      <main className="cal-main" aria-label={t("Calendar")} onContextMenu={onMenu}>
        <div className="cal-toolbar">
          <button className="btn sm" onClick={() => setAnchor(sod(new Date()))}>{t("Today")}</button>
          <IconButton icon="left" label={t("Previous")} onClick={() => step(-1)} />
          <IconButton icon="right" label={t("Next")} onClick={() => step(1)} />
          <h1 className="cal-title">{titleOf(view, anchor)}</h1>
          <span className="cal-spacer" />
          <div className="seg" role="group" aria-label={t("View")}>
            {(["day", "week", "month", "year", "agenda"] as View[]).map((v) => <button key={v} className={view === v ? "on" : ""} aria-pressed={view === v} onClick={() => setView(v)}>{t(VIEW_NAMES[v])}</button>)}
          </div>
        </div>
        {errors.length > 0 && (
          <div className="note warning cal-note" title={errors.map((er) => `${calName(er.calendarId)?.name ?? t("A calendar")}: ${serverText(er.error)}`).join("\n")}>
            {errors.every((er) => er.syncedAt)
              ? ((p: Record<string, React.ReactNode>) => (errors.length === 1 ? tNode("{name} could not be updated: showing its copy from {when}. Changes you make are kept here and saved to the server when it can be reached.", p) : tNode("{name} could not be updated: showing their copy from {when}. Changes you make are kept here and saved to the server when it can be reached.", p)))(
                { name: <b>{errors.length === 1 ? calName(errors[0]!.calendarId)?.name ?? t("A calendar") : tn("{count} calendar", "{count} calendars", errors.length)}</b>, when: fmtSince(errors.map((er) => er.syncedAt!).sort()[0]!) })
              : tNode("{name} could not be updated. {error}", { name: <b>{errors.length === 1 ? calName(errors[0]!.calendarId)?.name ?? t("A calendar") : tn("{count} calendar", "{count} calendars", errors.length)}</b>, error: serverText(errors[0]!.error) })}
          </div>
        )}
        {pending > 0 && <div className="note cal-note">{tn("{count} change made offline waiting to be saved to the calendar server.", "{count} changes made offline waiting to be saved to the calendar server.", pending)}</div>}
        {calendars && calendars.length === 0 ? (
          <div className="cal-empty">
            <EmptyState icon="calendar" title={t("Connect a calendar")} text={t("Your Nextcloud's calendars, or any CalDAV server's (Fastmail, iCloud, Radicale, Baïkal and others).")}
              action={<button className="btn primary" onClick={onManage}><Icon name="plus" size={15} /> {t("Connect a calendar")}</button>} />
          </div>
        ) : found ? (
          <Agenda from={from} to={to} events={found} meet={meetIds} onOpen={setSelected} empty={t("No events match “{query}” in {range}", { query: q.trim(), range: titleOf(view, anchor) })} />
        ) : view === "month" ? (
          <MonthGrid anchor={anchor} from={from} events={events} meet={meetIds} onOpen={setSelected} drag={drag.view} onDrag={drag.start} onNew={(d) => newAt(new Date(d.getFullYear(), d.getMonth(), d.getDate(), 9))} onDay={(d) => { setAnchor(d); setView("day"); }} />
        ) : view === "year" ? (
          <YearView year={anchor.getFullYear()} events={events} onDay={(d) => { setAnchor(d); setView("day"); }} />
        ) : view === "agenda" ? (
          <Agenda from={from} to={to} events={events} meet={meetIds} onOpen={setSelected} />
        ) : (
          <TimeGrid days={view === "day" ? [anchor] : Array.from({ length: 7 }, (_, i) => addDays(from, i))} events={events} meet={meetIds} selectedId={selected?.id} onOpen={setSelected} onNew={newAt} drag={drag.view} onDrag={drag.start} />
        )}
      </main>
      {tools && createPortal(
        <>
          <div className="search view-search">
            <Icon name="search" size={16} className="search-icon" />
            <input ref={searchRef} type="search" aria-label={t("Search events")} placeholder={t("Search events")} value={q} spellCheck={false}
              onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); setQ(""); e.currentTarget.blur(); } }} />
            {q && <button className="search-clear" aria-label={t("Clear search")} onMouseDown={(e) => e.preventDefault()} onClick={() => setQ("")}><Icon name="x" size={14} /></button>}
          </div>
          <IconButton icon="refresh" label={t("Refresh")} className={loading ? "spin" : ""} disabled={loading} onClick={refresh} />
        </>, tools)}
      {selected && <Resizer side="after" cssVar="--cal-panel-w" storageKey="brevduva.w.calPanel" min={280} max={720} label={t("Resize event panel")} />}
      {selected && (
        <EventPanel event={selected} calendar={calName(selected.calendarId)} onClose={() => setSelected(null)}
          onEdit={() => setEditor({ event: selected })} onDelete={() => remove(selected)} onExport={() => exportEvent(selected)} onAnswer={answer} />
      )}
      {navOpen && <div className="scrim cal-scrim" onClick={onCloseNav} />}
      {editor && (
        <EventEditor event={editor.event} init={editor.init} calendars={writable}
          onClose={() => setEditor(null)} onSaved={() => { setEditor(null); loadEvents(); }} />
      )}
    </>
  );
}

// ---- the small month in the sidebar ----
function MiniMonth({ anchor, from, to, onPick }: { anchor: Date; from: Date; to: Date; onPick: (d: Date) => void }) {
  const [month, setMonth] = useState(() => new Date(anchor.getFullYear(), anchor.getMonth(), 1));
  useEffect(() => { setMonth(new Date(anchor.getFullYear(), anchor.getMonth(), 1)); }, [anchor]);
  const first = sow(month), today = sod(new Date());
  const days = Array.from({ length: 42 }, (_, i) => addDays(first, i));
  return (
    <div className="mini-month">
      <div className="mini-head">
        <b>{fmtMonth(month)}</b>
        <IconButton icon="left" label={t("Previous month")} size={13} onClick={() => setMonth(new Date(month.getFullYear(), month.getMonth() - 1, 1))} />
        <IconButton icon="right" label={t("Next month")} size={13} onClick={() => setMonth(new Date(month.getFullYear(), month.getMonth() + 1, 1))} />
      </div>
      <div className="mini-grid" role="grid" aria-label={fmtMonth(month)}>
        {days.slice(0, 7).map((d) => <span key={`h${d.getDay()}`} className="mini-dow" aria-hidden="true">{fmtWeekday(d).slice(0, 2)}</span>)}
        {days.map((d) => {
          const cls = ["mini-day", d.getMonth() !== month.getMonth() ? "out" : "", sameDay(d, today) ? "today" : "", d >= from && d < to ? "in" : "", sameDay(d, anchor) ? "on" : ""].join(" ");
          return <button key={ymd(d)} className={cls} aria-label={fmtLongDay(d)} onClick={() => onPick(d)}>{d.getDate()}</button>;
        })}
      </div>
    </div>
  );
}

// ---- moving an event by dragging it ----
/** Where a dragged event is going: by time (the day and week views' hours) or by day (the month view, the all-day row). */
type DragKind = "time" | "day";
interface DragState {
  e: CalEvent; kind: DragKind;
  /** where it was taken: the day, and the minutes into it its top showed at (by day: 0) */
  from: { day: Date; minutes: number };
  /** where it would land now (null until it has moved) */
  to: { day: Date; minutes: number } | null;
}
/** A drag as the views show it: the event, and its new times (a ghost of it there). */
export interface DragView { e: CalEvent; kind: DragKind; to: { day: Date; minutes: number } | null; times: { start: Date; end: Date } | null }
type DragStart = (x: React.PointerEvent, e: CalEvent, kind: DragKind, day: Date, minutes: number) => void;
/** The new start and end of a dragged event (moments; for an all-day event, its dates). */
function draggedTo(d: DragState): { start: string; end: string; shown: { start: Date; end: Date } } | null {
  if (!d.to) return null;
  const was = { start: startOf(d.e), end: endOf(d.e) };
  if (d.kind === "day" && d.e.allDay) {
    const r = moveDates(d.e.start, d.e.end, daysBetween(d.from.day, d.to.day));
    return { ...r, shown: { start: parseDay(r.start), end: parseDay(r.end) } };
  }
  const r = d.kind === "time" ? moveTimed(was, d.from, d.to) : moveByDays(was, daysBetween(d.from.day, d.to.day));
  return { start: r.start.toISOString(), end: r.end.toISOString(), shown: r };
}
/**
 * Dragging events you may move ([`mayDrag`]): with the mouse (or a pen or finger) held down past a few pixels it becomes a
 * drag, shown as a ghost where the event would land; let go to move it there (`onDrop`), Esc to stop. A click without a
 * drag still opens the event, and keys are as they were (Enter opens it).
 */
function useEventDrag(onDrop: (e: CalEvent, to: { start: string; end: string }) => void): { view: DragView | null; start: DragStart } {
  const [state, setState] = useState<DragState | null>(null);
  const drop = useRef(onDrop);
  drop.current = onDrop;
  const start: DragStart = (x, e, kind, day, minutes) => {
    if (x.button !== 0 || x.ctrlKey || x.metaKey || !mayDrag(e)) return;
    const own = x.currentTarget as HTMLElement;
    const x0 = x.clientX, y0 = x.clientY;
    // where in the event it was taken, in minutes from its top (the time grid): the event keeps that spot under the pointer
    const col = own.closest<HTMLElement>(".tg-col");
    const grab = col ? ((y0 - col.getBoundingClientRect().top) / HOUR) * 60 - minutes : 0;
    let d: DragState = { e, kind, from: { day, minutes }, to: null }, active = false;
    const at = (cx: number, cy: number): DragState["to"] => {
      const el = document.elementFromPoint(cx, cy) as HTMLElement | null;
      if (kind === "time") {
        const c = el?.closest<HTMLElement>(".tg-col[data-day]");
        if (!c) return d.to;
        return { day: parseDay(c.dataset.day!), minutes: snap(((cy - c.getBoundingClientRect().top) / HOUR) * 60 - grab) };
      }
      const cell = el?.closest<HTMLElement>(own.closest(".tg-allday-cell") ? ".tg-allday-cell[data-day]" : ".mg-cell[data-day]");
      return cell ? { day: parseDay(cell.dataset.day!), minutes: 0 } : d.to;
    };
    const move = (p: PointerEvent) => {
      if (!active) {
        if (Math.hypot(p.clientX - x0, p.clientY - y0) < 5) return;
        active = true;
        document.body.classList.add("ev-dragging");
      }
      p.preventDefault();
      d = { ...d, to: at(p.clientX, p.clientY) };
      setState(d);
    };
    const finish = (go: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
      document.body.classList.remove("ev-dragging");
      setState(null);
      if (!active) return;
      // the click that ends a drag doesn't open the event
      const swallow = (c: MouseEvent) => { c.stopPropagation(); c.preventDefault(); };
      window.addEventListener("click", swallow, true);
      setTimeout(() => window.removeEventListener("click", swallow, true), 0);
      const r = go ? draggedTo(d) : null;
      // dropped where it was: nothing to do
      if (r && (r.start !== (d.e.allDay ? d.e.start.slice(0, 10) : startOf(d.e).toISOString()))) drop.current(d.e, { start: r.start, end: r.end });
    };
    const up = () => finish(true);
    const cancel = () => finish(false);
    const key = (k: KeyboardEvent) => { if (k.key === "Escape") { k.preventDefault(); k.stopImmediatePropagation(); finish(false); } };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key, true);
  };
  const r = state && draggedTo(state);
  return { view: state && { e: state.e, kind: state.kind, to: state.to, times: r ? r.shown : null }, start };
}

// ---- day and week: hours down, days across ----
const HOUR = 48;
interface Seg { e: CalEvent; top: number; height: number; col: number; cols: number }
function layoutDay(day: Date, events: CalEvent[]): Seg[] {
  const d0 = sod(day).getTime(), d1 = addDays(day, 1).getTime();
  const items = events.filter((e) => {
    if (e.allDay) return false;
    const s = startOf(e).getTime(), en = endOf(e).getTime();
    return (s < d1 && en > d0) || (s === en && s >= d0 && s < d1); // overlaps the day, or starts in it with no length
  }).map((e) => ({ e, s: Math.max(startOf(e).getTime(), d0), en: Math.min(endOf(e).getTime(), d1) }))
    .sort((a, b) => a.s - b.s || b.en - a.en);
  const out: Seg[] = [];
  let cluster: (Seg & { en: number })[] = [], clusterEnd = -Infinity, ends: number[] = [];
  const close = () => { const n = ends.length; for (const c of cluster) c.cols = n; cluster = []; ends = []; };
  for (const x of items) {
    if (x.s >= clusterEnd) { close(); clusterEnd = -Infinity; }
    const minEnd = Math.max(x.en, x.s + 20 * 60_000); // very short events still get room for a line of text
    let col = ends.findIndex((t) => t <= x.s);
    if (col < 0) { col = ends.length; ends.push(minEnd); } else ends[col] = minEnd;
    const seg = { e: x.e, top: ((x.s - d0) / 3_600_000) * HOUR, height: Math.max(((x.en - x.s) / 3_600_000) * HOUR, 20), col, cols: 1, en: minEnd };
    cluster.push(seg); out.push(seg);
    clusterEnd = Math.max(clusterEnd, minEnd);
  }
  close();
  return out;
}
/** You answered maybe: a dashed outline, and "Maybe" with the time. */
const isMaybe = (e: CalEvent) => e.myStatus === "TENTATIVE";
/** Events with an online meeting: what the camera on them says, and the place to show (without the meeting). */
type Meetings = Map<string, { title: string; place: string }>;
const placeOf = (e: CalEvent, meet: Meetings) => meet.get(e.id)?.place ?? e.location;
function MeetIcon({ m, size }: { m?: { title: string }; size: number }) {
  return m ? <Icon name="video" size={size} className="ev-talk" title={m.title} /> : null;
}
function TimeGrid({ days, events, meet, selectedId, onOpen, onNew, drag, onDrag }: { days: Date[]; events: CalEvent[]; meet: Meetings; selectedId?: string; onOpen: (e: CalEvent) => void; onNew: (d: Date, allDay?: boolean) => void;
  drag?: DragView | null; onDrag?: DragStart }) {
  const scroller = useRef<HTMLDivElement>(null);
  const [now, setNow] = useState(() => new Date());
  useEffect(() => { const t = setInterval(() => setNow(new Date()), 60_000); return () => clearInterval(t); }, []);
  // opens at 07:00, with that hour's label whole (it sits across the line)
  useEffect(() => { if (scroller.current) scroller.current.scrollTop = 7 * HOUR - 10; }, [days.length]);
  const allDay = (d: Date) => events.filter((e) => (e.allDay || endOf(e).getTime() - startOf(e).getTime() >= 86_400_000) && startOf(e) < addDays(d, 1) && endOf(e) > d);
  const timed = events.filter((e) => !e.allDay && endOf(e).getTime() - startOf(e).getTime() < 86_400_000);
  // the hours' scroll bar takes room from their columns (where scroll bars aren't overlaid): the day headers and the
  // all-day row above leave the same room, so their columns line up with the days below
  const [bar, setBar] = useState(0);
  useEffect(() => {
    const el = scroller.current; if (!el) return;
    const measure = () => setBar(el.offsetWidth - el.clientWidth);
    measure();
    const ro = new ResizeObserver(measure); ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const cols = { gridTemplateColumns: `56px repeat(${days.length}, minmax(0, 1fr))` };
  const headCols = { ...cols, paddingRight: bar || undefined };
  return (
    <div className="tg">
      <div className="tg-head" style={headCols}>
        <span />
        {days.map((d) => <div key={ymd(d)} className={`tg-day${sameDay(d, now) ? " today" : ""}`}>{fmtDayShort(d)}</div>)}
      </div>
      <div className="tg-allday" style={headCols}>
        <span className="tg-allday-label">{t("All day")}</span>
        {days.map((d) => (
          <div key={ymd(d)} className={`tg-allday-cell${drag?.kind === "day" && drag.to && sameDay(drag.to.day, d) ? " drop" : ""}`} data-day={ymd(d)} data-allday="" onDoubleClick={() => onNew(d, true)}>
            {allDay(d).map((e) => <EventChip key={e.id} e={e} meet={meet.get(e.id)} selected={e.id === selectedId} onOpen={onOpen} dragging={drag?.e.id === e.id} onDrag={onDrag && ((x) => onDrag(x, e, "day", d, 0))} />)}
            {drag?.kind === "day" && drag.to && drag.times && sameDay(drag.to.day, d) && <DragGhostChip v={drag} />}
          </div>
        ))}
      </div>
      <div className="tg-scroll" ref={scroller}>
        <div className="tg-body" style={{ ...cols, height: 24 * HOUR }}>
          <div className="tg-hours">{Array.from({ length: 24 }, (_, h) => <span key={h} style={{ top: h * HOUR }}>{h ? fmtHour(h) : ""}</span>)}</div>
          {days.map((d) => (
            <div key={ymd(d)} className="tg-col" data-day={ymd(d)} onClick={(ev) => {
              if (ev.target !== ev.currentTarget) return;
              const y = ev.nativeEvent.offsetY, half = Math.floor(y / (HOUR / 2));
              onNew(new Date(d.getFullYear(), d.getMonth(), d.getDate(), Math.floor(half / 2), (half % 2) * 30));
            }}>
              {layoutDay(d, timed).map((s) => (
                <button key={s.e.id} className={`tg-event${s.e.id === selectedId ? " sel" : ""}${s.e.status === "CANCELLED" ? " cancelled" : ""}${isMaybe(s.e) ? " maybe" : ""}${onDrag && mayDrag(s.e) ? " movable" : ""}${drag?.e.id === s.e.id ? " dragging" : ""}`}
                  style={{ top: s.top, height: s.height, left: `calc(${(s.col / s.cols) * 100}% + 2px)`, width: `calc(${100 / s.cols}% - 4px)`, ["--ev" as any]: s.e.color || "var(--c-primary)" }}
                  data-ev={s.e.id} onClick={() => onOpen(s.e)} onPointerDown={onDrag && ((x) => onDrag(x, s.e, "time", d, (s.top / HOUR) * 60))}>
                  <b><span className="tg-title">{s.e.title}</span><MeetIcon m={meet.get(s.e.id)} size={13} /></b>
                  {s.height >= 36 && <span className="tg-when">{fmtTimeRange(startOf(s.e), endOf(s.e))}{isMaybe(s.e) ? " · Maybe" : ""}</span>}
                  {s.height >= 72 && placeOf(s.e, meet) && <span>{placeOf(s.e, meet)}</span>}
                </button>
              ))}
              {drag?.kind === "time" && drag.to && drag.times && sameDay(drag.to.day, d) && (
                <div className="tg-event tg-ghost" aria-hidden="true" style={{ top: (drag.to.minutes / 60) * HOUR, height: Math.max(Math.min((drag.times.end.getTime() - drag.times.start.getTime()) / 3_600_000, 24 - drag.to.minutes / 60) * HOUR, 20), left: 2, width: "calc(100% - 4px)", ["--ev" as any]: drag.e.color || "var(--c-primary)" }}>
                  <b><span className="tg-title">{drag.e.title}</span></b>
                  <span className="tg-when">{fmtWeekday(drag.times.start)} {fmtTimeRange(drag.times.start, drag.times.end)}</span>
                </div>
              )}
              {sameDay(d, now) && <div className="tg-now" style={{ top: ((now.getHours() * 60 + now.getMinutes()) / 60) * HOUR }} />}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
function EventChip({ e, meet, selected, onOpen, showTime, dragging, onDrag }: { e: CalEvent; meet?: { title: string }; selected?: boolean; onOpen: (e: CalEvent) => void; showTime?: boolean;
  dragging?: boolean; onDrag?: (x: React.PointerEvent) => void }) {
  return (
    <button className={`ev-chip${e.allDay ? " allday" : ""}${selected ? " sel" : ""}${isMaybe(e) ? " maybe" : ""}${onDrag && mayDrag(e) ? " movable" : ""}${dragging ? " dragging" : ""}`} style={{ ["--ev" as any]: e.color || "var(--c-primary)" }} data-ev={e.id}
      onClick={(x) => { x.stopPropagation(); onOpen(e); }} onPointerDown={onDrag}
      title={e.allDay ? e.title : `${e.title}, ${fmtTimeRange(startOf(e), endOf(e))}${isMaybe(e) ? ` · ${t("Maybe")}` : ""}`}>
      {showTime && !e.allDay && <span className="ev-time">{fmtTime(startOf(e))}</span>}
      <span className="ev-title">{e.title}</span>
      <MeetIcon m={meet} size={12} />
    </button>
  );
}

/** Where a dragged event would land, by day: the month view's cell, or the all-day row's. */
function DragGhostChip({ v }: { v: DragView }) {
  const s = v.times!.start;
  return (
    <span className={`ev-chip ev-ghost${v.e.allDay ? " allday" : ""}`} aria-hidden="true" style={{ ["--ev" as any]: v.e.color || "var(--c-primary)" }}>
      {!v.e.allDay && <span className="ev-time">{fmtTime(s)}</span>}
      <span className="ev-title">{v.e.title}</span>
    </span>
  );
}

// ---- month ----
function MonthGrid({ anchor, from, events, meet, onOpen, onNew, onDay, drag, onDrag }: { anchor: Date; from: Date; events: CalEvent[]; meet: Meetings; onOpen: (e: CalEvent) => void; onNew: (d: Date) => void; onDay: (d: Date) => void;
  drag?: DragView | null; onDrag?: DragStart }) {
  const today = sod(new Date());
  const days = Array.from({ length: 42 }, (_, i) => addDays(from, i));
  return (
    <div className="mg">
      <div className="mg-head">{days.slice(0, 7).map((d) => <span key={d.getDay()}>{fmtWeekday(d)}</span>)}</div>
      <div className="mg-grid">
        {days.map((d) => {
          const list = events.filter((e) => startOf(e) < addDays(d, 1) && (endOf(e) > d || (+endOf(e) === +startOf(e) && sameDay(startOf(e), d))))
            .sort((a, b) => Number(b.allDay) - Number(a.allDay) || startOf(a).getTime() - startOf(b).getTime());
          const more = list.length - 3;
          const here = !!drag?.to && !!drag.times && sameDay(drag.to.day, d);
          return (
            <div key={ymd(d)} data-day={ymd(d)} data-month="" className={`mg-cell${d.getMonth() !== anchor.getMonth() ? " out" : ""}${sameDay(d, today) ? " today" : ""}${here ? " drop" : ""}`} onClick={(x) => { if (x.target === x.currentTarget) onNew(d); }}>
              <button className="mg-date" aria-label={fmtLongDay(d)} onClick={() => onDay(d)}>{d.getDate()}</button>
              {here && <DragGhostChip v={drag!} />}
              {list.slice(0, more > 0 ? 2 : 3).map((e) => <EventChip key={e.id} e={e} meet={meet.get(e.id)} onOpen={onOpen} showTime dragging={drag?.e.id === e.id} onDrag={onDrag && ((x) => onDrag(x, e, "day", d, 0))} />)}
              {more > 0 && <button className="mg-more" onClick={() => onDay(d)}>{more + 1} more</button>}
            </div>
          );
        })}
      </div>
    </div>
  );
}

// ---- year: twelve small months, each day with how busy it is ----
function YearView({ year, events, onDay }: { year: number; events: CalEvent[]; onDay: (d: Date) => void }) {
  const today = sod(new Date());
  // the events of each day (by YYYY-MM-DD), and the colours of the first few
  const byDay = useMemo(() => {
    const m = new Map<string, CalEvent[]>();
    for (const e of events) {
      const s = sod(startOf(e)), en = endOf(e);
      const last = +en === +startOf(e) ? s : e.allDay ? addDays(en, -1) : sod(new Date(en.getTime() - 1));
      for (let d = s, n = 0; d <= last && n < 366; d = addDays(d, 1), n++) {
        if (d.getFullYear() !== year) continue;
        const k = ymd(d);
        m.set(k, [...(m.get(k) ?? []), e]);
      }
    }
    return m;
  }, [events, year]);
  return (
    <div className="yv">
      {Array.from({ length: 12 }, (_, mo) => {
        const month = new Date(year, mo, 1), first = sow(month);
        const days = Array.from({ length: 42 }, (_, i) => addDays(first, i));
        return (
          <section key={mo} className="yv-month" aria-label={fmtMonth(month)}>
            <h2>{fmtWith(month, { month: "long" })}</h2>
            <div className="yv-grid">
              {days.slice(0, 7).map((d) => <span key={`h${d.getDay()}`} className="mini-dow" aria-hidden="true">{fmtWeekday(d).slice(0, 2)}</span>)}
              {days.map((d) => {
                if (d.getMonth() !== mo) return <span key={ymd(d)} className="yv-day out" aria-hidden="true" />;
                const list = byDay.get(ymd(d)) ?? [];
                const colors = [...new Set(list.map((e) => e.color || "var(--c-primary)"))].slice(0, 3);
                const label = `${fmtLongDay(d)}: ${list.length ? tn("{count} event", "{count} events", list.length) : t("nothing")}`;
                return (
                  <button key={ymd(d)} className={`yv-day${sameDay(d, today) ? " today" : ""}${list.length ? " busy" : ""}`} aria-label={label}
                    title={list.length ? `${label}\n${list.slice(0, 6).map((e) => `${e.allDay ? "" : `${fmtTime(startOf(e))} `}${e.title}`).join("\n")}${list.length > 6 ? "\n…" : ""}` : undefined}
                    style={list.length ? { ["--n" as any]: Math.min(list.length, 4) } : undefined} onClick={() => onDay(d)}>
                    {d.getDate()}
                    {colors.length > 0 && <span className="yv-dots">{colors.map((c) => <i key={c} style={{ background: c }} />)}</span>}
                  </button>
                );
              })}
            </div>
          </section>
        );
      })}
    </div>
  );
}

// ---- agenda ----
function Agenda({ from, to, events, meet, onOpen, empty = t("Nothing in the next 30 days.") }: { from: Date; to: Date; events: CalEvent[]; meet: Meetings; onOpen: (e: CalEvent) => void; empty?: string }) {
  const days: Date[] = [];
  for (let d = from; d < to; d = addDays(d, 1)) days.push(d);
  const groups = days.map((d) => ({ d, list: events.filter((e) => startOf(e) < addDays(d, 1) && (endOf(e) > d || sameDay(startOf(e), d))) })).filter((g) => g.list.length);
  if (!groups.length) return <div className="cal-empty"><p className="hint">{empty}</p></div>;
  return (
    <div className="agenda">
      {groups.map((g) => (
        <section key={ymd(g.d)} className="agenda-day">
          <h2 className={sameDay(g.d, new Date()) ? "today" : ""}>{fmtLongDay(g.d)}</h2>
          {g.list.map((e) => (
            <button key={e.id} className="agenda-row" data-ev={e.id} onClick={() => onOpen(e)}>
              <span className="agenda-time">{e.allDay ? t("All day") : fmtTimeRange(startOf(e), endOf(e))}</span>
              <span className="cal-swatch" style={{ background: e.color || "var(--c-primary)" }} />
              <span className="agenda-title">{e.title}{isMaybe(e) && <span className="hint"> · {t("Maybe")}</span>}{placeOf(e, meet) && <span className="hint"> · {placeOf(e, meet)}</span>}</span>
              <MeetIcon m={meet.get(e.id)} size={13} />
              {e.recurring && <Icon name="refresh" size={13} />}
            </button>
          ))}
        </section>
      ))}
    </div>
  );
}

// ---- one event ----
const ANSWERS: { value: "ACCEPTED" | "TENTATIVE" | "DECLINED"; label: string }[] = [{ value: "ACCEPTED", label: N_("Going") }, { value: "TENTATIVE", label: N_("Maybe") }, { value: "DECLINED", label: N_("Not going") }];
function EventPanel({ event: e, calendar, onClose, onEdit, onDelete, onExport, onAnswer }: { event: CalEvent; calendar?: CalInfo; onClose: () => void; onEdit: () => void; onDelete: () => void; onExport: () => void; onAnswer: (e: CalEvent, a: "ACCEPTED" | "TENTATIVE" | "DECLINED") => void }) {
  const hint = useHints(); // re-rendered when Settings changes a shortcut
  const toast = useToast();
  const meeting = talkLinkIn(ncBaseUrls(useNc()), e.location, e.description); // a Talk meeting on one of the user's own Nextclouds
  const live = meeting && e.status !== "CANCELLED" ? meeting : null;
  const nc = useNc();
  const conn = live ? ncAt(nc, live) : null; // the Nextcloud the meeting is on
  const ig = useIntegrations(true, conn);
  const info = useMeetingInfo(live && talkToken(live), !!ig?.talk, conn); // nothing shown when Talk cannot say
  const password = meeting ? passwordIn(e.description) : null;
  // a Teams or Google Meet meeting, when there is no Talk one
  const online = meeting ? null : meetingIn(e.location, e.description);
  const liveOnline = online && e.status !== "CANCELLED" ? online : null;
  // the meeting's link and password show as the meeting, never as raw lines in the place or the notes; nor does the
  // standard text of a Teams or Meet invitation (its details are in the meeting's section)
  const place = placeWithout(placeOnly(e.location, meeting), online).trim();
  const notes = notesWithout(notesOnly(e.description, meeting), online);
  const s = startOf(e), en = endOf(e);
  const lobbyAt = info?.lobby ? (info.lobbyTimer ? new Date(info.lobbyTimer * 1000) : e.allDay ? null : s) : null;
  // the people: you when you organize it (you were not invited), names where the event has them, counted as shown
  const nameOf = (email: string) => e.attendees.find((a) => a.email === email)?.name || email;
  const people = [
    ...(e.organizer ? [{ key: e.organizer, label: e.myStatus == null ? t("You") : nameOf(e.organizer), chip: <span className="chip on">{t("Organizer")}</span> }] : []),
    ...e.attendees.filter((a) => a.email !== e.organizer).map((a) => ({
      key: a.email, label: a.name || a.email,
      chip: <span className={`chip${a.status === "ACCEPTED" ? " ok" : a.status === "DECLINED" ? " bad" : ""}`}>{STATUS_TEXT[a.status] ? t(STATUS_TEXT[a.status]!) : a.status}</span>,
    })),
  ];
  return (
    <aside className="cal-panel" aria-label={t("Event")}>
      <div className="cal-panel-head">
        <span className="cal-swatch lg" style={{ background: e.color || "var(--c-primary)" }} />
        <h2>{e.title}</h2>
        <IconButton icon="x" label={t("Close")} hint="Esc" onClick={onClose} />
      </div>
      <div className="cal-panel-body">
        <div className="cal-fact"><Icon name="clock" size={15} /><span>
          {!e.allDay && sameDay(s, en) ? <>{fmtLongDay(s)}<br />{fmtTimeRange(s, en)}</> : whenText(e)}
          {!e.allDay && e.timeZone && e.timeZone !== "UTC" && e.timeZone !== myZone() && isZone(e.timeZone) && <><br /><span className="hint">{t("{time} in {zone}", { time: wallIn(s, e.timeZone).time, zone: e.timeZone.replace(/_/g, " ") })}</span></>}
          {e.recurring && <><br /><span className="hint">{repeatText(e)}</span></>}</span></div>
        {e.reminder != null && <div className="cal-fact"><Icon name="bell" size={15} /><span>{e.reminder === 0 ? t("Reminder at the start") : t("Reminder {when}", { when: reminderText(e.reminder) })}</span></div>}
        <div className="cal-fact"><Icon name="calendar" size={15} /><span>{calendar?.name ?? t("Calendar")}{calendar && <span className="hint"> · {calendar.account}</span>}</span></div>
        {place && <div className="cal-fact"><Icon name="pin" size={15} /><span>{place}</span></div>}
        {e.status === "CANCELLED" && <div className="note warning">{t("This event was cancelled.")}</div>}
        {live && (
          <section className="cal-sec cal-talk-sec" aria-label={t("Talk meeting")}>
            <div className="cal-sec-head">{t("Talk meeting")}</div>
            <button className="btn primary cal-join" onClick={() => openTalk(live, toast, e.title)}><Icon name="video" size={16} /> {t("Join meeting")}</button>
            {password && <div className="cal-fact cal-pw"><Icon name="lock" size={15} /><span>{tNode("Password {password}", { password: <code>{password}</code> })}</span><CopyPassword password={password} /></div>}
            {lobbyAt && <div className="cal-fact"><Icon name="door" size={15} /><span>{t("Guests wait in the lobby until {time}", { time: fmtTime(lobbyAt) })}</span></div>}
            {info && <div className="cal-fact"><Icon name="users" size={15} /><span>{info.public ? t("Anyone with the link can join") : t("Only people added in Talk can join")}</span></div>}
          </section>
        )}
        {liveOnline && <OnlineMeetingSection m={liveOnline} />}
        {e.myStatus && !e.readOnly && e.status !== "CANCELLED" && (
          <div className="cal-answer">
            <span className="field-label">{t("Your answer")}</span>
            <div className="seg" role="group" aria-label={t("Your answer")}>
              {ANSWERS.map((a) => <button key={a.value} className={e.myStatus === a.value ? "on" : ""} aria-pressed={e.myStatus === a.value} onClick={() => onAnswer(e, a.value)}>{t(a.label)}</button>)}
            </div>
          </div>
        )}
        {notes && <p className="cal-desc">{notes}</p>}
        {people.length > 0 && (
          <div className="cal-people">
            <div className="cal-sec-head">{tn("{count} person", "{count} people", people.length)}</div>
            {people.map((p) => <div key={p.key} className="cal-person"><span title={p.key}>{p.label}</span>{p.chip}</div>)}
          </div>
        )}
      </div>
      <div className="cal-panel-foot">
        {e.readOnly ? <span className="hint">{t("This calendar is read-only.")}</span> : (
          <>
            <button className="btn" title={withHint(t("Edit"), hint("calEdit"))} onClick={onEdit}><Icon name="edit" size={15} /> {t("Edit")}</button>
            <button className="btn danger" title={withHint(t("Delete"), hint("calDelete"))} onClick={onDelete}><Icon name="trash" size={15} /> {t("Delete…")}</button>
          </>
        )}
        <span style={{ flex: 1 }} />
        <IconButton icon="download" label={t("Export as .ics")} onClick={onExport} />
      </div>
    </aside>
  );
}

/**
 * A Teams or Google Meet meeting in the event panel, laid out as a Talk meeting is: Join opens the link in the browser (which
 * hands it to the service's app when that is installed), and the line under it says where it goes.
 */
function OnlineMeetingSection({ m }: { m: OnlineMeeting }) {
  const copy = useCopy();
  return (
    <section className="cal-sec cal-talk-sec" aria-label={m.name}>
      <div className="cal-sec-head">{m.name}</div>
      <button className="btn primary cal-join" title={m.url} onClick={() => openMeeting(m.url)}><Icon name="video" size={16} /> {t("Join meeting")}</button>
      <div className="cal-fact cal-meet-link"><Icon name="link" size={15} /><span className="hint">{m.shown}</span></div>
      {m.meetingId && <div className="cal-fact cal-pw"><Icon name="hash" size={15} /><span>{tNode("Meeting ID {id}", { id: <code>{m.meetingId}</code> })}</span>
        <IconButton icon="copy" label={t("Copy the meeting ID")} onClick={() => { copy(m.meetingId!.replace(/\s+/g, ""), t("the meeting ID")); }} /></div>}
      {m.passcode && <div className="cal-fact cal-pw"><Icon name="lock" size={15} /><span>{tNode("Passcode {code}", { code: <code>{m.passcode}</code> })}</span>
        <IconButton icon="copy" label={t("Copy the passcode")} onClick={() => { copy(m.passcode!, t("the passcode")); }} /></div>}
      {m.dialIn && <div className="cal-fact"><Icon name="phone" size={15} /><span>{m.dialIn.number}<br />
        <span className="hint">{t(m.dialIn.label)} {m.dialIn.code}</span></span></div>}
    </section>
  );
}

// ---- the editor ----
interface Draft { title: string; allDay: boolean; startDate: string; startTime: string; endDate: string; endTime: string;
  /** one of the simple choices; "rule" for a repeat made in the custom repeat dialog (or one it can show), in `rrule`; "custom" for
   * one set in another app that the dialog can't show, kept as it is */
  repeat: Repeat | "custom" | "rule"; rrule: string; location: string; description: string; calendarId: string;
  /** the zone the times are in: the event's own, or yours (also for an event in UTC or without a zone) */
  timeZone: string;
  /** minutes before; null for none; "custom" for one set in another app that isn't in the list */
  reminder: number | null | "custom" }
function draftAt(start: Date, allDay: boolean): Partial<Draft> {
  const end = allDay ? start : new Date(start.getTime() + 3_600_000);
  return { allDay, startDate: ymd(start), startTime: hm(start), endDate: ymd(end), endTime: hm(end) };
}
/** The event as the editor shows it: its place and notes without the Talk meeting's lines (`meeting`: its link, when it has one). */
function draftOf(e: CalEvent, meeting: string | null): Draft {
  const s = startOf(e), en = endOf(e);
  const lastDay = e.allDay ? addDays(en, -1) : en;
  const timeZone = e.timeZone && e.timeZone !== "UTC" && isZone(e.timeZone) ? e.timeZone : myZone();
  const ws = e.allDay ? { date: ymd(s), time: hm(s) } : wallIn(s, timeZone), we = e.allDay ? { date: ymd(lastDay), time: hm(en) } : wallIn(en, timeZone);
  const reminder = e.reminder == null ? null : REMINDERS.some((r) => r.value === e.reminder) ? e.reminder : "custom";
  const rule = e.repeat === "custom" && e.rrule ? parseRule(e.rrule, parseDay(ws.date)) : null;
  return { title: e.title, allDay: e.allDay, startDate: ws.date, startTime: ws.time, endDate: we.date, endTime: we.time,
    repeat: rule ? "rule" : (e.repeat as Draft["repeat"]) || "none", rrule: rule ? e.rrule! : "",
    location: placeOnly(e.location, meeting), description: notesOnly(e.description, meeting), calendarId: e.calendarId, timeZone, reminder };
}
function EventEditor({ event, init, calendars, onClose, onSaved }: { event?: CalEvent; init?: Partial<Draft>; calendars: CalInfo[]; onClose: () => void; onSaved: () => void }) {
  const toast = useToast();
  const copy = useCopy();
  const askConversation = useAskAboutConversation();
  const nc = useNc();
  // the event's Talk meeting: shown as the meeting (Location), its link and password kept out of the fields and written back on Save
  const origMeeting = event ? talkLinkIn(ncBaseUrls(nc), event.location, event.description) : null;
  const knownPassword = origMeeting && event ? passwordIn(event.description) : null;
  const [d, setD] = useState<Draft>(() => event ? draftOf(event, origMeeting) : { title: "", allDay: false, startDate: ymd(new Date()), startTime: "09:00", endDate: ymd(new Date()), endTime: "10:00", repeat: "none", rrule: "", location: "", description: "", calendarId: calendars[0]?.id ?? "", timeZone: myZone(), reminder: null, ...init });
  const [first] = useState(d); // the zone and reminder as they were: sent only when changed here
  // a new event starts with the default reminder (Settings > Calendars and contacts), none when it lasts all day, until one is chosen
  const [defaultReminder, setDefaultReminder] = useState<number | null>(15);
  const [chose, setChose] = useState(false);
  useEffect(() => { if (!event) api<{ defaultReminder: number | null }>("/calendar/settings").then((s) => setDefaultReminder(s.defaultReminder)).catch(() => {}); }, [event]);
  useEffect(() => { if (!event && !chose) setD((x) => ({ ...x, reminder: x.allDay ? null : defaultReminder })); }, [event, chose, defaultReminder, d.allDay]);
  const zones = useMemo(() => { const l = zoneList(); return l.includes(d.timeZone) ? l : [d.timeZone, ...l]; }, [d.timeZone]);
  // the Nextcloud address can come after the editor opened: the meeting's lines come out of the fields then
  const stripped = useRef(!!origMeeting);
  useEffect(() => {
    if (!origMeeting || stripped.current) return;
    stripped.current = true;
    setD((x) => ({ ...x, location: placeOnly(x.location, origMeeting), description: notesOnly(x.description, origMeeting) }));
  }, [origMeeting]);
  const [scope, setScope] = useState<Scope>("occurrence");
  // the custom repeat dialog, open with the form it starts from
  const [repeatAsk, setRepeatAsk] = useState<RepeatForm | null>(null);
  const ruleStart = parseDay(d.startDate || ymd(new Date()));
  const chooseRepeat = (v: string) => {
    if (v !== "edit") { set({ repeat: v as Draft["repeat"] }); return; }
    const simple: Record<string, RepeatForm["freq"]> = { daily: "DAILY", weekly: "WEEKLY", monthly: "MONTHLY", yearly: "YEARLY" };
    setRepeatAsk((d.repeat === "rule" ? parseRule(d.rrule, ruleStart) : null) ?? defaultForm(ruleStart, simple[d.repeat] ?? "WEEKLY"));
  };
  const repeatChosen = (f: RepeatForm) => {
    setRepeatAsk(null);
    const simple = simpleOf(f, ruleStart);
    set(simple ? { repeat: simple, rrule: "" } : { repeat: "rule", rrule: toRule(f, ruleStart) });
  };
  const [busy, setBusy] = useState(false), [err, setErr] = useState("");
  const set = (p: Partial<Draft>) => setD((x) => ({ ...x, ...p }));
  // the people invited: those of the event (but its organizer), as "Name <address>" for the address field
  const invitedAt = useMemo(() => (event?.attendees ?? []).filter((a) => a.email.toLowerCase() !== event?.organizer.toLowerCase())
    .map((a) => a.name && a.name !== a.email ? `${a.name.replace(/[",;<>]/g, "")} <${a.email}>` : a.email).join(", "), [event]);
  const [people, setPeople] = useState(invitedAt);
  const removedSome = parseRecipients(invitedAt).some((a) => !parseRecipients(people).some((p) => p.address.toLowerCase() === a.address.toLowerCase()));
  const invitedNow = useMemo(() => parseRecipients(people).filter((p) => p.valid).map((p) => ({ email: p.address, name: p.label !== p.address ? p.label : "" })), [people]);
  const title = useRef<HTMLInputElement>(null);
  useEffect(() => { title.current?.focus(); }, []);
  useEffect(() => { const h = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented) { e.preventDefault(); onClose(); } }; window.addEventListener("keydown", h); return () => window.removeEventListener("keydown", h); }, [onClose]);

  // a Talk meeting: offered for new events and for your own (not for one you were only invited to). A new one is made only when
  // the event is saved, so Cancel leaves nothing behind in Talk.
  // on the Nextcloud the meeting is on; a new one on the Nextcloud of the event's calendar (the main one for a calendar elsewhere)
  const [removed, setRemoved] = useState(false);
  const meeting = removed ? null : origMeeting;
  const calConn = nc.connections.find((c) => c.id === calendars.find((k) => k.id === d.calendarId)?.nextcloudId) ?? null;
  const meetConn = meeting ? ncAt(nc, meeting) : calConn;
  const ig = useIntegrations(true, meetConn);
  const topts = ig?.talkOptions ?? null;
  const mine = !event || event.myStatus == null;
  const mayTalk = !!ig?.talk && mine;
  const info: MeetingInfo | null | undefined = useMeetingInfo(meeting && talkToken(meeting), !!ig?.talk, meetConn);
  const loadingInfo = !!meeting && !!ig?.talk && info === undefined;
  const [plan, setPlan] = useState<MeetingOpts | null>(null); // a new meeting, made on Save
  const [edit, setEdit] = useState<MeetingOpts | null>(null); // changes to the meeting there is, when you moderate it
  // a conversation made for an event is changed or deleted with it; one the text merely links to (any conversation, written
  // there by whoever wrote the event) is left as it is in Talk
  const ours = !!info?.eventRoom;
  useEffect(() => { setEdit(info && mayManageConversation(info, "moderate") ? { public: info.public, password: undefined, lobby: info.lobby } : null); }, [info]);
  const [dropRoom, setDropRoom] = useState<string | null>(null); // a conversation to delete once the event is saved without it
  const addTalk = () => setPlan({ public: true, password: topts?.forcePasswords ? newPassword() : null, lobby: false });
  const removeTalk = async () => {
    if (info && mayManageConversation(info, "delete")) {
      const c = await askConversation(d.title.trim() || event?.title || t("New event"), false, info.name);
      if (!c) return;
      setDropRoom(c === "delete" ? info.token : null);
    }
    setRemoved(true);
  };
  const startAt = d.allDay ? null : atWall(d.startDate, d.startTime, d.timeZone);
  const endAt = d.allDay ? null : atWall(d.endDate, d.endTime, d.timeZone);
  const timesOk = !!startAt && !!endAt && !isNaN(startAt.getTime()) && !isNaN(endAt.getTime()) && endAt > startAt;
  /** A time picked in free/busy: the event moves there, as long as it was. */
  const moveTo = (at: Date) => {
    if (!startAt || !endAt) return;
    const ws = wallIn(at, d.timeZone), we = wallIn(new Date(at.getTime() + (endAt.getTime() - startAt.getTime())), d.timeZone);
    set({ startDate: ws.date, startTime: ws.time, endDate: we.date, endTime: we.time });
  };
  const lobbyAt = startAt && !isNaN(startAt.getTime()) ? fmtTime(startAt) : null;
  const talkChanges = !!plan || !!edit || !!dropRoom;

  const save = async () => {
    setErr("");
    const start = d.allDay ? d.startDate : atWall(d.startDate, d.startTime, d.timeZone).toISOString();
    const end = d.allDay ? ymd(addDays(parseDay(d.endDate < d.startDate ? d.startDate : d.endDate), 1)) : atWall(d.endDate, d.endTime, d.timeZone).toISOString();
    if (!d.allDay && new Date(end) <= new Date(start)) { setErr(t("The event ends before it starts.")); return; }
    const name = d.title.trim() || t("New event");
    const body: Record<string, unknown> = { title: name, allDay: d.allDay, start, end };
    const invited = parseRecipients(people);
    if (invited.some((p) => !p.valid)) { setErr(t("Not an email address: {address}", { address: invited.find((p) => !p.valid)!.raw })); return; }
    // sent only when changed here, so an event from another app keeps its list as that app wrote it
    if (mine && people !== invitedAt) body.attendees = invited.map((p) => ({ email: p.address, ...(p.label !== p.address ? { name: p.label } : {}) }));
    if (!event || !event.recurring || scope !== "occurrence") {
      // a rule of your own only when made or changed here: one there is keeps what it has (a count left after "this and following")
      if (d.repeat === "rule") { if (!event || d.rrule !== first.rrule || first.repeat !== "rule") body.rrule = d.rrule; }
      else if (d.repeat !== "custom") body.repeat = d.repeat;
    }
    // your zone for a new event; for one there is, only a zone chosen here (it keeps its own otherwise)
    if (!d.allDay && (!event || d.timeZone !== first.timeZone)) body.timeZone = d.timeZone;
    if (d.reminder !== "custom" && (!event || d.reminder !== first.reminder)) body.reminder = d.reminder;
    const unix = (iso: string) => Math.floor(new Date(iso).getTime() / 1000);
    const startUnix = d.allDay ? undefined : unix(start), endUnix = d.allDay ? undefined : unix(end);
    setBusy(true);
    let made: string | null = null;
    // the link and password go into the event (and so into the invitation): as they were, or as changed here
    let url = meeting, password = meeting ? knownPassword : null;
    try {
      if (plan) {
        const when = d.allDay ? fmtLongDay(parseDay(d.startDate)) : `${fmtLongDay(new Date(start))}, ${fmtTimeRange(new Date(start), new Date(end))}`;
        const r = await api<{ token: string; url: string }>("/nextcloud/talk/meeting", { method: "POST", body: JSON.stringify({
          ...ncField(calConn), name, public: plan.public, password: plan.public ? plan.password ?? "" : "", lobby: plan.lobby && !d.allDay, start: startUnix, end: endUnix, description: `${name}: ${when}`,
        }) });
        made = r.token;
        url = r.url;
        password = plan.public ? plan.password ?? null : null;
      } else if (meeting && info?.canModerate && edit) {
        // the meeting follows the event: its name, and the lobby opening at the (new) start
        const patch: Record<string, unknown> = {};
        if (event && name !== event.title) patch.name = name;
        if (edit.public !== info.public) patch.public = edit.public;
        if (edit.public && typeof edit.password === "string") patch.password = edit.password;
        if (edit.public && edit.password === null && info.hasPassword) patch.password = "";
        if (edit.lobby !== info.lobby) patch.lobby = edit.lobby;
        if (edit.lobby && startUnix && startUnix !== info.lobbyTimer) patch.start = startUnix;
        if (Object.keys(patch).length) await api(`/nextcloud/talk/meeting/${info.token}${ncParam(meetConn)}`, { method: "PATCH", body: JSON.stringify(patch) });
        // an old password no longer opens the meeting
        if (!edit.public || edit.password === null) password = null;
        else if (typeof edit.password === "string") password = edit.password;
      }
      const [location, description] = url ? withMeeting(d.location, d.description, url, password) : [d.location.trim(), d.description];
      Object.assign(body, { location, description });
      const r = event
        ? await api<{ queued?: boolean; invitationError?: string }>(`/calendar/event?id=${encodeURIComponent(event.id)}`, { method: "PATCH", body: JSON.stringify({ ...body, scope: event.recurring ? scope : "series", occurrenceStart: event.start }) })
        : await api<{ queued?: boolean; invitationError?: string }>("/calendar/events", { method: "POST", body: JSON.stringify({ ...body, calendarId: d.calendarId }) });
      made = null;
      if (dropRoom) await api(`/nextcloud/talk/meeting/${dropRoom}${ncParam(origMeeting ? ncAt(nc, origMeeting) : null)}`, { method: "DELETE" }).catch((e: any) => toast({ kind: "error", message: t("The Talk conversation is still there: {error}", { error: e.message }) }));
      toast({ kind: "success", message: r.queued ? t("Saved here; it goes to the calendar server when it can be reached") : event ? t("Event saved") : t("Event added") });
      if (r.invitationError) toast({ kind: "error", ttl: 15000, message: serverText(r.invitationError) });
      onSaved();
    } catch (e: any) {
      // the event was not saved: the meeting made for it goes again
      if (made) await api(`/nextcloud/talk/meeting/${made}${ncParam(calConn)}`, { method: "DELETE" }).catch(() => {});
      setErr(e.message);
    }
    setBusy(false);
  };

  return (
    <FloatWindow kind="event" as="form" width="min(560px, 100%)" onBackdrop={onClose} className="modal cal-editor" label={event ? t("Edit event") : t("New event")} onSubmit={(e) => { e.preventDefault(); save(); }}>
        <div className="modal-head"><b>{event ? t("Edit event") : t("New event")}</b><span style={{ flex: 1 }} /><IconButton icon="x" label={t("Close")} hint="Esc" onClick={onClose} /></div>
        <div className="modal-body cal-form">
          <label className="field"><span className="field-label">{t("Title")}</span><input ref={title} value={d.title} onChange={(e) => set({ title: e.target.value })} placeholder={t("New event")} /></label>
          <label className="check-row"><input type="checkbox" checked={d.allDay} onChange={(e) => set({ allDay: e.target.checked })} /><span>{t("All day")}</span></label>
          <div className="cal-when">
            <label className="field"><span className="field-label">{t("Starts")}</span>
              <span className="cal-dt"><input type="date" value={d.startDate} onChange={(e) => { const v = e.target.value; set({ startDate: v, ...(d.endDate < v ? { endDate: v } : {}) }); }} required />
                {!d.allDay && <TimePicker label={t("Start time")} value={d.startTime} onChange={(startTime) => set({ startTime })} />}</span></label>
            <label className="field"><span className="field-label">{t("Ends")}</span>
              <span className="cal-dt"><input type="date" value={d.endDate} min={d.startDate} onChange={(e) => set({ endDate: e.target.value })} required />
                {!d.allDay && <TimePicker label={t("End time")} value={d.endTime} onChange={(endTime) => set({ endTime })} />}</span></label>
          </div>
          <div className="form-grid g2">
            <label className="field"><span className="field-label">{t("Repeats")}</span>
              <select value={d.repeat} onChange={(e) => chooseRepeat(e.target.value)} disabled={!!event?.recurring && scope === "occurrence"}>
                <option value="none">{t("Does not repeat")}</option><option value="daily">{t("Every day")}</option><option value="weekly">{t("Every week")}</option><option value="monthly">{t("Every month")}</option><option value="yearly">{t("Every year")}</option>
                {d.repeat === "rule" && <option value="rule">{describeRule(d.rrule, ruleStart)}</option>}
                {d.repeat === "custom" && <option value="custom">{t("Custom repeat (as set in another app)")}</option>}
                <option value="edit">{d.repeat === "rule" ? t("Change the custom repeat…") : t("Custom…")}</option>
              </select></label>
            <label className="field"><span className="field-label">{t("Reminder")}</span>
              <select value={String(d.reminder)} onChange={(e) => { setChose(true); set({ reminder: e.target.value === "null" ? null : Number(e.target.value) }); }}>
                {REMINDERS.map((r) => <option key={String(r.value)} value={String(r.value)}>{t(r.label)}</option>)}
                {d.reminder === "custom" && <option value="custom" disabled>{event?.reminder != null ? t("Custom: {reminder}", { reminder: reminderText(event.reminder) }) : t("Custom")}</option>}
              </select></label>
            {!d.allDay && (
              <label className="field"><span className="field-label">{t("Time zone")}</span>
                <select value={d.timeZone} onChange={(e) => set({ timeZone: e.target.value })}>
                  {zones.map((z) => <option key={z} value={z}>{z.replace(/_/g, " ")}</option>)}
                </select></label>
            )}
            {!event && (
              <label className="field"><span className="field-label">{t("Calendar")}</span>
                <select value={d.calendarId} onChange={(e) => set({ calendarId: e.target.value })}>
                  {calendars.map((c) => <option key={c.id} value={c.id}>{c.name} ({c.account})</option>)}
                </select></label>
            )}
          </div>
          <div className="field">
            <span className="field-label" id="cal-loc-label">{t("Location")}</span>
            {meeting ? (
              <MeetingCard url={meeting}>
                <button type="button" className="btn sm" onClick={() => { copy(meeting, t("the link")); }}><Icon name="copy" size={14} /> {t("Copy link")}</button>
                {info && (!info.canModerate || !ours) && <button type="button" className="btn sm" onClick={() => openTalk(meeting, toast, d.title)}><Icon name="video" size={14} /> {t("Join meeting")}</button>}
                {mine && <button type="button" className="btn sm danger" disabled={loadingInfo} onClick={removeTalk}>{mayManageConversation(info, "delete") ? t("Remove meeting…") : t("Remove meeting")}</button>}
              </MeetingCard>
            ) : plan && (
              <MeetingCard url={null}><button type="button" className="btn sm danger" onClick={() => setPlan(null)}>{t("Remove meeting")}</button></MeetingCard>
            )}
            <input aria-labelledby="cal-loc-label" value={d.location} placeholder={meeting || plan ? t("A place too, if there is one") : ""} onChange={(e) => set({ location: e.target.value })} />
            {!meeting && !plan && mayTalk && (
              <div className="cal-talk"><button type="button" className="btn sm" onClick={addTalk}><Icon name="video" size={15} /> {t("Add Talk meeting")}</button>
                <span className="hint">{t("A Nextcloud Talk conversation for the meeting, made when you save.")}</span></div>
            )}
          </div>
          {meeting && info && !info.canModerate && <span className="hint cal-talk-note">{t("Managed in Talk: who can join, the password and the lobby are set there by its moderators.")}</span>}
          {meeting && info && info.canModerate && !ours && <span className="hint cal-talk-note">{t("“{conversation}” was not made for this event, so it is not changed or deleted from here. Manage it in Talk.", { conversation: info.name })}</span>}
          {loadingInfo && <MeetingOptionsLoading />}
          {meeting && edit && info && <MeetingOptions value={edit} onChange={setEdit} options={topts} lobbyAt={lobbyAt} exists hasPassword={info.hasPassword} knownPassword={knownPassword} />}
          {!meeting && plan && <MeetingOptions value={plan} onChange={setPlan} options={topts} lobbyAt={lobbyAt} />}
          {mine && (
            <div className="field cal-people">
              <span className="field-label">{t("People")}</span>
              <RecipientInput label={t("People")} value={people} onChange={setPeople} />
              {people.trim() && <span className="hint">{t("They are emailed the invitation when you save, and later any changes.")}</span>}
              {removedSome && <span className="hint">{t("The people you take off are told the event is cancelled for them.")}</span>}
              {invitedNow.length > 0 && timesOk && startAt && endAt && (
                <FreeBusy start={startAt} end={endAt} people={invitedNow} calendarId={event?.calendarId ?? d.calendarId} uid={event?.uid} onMove={moveTo} />
              )}
            </div>
          )}
          <div className="field">
            <label className="field"><span className="field-label">{t("Notes")}</span><textarea rows={4} value={d.description} onChange={(e) => set({ description: e.target.value })} /></label>
            {(meeting || plan) && <span className="hint">{t("The meeting link and password go into the invitation when you save.")}</span>}
          </div>
          {event?.recurring && (
            <fieldset className="cal-scope">
              <legend className="field-label">{t("This event repeats. Change")}</legend>
              <label className="check-row"><input type="radio" name="scope" checked={scope === "occurrence"} onChange={() => setScope("occurrence")} /><span>{t("Only this one")}</span></label>
              <label className="check-row"><input type="radio" name="scope" checked={scope === "following"} onChange={() => setScope("following")} /><span>{t("This and following events")}</span></label>
              <label className="check-row"><input type="radio" name="scope" checked={scope === "series"} onChange={() => setScope("series")} /><span>{t("Every occurrence")}</span></label>
            </fieldset>
          )}
          {scope === "following" && event?.recurring && <span className="hint">The series ends before this one, and a new series starts with it{mine && event.attendees.length ? "; the people invited are sent both" : ""}.</span>}
          {err && <div className="note error">{err}</div>}
          {repeatAsk && <RepeatDialog start={ruleStart} initial={repeatAsk} onDone={repeatChosen} onCancel={() => setRepeatAsk(null)} />}
        </div>
        <div className="modal-foot"><span className="hint">{talkChanges ? t("Changes to the meeting are made in Talk when you save.") : event ? "" : t("Saved to the calendar on the server.")}</span>
          <div className="row"><button type="button" className="btn" onClick={onClose}>{t("Cancel")}</button><button className="btn primary" disabled={busy}>{busy ? t("Saving…") : t("Save")}</button></div>
        </div>
    </FloatWindow>
  );
}
