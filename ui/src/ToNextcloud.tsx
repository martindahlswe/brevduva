import { useEffect, useState } from "react";
import { api, type MessageFull } from "./api.ts";
import { IconButton } from "./ui.tsx";
import type { ToKind } from "./integrations.ts";
import { N_, t } from "./i18n.ts";
import { TimePicker } from "./TimePicker.tsx";
import { ncField, ncParam, type NcConn } from "./nc.ts";

/** The sender's own Talk conversation when there is none yet (Talk starts it when the message is shared to it). */
const DIRECT = "@direct";
const TITLE: Record<ToKind, string> = { task: N_("Create a task"), event: N_("Create an event"), talk: N_("Share to Talk") };
const pad = (n: number) => String(n).padStart(2, "0");
const localDate = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const localTime = (d: Date) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;

/** Turn a message into a task or an event, or share it to a Talk conversation, in `conn` (the message's account's Nextcloud). */
export function ToNextcloud({ kind, message, conn, onDone, onClose }: { kind: ToKind; message: MessageFull; conn?: NcConn | null; onDone: (text: string, openUrl?: string) => void; onClose: () => void }) {
  const [targets, setTargets] = useState<{ id: string; name: string; direct?: boolean }[] | null>(null);
  const [target, setTarget] = useState("");
  const [title, setTitle] = useState(message.subject || "");
  const [note, setNote] = useState("");
  const [due, setDue] = useState("");
  const next = new Date(); next.setDate(next.getDate() + 1); next.setHours(10, 0, 0, 0);
  const [allDay, setAllDay] = useState(false);
  const [startDay, setStartDay] = useState(localDate(next));
  const [startTime, setStartTime] = useState("10:00");
  const [endTime, setEndTime] = useState("11:00");
  const [location, setLocation] = useState("");
  const [includeText, setIncludeText] = useState(true);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  useEffect(() => {
    const load = kind === "talk"
      // the sender's own conversation first (DIRECT when there is none yet: sharing to it starts it)
      ? api<{ token: string; name: string; direct?: boolean }[]>(`/nextcloud/talk/rooms?email=${encodeURIComponent(message.fromAddr)}${ncParam(conn, "&")}`)
        .then((r) => r.map((x) => ({ id: x.token || DIRECT, name: x.direct ? t("{name} (direct conversation)", { name: x.name }) : x.name, direct: x.direct })))
      : api<{ url: string; name: string }[]>(`/nextcloud/calendars?kind=${kind === "task" ? "tasks" : "events"}${ncParam(conn, "&")}`).then((r) => r.map((x) => ({ id: x.url, name: x.name })));
    load.then((list) => { setTargets(list); setTarget(list[0]?.id ?? ""); }).catch((e) => { setErr(e.message); setTargets([]); });
  }, [kind, conn?.id]);
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);

  const submit = async () => {
    setBusy(true); setErr("");
    try {
      if (kind === "task") {
        const r = await api<{ list: string }>(`/messages/${message.id}/task`, { method: "POST", body: JSON.stringify({ list: target, title, note, ...(due ? { due } : {}), ...ncField(conn) }) });
        onDone(t("Task added to {list}", { list: r.list }));
      } else if (kind === "event") {
        const start = allDay ? startDay : new Date(`${startDay}T${startTime}`).toISOString();
        const end = allDay ? startDay : new Date(`${startDay}T${endTime}`).toISOString();
        const r = await api<{ calendar: string }>(`/messages/${message.id}/event`, { method: "POST", body: JSON.stringify({ calendar: target, title, note, location, allDay, start, end, ...ncField(conn) }) });
        onDone(t("Event added to {calendar}", { calendar: r.calendar }));
      } else {
        const r = await api<{ conversation: string; url?: string }>(`/messages/${message.id}/talk`, { method: "POST", body: JSON.stringify({ ...(target === DIRECT ? { email: message.fromAddr } : { token: target }), note, includeText, ...ncField(conn) }) });
        onDone(t("Shared to {conversation}", { conversation: r.conversation }), r.url); // "Open chat" opens the conversation at the shared message
      }
    } catch (e: any) { setErr(e.message); setBusy(false); }
  };
  const ok = !!target && (kind === "talk" || !!title.trim()) && (kind !== "event" || allDay || endTime > startTime);
  const label = kind === "task" ? t("Task list") : kind === "event" ? t("Calendar") : t("Conversation");

  return (
    <div className="modal-backdrop" style={{ zIndex: 130 }} onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <form className="modal md" role="dialog" aria-label={t(TITLE[kind])} onSubmit={(e) => { e.preventDefault(); if (ok && !busy) submit(); }}>
        <div className="modal-head"><b>{t(TITLE[kind])}</b><span style={{ flex: 1 }} /><IconButton icon="x" label={t("Close")} hint="Esc" onClick={onClose} /></div>
        <div className="modal-body">
          {targets === null ? <span className="hint">{t("Loading…")}</span> : targets.length === 0 && !err ? (
            <span className="hint">{kind === "talk" ? t("You are not in any conversation you can write to.") : kind === "task" ? t("You have no task lists in Nextcloud.") : t("You have no calendars in Nextcloud.")}</span>
          ) : (
            <label className="field"><span className="field-label">{label}</span>
              <select aria-label={label} value={target} onChange={(e) => setTarget(e.target.value)}>{targets.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}</select>
              {target === DIRECT && <span className="field-hint">{t("Talk starts the conversation if you have none yet.")}</span>}
            </label>
          )}
          {kind !== "talk" && <label className="field"><span className="field-label">{t("Title")}</span><input aria-label={t("Title")} value={title} onChange={(e) => setTitle(e.target.value)} autoFocus /></label>}
          {kind === "task" && <label className="field"><span className="field-label">{t("Due")} <span className="field-hint">{t("(optional)")}</span></span><input aria-label={t("Due date")} type="date" value={due} onChange={(e) => setDue(e.target.value)} /></label>}
          {kind === "event" && (
            <>
              <label className="check-row"><input type="checkbox" checked={allDay} onChange={(e) => setAllDay(e.target.checked)} /><span>{t("All day")}</span></label>
              <div className="row" style={{ alignItems: "end", flexWrap: "wrap" }}>
                <label className="field" style={{ flex: "1 1 160px" }}><span className="field-label">{t("Day")}</span><input aria-label={t("Day")} type="date" value={startDay} onChange={(e) => setStartDay(e.target.value)} /></label>
                {!allDay && <label className="field time-field"><span className="field-label">{t("From")}</span><TimePicker label={t("From")} value={startTime} onChange={setStartTime} /></label>}
                {!allDay && <label className="field time-field"><span className="field-label">{t("To")}</span><TimePicker label={t("To")} value={endTime} onChange={setEndTime} /></label>}
              </div>
              <label className="field"><span className="field-label">{t("Location")} <span className="field-hint">{t("(optional)")}</span></span><input aria-label={t("Location")} value={location} onChange={(e) => setLocation(e.target.value)} /></label>
            </>
          )}
          <label className="field"><span className="field-label">{kind === "talk" ? t("Message") : t("Notes")} <span className="field-hint">{t("(optional)")}</span></span>
            <textarea aria-label={kind === "talk" ? t("Message") : t("Notes")} rows={3} value={note} onChange={(e) => setNote(e.target.value)} autoFocus={kind === "talk"} />
          </label>
          {kind === "talk" ? (
            <label className="check-row"><input type="checkbox" checked={includeText} onChange={(e) => setIncludeText(e.target.checked)} /><span>{t("Include the opening lines")}<span className="field-hint">{t("The sender and subject are always included. Everyone in the conversation can read them.")}</span></span></label>
          ) : (
            <span className="hint">{kind === "task" ? t("The sender, date, subject and a link back to this message are added to the task.") : t("The sender, date, subject and a link back to this message are added to the event.")}</span>
          )}
          {err && <div className="note error">{err}</div>}
        </div>
        <div className="modal-foot"><span /><div className="row"><button type="button" className="btn" onClick={onClose}>{t("Cancel")}</button><button className="btn primary" disabled={!ok || busy}>{busy ? t("Working…") : kind === "talk" ? t("Share") : t("Create")}</button></div></div>
      </form>
    </div>
  );
}
