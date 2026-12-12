import type { MenuItem } from "./ui.tsx";
import { t } from "./i18n.ts";
import { fmtShortDate, fmtTime, fmtWeekday } from "./format.ts";

export const at = (d: Date, h: number, m = 0) => { const x = new Date(d); x.setHours(h, m, 0, 0); return x; };
const day = fmtWeekday;
const hm = fmtTime;

/** "Tue 08:00", "Today 18:00", "12 Dec 08:00" */
export function whenLabel(d: Date) {
  const now = new Date(), tomorrow = new Date(+now + 86400_000);
  if (d.toDateString() === now.toDateString()) return t("Today {time}", { time: hm(d) });
  if (d.toDateString() === tomorrow.toDateString()) return t("Tomorrow {time}", { time: hm(d) });
  return `${+d - +now < 6 * 86400_000 ? day(d) : fmtShortDate(d)} ${hm(d)}`;
}

/** The usual choices for "when": later today, tomorrow morning, the weekend, next week. */
export function timePresets(): { label: string; date: Date }[] {
  const now = new Date(), out: { label: string; date: Date }[] = [];
  if (now.getHours() < 17) out.push({ label: t("Later today"), date: at(now, 18) });
  out.push({ label: t("Tomorrow morning"), date: at(new Date(+now + 86400_000), 8) });
  const dow = now.getDay();
  if (dow !== 6 && dow !== 0) out.push({ label: t("This weekend"), date: at(new Date(+now + (6 - dow) * 86400_000), 9) });
  out.push({ label: t("Next week"), date: at(new Date(+now + (((8 - dow) % 7) || 7) * 86400_000), 8) });
  return out;
}

/** Menu entries for the presets, plus "Pick date and time…". */
export function timeMenu(onPick: (d: Date) => void, onCustom: () => void): MenuItem[] {
  return [...timePresets().map((p) => ({ label: p.label, detail: whenLabel(p.date), onClick: () => onPick(p.date) })), { divider: true, label: "", onClick: () => {} }, { label: t("Pick date and time…"), icon: "calendar" as const, onClick: onCustom }];
}
