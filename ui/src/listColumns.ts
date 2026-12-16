
/**
 * The message list's columns (the Table layout) and what the other layouts show on each row. Kept as JSON in two
 * prefs (prefs.ts: `listColumns`, `listShow`); anything stored that does not make sense falls back to the defaults.
 * No React here, so test/listColumns.test.ts can check it (so N_, which only marks a text for the catalogue check, is its own).
 */
const N_ = <T extends string>(text: T): T => text;

/** Folders of your own mail (Sent, Drafts): their rows show who it went to (`To: …`) in place of the sender. */
export const SENT_SIDE: readonly string[] = ["\\Sent", "\\Drafts"];
export const showsRecipients = (specialUse: string | null | undefined): boolean => !!specialUse && SENT_SIDE.includes(specialUse);

/** A row's recipients as the list shows them: names when known, else addresses, at most `max`; the rest as "+N". "" when none. */
export function recipientsText(m: { sentTo?: { name: string; address: string }[]; sentToMore?: number }, max = 3): string {
  const all = (m.sentTo ?? []).map((r) => r.name.trim() || r.address).filter(Boolean);
  const rest = all.length - Math.min(all.length, max) + (m.sentToMore ?? 0);
  return all.slice(0, max).join(", ") + (rest > 0 ? ` +${rest}` : "");
}

/** A column the Table layout can show. (In Sent and Drafts, From is headed To and shows the recipients.) */
export type ColId = "from" | "subject" | "labels" | "attach" | "account" | "folder" | "date" | "size";
interface ColDef {
  /** The column's name (shown with t()). */ label: string;
  /** Its width in pixels, before anyone drags it; null: Subject, which takes the rest. */ width: number | null;
  /** The narrowest it can be dragged. */ min: number;
  /** A fixed-width icon column: no handle to drag. */ fixed?: boolean;
  /** Clicking its heading sorts by it. */ sort?: "from" | "subject" | "date" | "size";
}
export const COLS: Record<ColId, ColDef> = {
  attach: { label: N_("Attachment"), width: 16, min: 16, fixed: true },
  from: { label: N_("From"), width: 200, min: 90, sort: "from" },
  subject: { label: N_("Subject"), width: null, min: 0, sort: "subject" },
  labels: { label: N_("Labels"), width: 120, min: 50 },
  account: { label: N_("Account"), width: 120, min: 60 },
  folder: { label: N_("Folder"), width: 120, min: 60 },
  date: { label: N_("Date"), width: 110, min: 72, sort: "date" },
  size: { label: N_("Size"), width: 64, min: 48, sort: "size" },
};
export const COL_IDS = Object.keys(COLS) as ColId[];
/** The widest a column can be dragged. */
export const MAX_WIDTH = 600;
/** How far one arrow key press moves a handle. */
export const KEY_STEP = 16;

export interface TableCols {
  /** Every column, in the order they show (hidden ones keep their place for when they come back). */ order: ColId[];
  /** The columns not shown. Never Subject. */ hidden: ColId[];
  /** Widths dragged away from the default, in pixels. */ widths: Partial<Record<ColId, number>>;
}
export const DEFAULT_COLS: TableCols = { order: ["attach", "from", "subject", "labels", "account", "folder", "date", "size"], hidden: ["account", "folder"], widths: {} };

const isCol = (x: unknown): x is ColId => typeof x === "string" && x in COLS;
export const clampWidth = (id: ColId, w: number) => Math.round(Math.min(MAX_WIDTH, Math.max(COLS[id].min, w)));

/** The stored `listColumns` pref: a broken, empty or old value gives the defaults; unknown columns are dropped, missing ones added. */
export function parseCols(raw: string | null | undefined): TableCols {
  let v: unknown;
  try { v = raw ? JSON.parse(raw) : null; } catch { v = null; }
  if (!v || typeof v !== "object" || Array.isArray(v)) return structuredClone(DEFAULT_COLS);
  const o = v as Record<string, unknown>;
  const order = Array.isArray(o.order) ? [...new Set(o.order.filter(isCol))] : [];
  if (!order.length) return structuredClone(DEFAULT_COLS);
  // a column missing (added since it was saved): back after the one it follows by default
  DEFAULT_COLS.order.forEach((id, i) => { if (!order.includes(id)) order.splice(i ? order.indexOf(DEFAULT_COLS.order[i - 1]!) + 1 : 0, 0, id); });
  const hidden = Array.isArray(o.hidden) ? [...new Set(o.hidden.filter(isCol))].filter((id) => id !== "subject") : [...DEFAULT_COLS.hidden];
  const widths: TableCols["widths"] = {};
  if (o.widths && typeof o.widths === "object") {
    for (const [k, w] of Object.entries(o.widths as Record<string, unknown>)) {
      if (isCol(k) && COLS[k].width != null && !COLS[k].fixed && typeof w === "number" && Number.isFinite(w)) widths[k] = clampWidth(k, w);
    }
  }
  return { order, hidden, widths };
}
export const stringifyCols = (c: TableCols) => JSON.stringify(c);

