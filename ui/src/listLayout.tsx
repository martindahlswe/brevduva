import type { ListLayout } from "./prefs.ts";
import { N_ } from "./i18n.ts";

/** The four list layouts, in the order the Settings card and the list's View menu show them (label and hint shown with t()). */
export const LIST_LAYOUTS: { id: ListLayout; label: string; hint: string }[] = [
  { id: "comfortable", label: N_("Comfortable"), hint: N_("Sender and subject on two lines.") },
  { id: "compact", label: N_("Compact"), hint: N_("One line per message; twice as many fit.") },
  { id: "preview", label: N_("With preview"), hint: N_("Adds the first lines of each message.") },
  { id: "table", label: N_("Table"), hint: N_("Columns you can sort by; best with the reading pane below.") },
];

/** A small drawing of a list layout (the Settings card and the View menu). */
export function LayoutIcon({ layout }: { layout: ListLayout }) {
  const p = { width: 22, height: 16, viewBox: "0 0 22 16", fill: "none", stroke: "currentColor", strokeWidth: 1.6, "aria-hidden": true } as const;
  if (layout === "compact") return <svg {...p}><path d="M1 2h20M1 6h20M1 10h20M1 14h20" /></svg>;
  if (layout === "preview") return <svg {...p}><circle cx="3.5" cy="4" r="2.5" /><path d="M8 2h12M8 5h10M8 8h13M8 11h8" /></svg>;
  if (layout === "table") return <svg {...p}><rect x="1" y="1" width="20" height="14" rx="1.5" /><path d="M1 5h20M8 1v14M15 1v14" /></svg>;
  return <svg {...p}><circle cx="3.5" cy="4" r="2.5" /><path d="M8 3h12M8 6h9" /><circle cx="3.5" cy="12" r="2.5" /><path d="M8 11h12M8 14h9" /></svg>;
}
