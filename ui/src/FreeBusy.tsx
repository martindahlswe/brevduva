import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api.ts";
import { fmtHour, fmtLongDay, fmtTime } from "./format.ts";
import { t, tNode, useLang } from "./i18n.ts";

/**
 * Free/busy in the event editor: the day of the event, one row for you and one for each person invited, with their busy
 * times as their calendar servers tell them (RFC 6638 free/busy: Nextcloud and other servers that schedule) and yours from
 * your calendars here. A press on a row moves the event there; the line under it names the first time everyone is free.
 * It only informs: saving never waits for it.
 */

interface Busy { start: number; end: number; tentative: boolean }
interface Answer { me: Busy[]; people: { email: string; busy: Busy[] | null }[] }
export interface Person { email: string; name: string }

const HOUR = 3_600_000, STEP = 15 * 60_000;
const sod = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate());

export function FreeBusy({ start, end, people, calendarId, uid, onMove }: {
  start: Date; end: Date; people: Person[]; calendarId?: string; uid?: string; onMove: (start: Date) => void;
}) {
  const day = sod(start);
  const dayKey = day.getTime();
  const who = people.map((p) => p.email.toLowerCase());
  const key = `${dayKey} ${calendarId ?? ""} ${who.join(",")}`;
  const [answer, setAnswer] = useState<{ key: string; a: Answer } | null>(null);
  const [failed, setFailed] = useState(false);
  const seq = useRef(0);
  useEffect(() => {
    const n = ++seq.current;
    setFailed(false);
    // asked a moment after the last change (typing an address, stepping through days)
    const timer = setTimeout(() => {
      const from = new Date(dayKey), to = new Date(from.getFullYear(), from.getMonth(), from.getDate() + 1);
      api<Answer>("/calendar/freebusy", { method: "POST", body: JSON.stringify({ from: from.toISOString(), to: to.toISOString(), people: who, calendarId, uid }) })
        .then((a) => { if (n === seq.current) setAnswer({ key, a }); })
        .catch(() => { if (n === seq.current) setFailed(true); });
    }, 400);
    return () => clearTimeout(timer);
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  const a = answer?.key === key ? answer.a : null;

  // the hours shown: 07 to 21, more when the event is outside them
  const dayEnd = dayKey + 24 * HOUR;
  const first = Math.max(dayKey, Math.min(dayKey + 7 * HOUR, Math.floor((start.getTime() - dayKey) / HOUR) * HOUR + dayKey));
  const last = Math.min(dayEnd, Math.max(dayKey + 21 * HOUR, Math.ceil((Math.min(end.getTime(), dayEnd) - dayKey) / HOUR) * HOUR + dayKey));
  const span = last - first;
  const pct = (at: number) => `${((Math.min(Math.max(at, first), last) - first) / span) * 100}%`;
  const length = Math.max(end.getTime() - start.getTime(), STEP);

  const lang = useLang();
  const rows = useMemo(() => {
    const out: { key: string; label: string; title: string; busy: Busy[] | null }[] = [{ key: "me", label: t("You"), title: t("You"), busy: a?.me ?? null }];
    for (const p of people) {
      const found = a?.people.find((x) => x.email === p.email.toLowerCase());
      out.push({ key: p.email, label: p.name || p.email, title: p.email, busy: a ? (found ? found.busy : []) : null });
    }
    return out;
  }, [a, people, lang]);
  const known = a ? rows.filter((r) => r.busy) : [];
  const unknown = a ? rows.length - known.length : 0;
  const freeAt = (at: number) => known.every((r) => r.busy!.every((b) => b.tentative || b.end <= at || b.start >= at + length));
  const nowFree = freeAt(start.getTime());
  /** The first time from the start of the hours shown (not before now) when everyone known is free for as long as the event. */
  const firstFree = useMemo(() => {
    if (!a) return null;
    const from = Math.max(first, Math.ceil(Date.now() / STEP) * STEP);
    for (let at = from; at + length <= last; at += STEP) if (freeAt(at)) return at;
    return null;
  }, [a, first, last, length]); // eslint-disable-line react-hooks/exhaustive-deps

  const pick = (e: React.MouseEvent<HTMLDivElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    if (!r.width) return;
    const x = first + ((e.clientX - r.left) / r.width) * span;
    const at = Math.min(Math.max(first, Math.round(x / (30 * 60_000)) * 30 * 60_000), last - Math.min(length, last - first));
    onMove(new Date(at));
  };
  const hours: number[] = [];
  for (let h = first; h <= last; h += HOUR) hours.push(h);
  // a label every hour, or every 2 or 3 when the day shown is long
  const every = hours.length > 13 ? 3 : hours.length > 8 ? 2 : 1;

  return (
    <div className="fb" aria-label={t("Free and busy on {day}", { day: fmtLongDay(day) })}>
      <div className="fb-row fb-scale" aria-hidden="true">
        <span className="fb-who" />
        <div className="fb-track">{hours.map((h, i) => <span key={h} style={{ left: pct(h) }}>{h < last && i % every === 0 ? fmtHour(new Date(h).getHours()) : ""}</span>)}</div>
      </div>
      {rows.map((r) => (
        <div key={r.key} className="fb-row">
          <span className="fb-who" title={r.title}>{r.label}</span>
          <div className="fb-track" role="button" tabIndex={-1} title={t("Move the event here")} onClick={pick}>
            {hours.map((h) => <span key={h} className="fb-line" style={{ left: pct(h) }} />)}
            {r.busy?.filter((b) => b.end > first && b.start < last).map((b, i) => (
              <span key={i} className={`fb-busy${b.tentative ? " maybe" : ""}`} style={{ left: pct(b.start), width: `calc(${pct(b.end)} - ${pct(b.start)})` }}
                title={b.tentative ? t("Maybe busy {from}–{to}", { from: fmtTime(new Date(b.start)), to: fmtTime(new Date(b.end)) }) : t("Busy {from}–{to}", { from: fmtTime(new Date(b.start)), to: fmtTime(new Date(b.end)) })} />
            ))}
            {a && !r.busy && <span className="fb-none">{t("no free/busy")}</span>}
            <span className={`fb-event${known.length && !nowFree ? " clash" : ""}`} style={{ left: pct(start.getTime()), width: `calc(${pct(start.getTime() + length)} - ${pct(start.getTime())})` }} />
          </div>
        </div>
      ))}
      <div className="fb-hint hint" aria-live="polite">
        {failed ? t("Free and busy times could not be loaded.")
          : !a ? t("Looking up free and busy times…")
          : known.length <= 1 && unknown ? t("Their calendar servers don't tell when they are free.")
          : nowFree ? (unknown ? t("Everyone who shares free/busy is free then.") : t("Everyone is free then."))
          : firstFree !== null ? ((p: Record<string, React.ReactNode>) => (unknown ? tNode("Everyone who shares free/busy is free at {time}.", p) : tNode("Everyone is free at {time}.", p)))({ time: <button type="button" className="btn link inline" onClick={() => onMove(new Date(firstFree))}>{fmtTime(new Date(firstFree))}</button> })
          : t("There is no time that day when everyone is free.")}
      </div>
    </div>
  );
}