/** The columns shown, in order. */
export const shownCols = (c: TableCols): ColId[] => c.order.filter((id) => !c.hidden.includes(id));
export const colWidth = (c: TableCols, id: ColId): number => c.widths[id] ?? COLS[id].width ?? 0;

/** The CSS grid-template-columns for the header and every row: the star, then the columns shown; Subject takes the rest. */
export function tableTemplate(c: TableCols): string {
  return ["16px", ...shownCols(c).map((id) => (id === "subject" ? "minmax(0, 1fr)" : `${colWidth(c, id)}px`))].join(" ");
}

export function setWidth(c: TableCols, id: ColId, w: number): TableCols {
  return { ...c, widths: { ...c.widths, [id]: clampWidth(id, w) } };
}
/** Double-click on a handle: the column's own default width again. */
export function resetWidth(c: TableCols, id: ColId): TableCols {
  const widths = { ...c.widths };
  delete widths[id];
  return { ...c, widths };
}
export function toggleCol(c: TableCols, id: ColId): TableCols {
  if (id === "subject") return c;
  return { ...c, hidden: c.hidden.includes(id) ? c.hidden.filter((x) => x !== id) : [...c.hidden, id] };
}
/** Moves a column one place earlier (-1, further left) or later (+1) in the order, hidden ones included (the Columns list shows them all). */
export function moveCol(c: TableCols, id: ColId, by: -1 | 1): TableCols {
  const at = c.order.indexOf(id);
  const other = c.order[at + by];
  if (at < 0 || !other) return c;
  return moveColTo(c, id, other, by > 0 ? "after" : "before");
}
/** Drag and drop: puts `id` just before or after `target`. */
export function moveColTo(c: TableCols, id: ColId, target: ColId, where: "before" | "after"): TableCols {
  if (id === target) return c;
  const order = c.order.filter((x) => x !== id);
  const at = order.indexOf(target);
  if (at < 0) return c;
  order.splice(where === "after" ? at + 1 : at, 0, id);
  return { ...c, order };
}

/** What a row of the other layouts shows besides sender, subject and date. */
export type ShowField = "labels" | "attach" | "size" | "account";
export type ShowLayout = "comfortable" | "compact" | "preview";
export type ListShow = Record<ShowLayout, Record<ShowField, boolean>>;
export const SHOW_FIELDS: { id: ShowField; label: string }[] = [
  { id: "labels", label: N_("Labels") },
  { id: "attach", label: N_("Attachment icon") },
  { id: "size", label: N_("Size") },
  { id: "account", label: N_("Account") },
];
const SHOW_DEFAULT: Record<ShowField, boolean> = { labels: true, attach: true, size: false, account: false };
export const DEFAULT_SHOW: ListShow = { comfortable: { ...SHOW_DEFAULT }, compact: { ...SHOW_DEFAULT }, preview: { ...SHOW_DEFAULT } };

/** The stored `listShow` pref: each layout's fields, a missing or broken one taking its default. */
export function parseShow(raw: string | null | undefined): ListShow {
  let v: unknown;
  try { v = raw ? JSON.parse(raw) : null; } catch { v = null; }
  const o = v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
  const out = structuredClone(DEFAULT_SHOW);
  for (const l of Object.keys(out) as ShowLayout[]) {
    const f = o[l];
    if (!f || typeof f !== "object") continue;
    for (const k of Object.keys(SHOW_DEFAULT) as ShowField[]) { const b = (f as Record<string, unknown>)[k]; if (typeof b === "boolean") out[l][k] = b; }
  }
  return out;
}
