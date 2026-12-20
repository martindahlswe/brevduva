/**
 * The message list's clicks and keys that are not commands (mailActs.ts, MailView.tsx). Pure, tested in ui/test/listInput.test.ts.
 */

/** Enter on a button, a link or a field is that control's own (a Screener's Yes, Load more): it does not also open a message. */
export const onControl = (e: Pick<KeyboardEvent, "target">) =>
  !!(e.target as HTMLElement | null)?.closest?.("button, a[href], input, select, textarea, summary, [role=button], [contenteditable=true]");
/** A click on a message row, as kept for telling a double-click (where and when, in the events' own time). */
export interface RowClick { id: string; t: number; x: number; y: number }
export interface ClickLike { timeStamp: number; clientX: number; clientY: number; detail: number; metaKey: boolean; ctrlKey: boolean; shiftKey: boolean; altKey: boolean }
const DOUBLE_WAIT = 500, DOUBLE_SLOP = 6;
/**
 * Whether a click finishes a double-click on the row clicked `first` (which opens the message in a window of its own): a
 * plain click, soon after and where that one was. Asked where it lands, the row or the reader that the first click opened
 * over the list (no reading pane), since the second click then hits the reader, not the row.
 */
export const secondClick = (first: RowClick | null, e: ClickLike) =>
  !!first && e.detail >= 2 && !(e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) && e.timeStamp - first.t >= 0 && e.timeStamp - first.t < DOUBLE_WAIT
  && Math.abs(e.clientX - first.x) <= DOUBLE_SLOP && Math.abs(e.clientY - first.y) <= DOUBLE_SLOP;
