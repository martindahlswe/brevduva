import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { DAYS, dayName, describe, monthName, ordinal, type Day, type Freq, type RepeatForm } from "./repeat.ts";
import { t, tNode, tn } from "./i18n.ts";

/**
 * The custom repeat dialog of the event editor: every N days, weeks, months or years; on which weekdays; which day of the
 * month; and when it ends. It shows in words what it makes, and gives back the form (the editor writes it as an RRULE).
 */
export function RepeatDialog({ start, initial, onDone, onCancel }: { start: Date; initial: RepeatForm; onDone: (f: RepeatForm) => void; onCancel: () => void }) {
  const [f, setF] = useState<RepeatForm>(initial);
  const set = (p: Partial<RepeatForm>) => setF((x) => ({ ...x, ...p }));
  // above the editor: Esc closes this, not the editor too
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onCancel(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onCancel]);
  const toggleDay = (d: Day) => set({ days: f.days.includes(d) ? f.days.filter((x) => x !== d) : [...f.days, d] });
  const month = monthName(start.getMonth());
  const ok = (f.freq !== "WEEKLY" || f.days.length > 0) && f.interval >= 1 && (f.end !== "count" || f.count >= 1) && (f.end !== "until" || /^\d{4}-\d{2}-\d{2}$/.test(f.until));
  const nthValues = [1, 2, 3, 4, -1];
  return createPortal(
    <div className="modal-backdrop dialog-layer" onMouseDown={(e) => { if (e.target === e.currentTarget) onCancel(); }}>
      <form className="modal dialog repeat-dialog" role="dialog" aria-labelledby="repeat-title"
        onSubmit={(e) => { e.preventDefault(); e.stopPropagation(); if (ok) onDone(f); }}>
        <div className="modal-body">
          <h2 className="dialog-title" id="repeat-title">{t("Custom repeat")}</h2>
          <div className="repeat-every">
            <span>{t("Every")}</span>
            <input type="number" min={1} max={1000} aria-label={t("How often")} value={f.interval} onChange={(e) => set({ interval: Math.max(1, Math.min(1000, Number(e.target.value) || 1)) })} />
            <select aria-label={t("Unit")} value={f.freq} onChange={(e) => set({ freq: e.target.value as Freq })}>
              {(["DAILY", "WEEKLY", "MONTHLY", "YEARLY"] as Freq[]).map((x) => {
                const u = { DAILY: tn("day", "days", f.interval), WEEKLY: tn("week", "weeks", f.interval), MONTHLY: tn("month", "months", f.interval), YEARLY: tn("year", "years", f.interval) }[x];
                return <option key={x} value={x}>{u}</option>;
              })}
            </select>
          </div>
          {f.freq === "WEEKLY" && (
            <div className="repeat-days" role="group" aria-label={t("On")}>
              {DAYS.map((d) => <button key={d} type="button" className={`repeat-day${f.days.includes(d) ? " on" : ""}`} aria-pressed={f.days.includes(d)} title={dayName(d)} onClick={() => toggleDay(d)}>{dayName(d).slice(0, 2)}</button>)}
            </div>
          )}
          {(f.freq === "MONTHLY" || f.freq === "YEARLY") && (
            <fieldset className="repeat-on">
              <legend className="field-label">{t("On")}</legend>
              <label className="check-row"><input type="radio" name="repeat-on" checked={f.on === "day"} onChange={() => set({ on: "day" })} />
                <span>{f.freq === "MONTHLY" ? t("Day {day}", { day: start.getDate() }) : t("{day} {month}", { day: start.getDate(), month })}</span></label>
              <label className="check-row"><input type="radio" name="repeat-on" checked={f.on === "nth"} onChange={() => set({ on: "nth" })} />
                <span className="repeat-nth">{((p: Record<string, React.ReactNode>) => (f.freq === "YEARLY" ? tNode("The {which} {day} of {month}", p) : tNode("The {which} {day}", p)))({
                  which: <select aria-label={t("Which")} value={f.nth} onChange={(e) => set({ on: "nth", nth: Number(e.target.value) })}>
                    {nthValues.map((n) => <option key={n} value={n}>{ordinal(n)}</option>)}
                  </select>,
                  day: <select aria-label={t("Day")} value={f.nthDay} onChange={(e) => set({ on: "nth", nthDay: e.target.value as Day })}>
                    {DAYS.map((d) => <option key={d} value={d}>{dayName(d)}</option>)}
                  </select>,
                  month,
                })}</span></label>
              <label className="check-row"><input type="radio" name="repeat-on" checked={f.on === "lastWeekday"} onChange={() => set({ on: "lastWeekday" })} />
                <span>{f.freq === "YEARLY" ? t("The last weekday of {month}", { month }) : t("The last weekday")}</span></label>
              <label className="check-row"><input type="radio" name="repeat-on" checked={f.on === "lastDay"} onChange={() => set({ on: "lastDay" })} />
                <span>{f.freq === "YEARLY" ? t("The last day of {month}", { month }) : t("The last day")}</span></label>
            </fieldset>
          )}
          <fieldset className="repeat-on">
            <legend className="field-label">{t("Ends")}</legend>
            <label className="check-row"><input type="radio" name="repeat-end" checked={f.end === "never"} onChange={() => set({ end: "never" })} /><span>{t("Never")}</span></label>
            <label className="check-row"><input type="radio" name="repeat-end" checked={f.end === "until"} onChange={() => set({ end: "until" })} />
              <span className="repeat-nth">{tNode("On {date}", { date: <input type="date" aria-label={t("Last day")} value={f.until} onChange={(e) => set({ end: "until", until: e.target.value })} /> })}</span></label>
            <label className="check-row"><input type="radio" name="repeat-end" checked={f.end === "count"} onChange={() => set({ end: "count" })} />
              <span className="repeat-nth">{((p: Record<string, React.ReactNode>) => (f.count === 1 ? tNode("After {count} time", p) : tNode("After {count} times", p)))({ count: <input type="number" min={1} max={10000} aria-label={t("Times")} value={f.count} onChange={(e) => set({ end: "count", count: Math.max(1, Math.min(10000, Number(e.target.value) || 1)) })} /> })}</span></label>
          </fieldset>
          <p className="hint repeat-words" aria-live="polite">{ok ? describe(f, start) : f.freq === "WEEKLY" && !f.days.length ? t("Choose at least one day.") : { DAILY: t("Repeats every day."), WEEKLY: t("Repeats every week."), MONTHLY: t("Repeats every month."), YEARLY: t("Repeats every year.") }[f.freq]}</p>
        </div>
        <div className="modal-foot dialog-foot">
          <button type="button" className="btn" onClick={onCancel}>{t("Cancel")}</button>
          <button type="submit" className="btn primary" disabled={!ok}>{t("Done")}</button>
        </div>
      </form>
    </div>,
    document.body,
  );
}
