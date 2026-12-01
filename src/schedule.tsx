import type { MenuItem } from "./ui.tsx";

export const at = (d: Date, h: number, m = 0) => { const x = new Date(d); x.setHours(h, m, 0, 0); return x; };
const day = (d: Date) => d.toLocaleDateString([], { weekday: "short" });
const hm = (d: Date) => d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** "Tue 08:00", "Today 18:00", "12 Dec 08:00" */
export function whenLabel(d: Date) {
  const now = new Date(), tomorrow = new Date(+now + 86400_000);
  if (d.toDateString() === now.toDateString()) return `Today ${hm(d)}`;
  if (d.toDateString() === tomorrow.toDateString()) return `Tomorrow ${hm(d)}`;
  return `${+d - +now < 6 * 86400_000 ? day(d) : d.toLocaleDateString([], { day: "numeric", month: "short" })} ${hm(d)}`;
}

/** The usual choices for "when": later today, tomorrow morning, the weekend, next week. */
export function timePresets(): { label: string; date: Date }[] {
  const now = new Date(), out: { label: string; date: Date }[] = [];
  if (now.getHours() < 17) out.push({ label: "Later today", date: at(now, 18) });
  out.push({ label: "Tomorrow morning", date: at(new Date(+now + 86400_000), 8) });
  const dow = now.getDay();
  if (dow !== 6 && dow !== 0) out.push({ label: "This weekend", date: at(new Date(+now + (6 - dow) * 86400_000), 9) });
  out.push({ label: "Next week", date: at(new Date(+now + (((8 - dow) % 7) || 7) * 86400_000), 8) });
  return out;
}

/** Menu entries for the presets, plus "Pick date and time…". */
export function timeMenu(onPick: (d: Date) => void, onCustom: () => void): MenuItem[] {
  return [...timePresets().map((p) => ({ label: p.label, hint: whenLabel(p.date), onClick: () => onPick(p.date) })), { divider: true, label: "", onClick: () => {} }, { label: "Pick date and time…", icon: "calendar" as const, onClick: onCustom }];
}
