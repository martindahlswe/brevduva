import { usePref } from "./prefs.ts";
import { dayPeriods, uses12h } from "./format.ts";
import { from12, hourOptions, minuteOptions, pad2, parseHM, to12, toHM } from "./clockTime.ts";
import { t } from "./i18n.ts";

/**
 * A time of day ("HH:MM") picked as hour, minute and, on a 12-hour clock, AM or PM. It follows the app's time
 * format (Settings > Dates and times), where `<input type="time">` follows the system's and showed AM/PM on a
 * 24-hour setting. The value is "HH:MM" on a 24-hour clock either way.
 */
export function TimePicker({ value, onChange, label }: { value: string; onChange: (v: string) => void; label: string }) {
  usePref("dateStyle"); // drawn again when the time format changes
  usePref("lang");
  const h12 = uses12h();
  const { h, m } = parseHM(value) ?? { h: 0, m: 0 };
  const { h12: hour12, pm } = to12(h);
  const [am, pmWord] = h12 ? dayPeriods() : ["", ""];
  return (
    <span className="time-picker" role="group" aria-label={label}>
      <select aria-label={t("Hour")} value={h12 ? hour12 : h}
        onChange={(e) => { const n = Number(e.target.value); onChange(toHM(h12 ? from12(n, pm) : n, m)); }}>
        {hourOptions(h12).map((n) => <option key={n} value={n}>{h12 ? n : pad2(n)}</option>)}
      </select>
      <span className="time-picker-sep" aria-hidden>:</span>
      <select aria-label={t("Minute")} value={m} onChange={(e) => onChange(toHM(h, Number(e.target.value)))}>
        {minuteOptions(m).map((n) => <option key={n} value={n}>{pad2(n)}</option>)}
      </select>
      {h12 && (
        <select aria-label={t("AM or PM")} value={pm ? "pm" : "am"} onChange={(e) => onChange(toHM(from12(hour12, e.target.value === "pm"), m))}>
          <option value="am">{am}</option>
          <option value="pm">{pmWord}</option>
        </select>
      )}
    </span>
  );
}
