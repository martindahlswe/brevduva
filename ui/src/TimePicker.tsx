import { usePref } from "./prefs.ts";
import { dayPeriods, uses12h } from "./format.ts";
import { from12, hourOptions, minuteOptions, pad2, parseHM, to12, toHM, withHour } from "./clockTime.ts";
import { t } from "./i18n.ts";

/**
 * A time of day ("HH:MM") picked as hour, minute and, on a 12-hour clock, AM or PM. It follows the app's time
 * format (Settings > Dates and times), where `<input type="time">` follows the system's and showed AM/PM on a
 * 24-hour setting. The value is "HH:MM" on a 24-hour clock either way. With `optional`, the hour can be "–" and the
 * value "" (no time; a task due on a day).
 */
export function TimePicker({ value, onChange, label, disabled, optional }: {
  value: string; onChange: (v: string) => void; label: string; disabled?: boolean; optional?: boolean;
}) {
  usePref("dateStyle"); // drawn again when the time format changes
  usePref("lang");
  const h12 = uses12h();
  const parsed = parseHM(value);
  const none = optional && !parsed;
  const { h, m } = parsed ?? { h: 0, m: 0 };
  const { h12: hour12, pm } = to12(h);
  const [am, pmWord] = h12 ? dayPeriods() : ["", ""];
  return (
    <span className="time-picker" role="group" aria-label={label}>
      <select aria-label={t("Hour")} value={none ? "" : h12 ? hour12 : h} disabled={disabled}
        onChange={(e) => {
          if (e.target.value === "") return onChange("");
          onChange(withHour(parsed ? value : "", Number(e.target.value), h12));
        }}>
        {optional && <option value="">–</option>}
        {hourOptions(h12).map((n) => <option key={n} value={n}>{h12 ? n : pad2(n)}</option>)}
      </select>
      <span className="time-picker-sep" aria-hidden>:</span>
      <select aria-label={t("Minute")} value={none ? "" : m} disabled={disabled || none} onChange={(e) => onChange(toHM(h, Number(e.target.value)))}>
        {none && <option value="">–</option>}
        {minuteOptions(m).map((n) => <option key={n} value={n}>{pad2(n)}</option>)}
      </select>
      {h12 && (
        <select aria-label={t("AM or PM")} value={pm ? "pm" : "am"} disabled={disabled || none} onChange={(e) => onChange(toHM(from12(hour12, e.target.value === "pm"), m))}>
          <option value="am">{am}</option>
          <option value="pm">{pmWord}</option>
        </select>
      )}
    </span>
  );
}
