import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { DAYS, DAY_NAMES, MONTH_NAMES, describe, ordinal, type Day, type Freq, type RepeatForm } from "./repeat.ts";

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
  const unit = { DAILY: "day", WEEKLY: "week", MONTHLY: "month", YEARLY: "year" }[f.freq];
  const toggleDay = (d: Day) => set({ days: f.days.includes(d) ? f.days.filter((x) => x !== d) : [...f.days, d] });
  const month = MONTH_NAMES[start.getMonth()]!;
  const ok = (f.freq !== "WEEKLY" || f.days.length > 0) && f.interval >= 1 && (f.end !== "count" || f.count >= 1) && (f.end !== "until" || /^\d{4}-\d{2}-\d{2}$/.test(f.until));
  const nthValues = [1, 2, 3, 4, -1];
  return createPortal(
    <div className="modal-backdrop dialog-layer" onMouseDown={(e) => { if (e.target === e.currentTarget) onCancel(); }}>
      <form className="modal dialog repeat-dialog" role="dialog" aria-labelledby="repeat-title"
        onSubmit={(e) => { e.preventDefault(); e.stopPropagation(); if (ok) onDone(f); }}>
        <div className="modal-body">
          <h2 className="dialog-title" id="repeat-title">Custom repeat</h2>
          <div className="repeat-every">
            <span>Every</span>
            <input type="number" min={1} max={1000} aria-label="How often" value={f.interval} onChange={(e) => set({ interval: Math.max(1, Math.min(1000, Number(e.target.value) || 1)) })} />
            <select aria-label="Unit" value={f.freq} onChange={(e) => set({ freq: e.target.value as Freq })}>
              {(["DAILY", "WEEKLY", "MONTHLY", "YEARLY"] as Freq[]).map((x) => {
                const u = { DAILY: "day", WEEKLY: "week", MONTHLY: "month", YEARLY: "year" }[x];
                return <option key={x} value={x}>{f.interval === 1 ? u : `${u}s`}</option>;
              })}
            </select>
          </div>
          {f.freq === "WEEKLY" && (
            <div className="repeat-days" role="group" aria-label="On">
              {DAYS.map((d) => <button key={d} type="button" className={`repeat-day${f.days.includes(d) ? " on" : ""}`} aria-pressed={f.days.includes(d)} title={DAY_NAMES[d]} onClick={() => toggleDay(d)}>{DAY_NAMES[d].slice(0, 2)}</button>)}
            </div>
          )}
          {(f.freq === "MONTHLY" || f.freq === "YEARLY") && (
            <fieldset className="repeat-on">
              <legend className="field-label">On</legend>
              <label className="check-row"><input type="radio" name="repeat-on" checked={f.on === "day"} onChange={() => set({ on: "day" })} />
                <span>{f.freq === "MONTHLY" ? `Day ${start.getDate()}` : `${start.getDate()} ${month}`}</span></label>
              <label className="check-row"><input type="radio" name="repeat-on" checked={f.on === "nth"} onChange={() => set({ on: "nth" })} />
                <span className="repeat-nth">The
                  <select aria-label="Which" value={f.nth} onChange={(e) => set({ on: "nth", nth: Number(e.target.value) })}>
                    {nthValues.map((n) => <option key={n} value={n}>{ordinal(n)}</option>)}
                  </select>
                  <select aria-label="Day" value={f.nthDay} onChange={(e) => set({ on: "nth", nthDay: e.target.value as Day })}>
                    {DAYS.map((d) => <option key={d} value={d}>{DAY_NAMES[d]}</option>)}
                  </select>
                  {f.freq === "YEARLY" ? ` of ${month}` : ""}</span></label>
              <label className="check-row"><input type="radio" name="repeat-on" checked={f.on === "lastWeekday"} onChange={() => set({ on: "lastWeekday" })} />
                <span>The last weekday{f.freq === "YEARLY" ? ` of ${month}` : ""}</span></label>
              <label className="check-row"><input type="radio" name="repeat-on" checked={f.on === "lastDay"} onChange={() => set({ on: "lastDay" })} />
                <span>The last day{f.freq === "YEARLY" ? ` of ${month}` : ""}</span></label>
            </fieldset>
          )}
          <fieldset className="repeat-on">
            <legend className="field-label">Ends</legend>
            <label className="check-row"><input type="radio" name="repeat-end" checked={f.end === "never"} onChange={() => set({ end: "never" })} /><span>Never</span></label>
            <label className="check-row"><input type="radio" name="repeat-end" checked={f.end === "until"} onChange={() => set({ end: "until" })} />
              <span className="repeat-nth">On <input type="date" aria-label="Last day" value={f.until} onChange={(e) => set({ end: "until", until: e.target.value })} /></span></label>
            <label className="check-row"><input type="radio" name="repeat-end" checked={f.end === "count"} onChange={() => set({ end: "count" })} />
              <span className="repeat-nth">After <input type="number" min={1} max={10000} aria-label="Times" value={f.count} onChange={(e) => set({ end: "count", count: Math.max(1, Math.min(10000, Number(e.target.value) || 1)) })} /> {f.count === 1 ? "time" : "times"}</span></label>
          </fieldset>
          <p className="hint repeat-words" aria-live="polite">{ok ? describe(f, start) : f.freq === "WEEKLY" && !f.days.length ? "Choose at least one day." : `Repeats every ${unit}.`}</p>
        </div>
        <div className="modal-foot dialog-foot">
          <button type="button" className="btn" onClick={onCancel}>Cancel</button>
          <button type="submit" className="btn primary" disabled={!ok}>Done</button>
        </div>
      </form>
    </div>,
    document.body,
  );
}
