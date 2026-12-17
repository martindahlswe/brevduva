// Dragging messages onto a folder of the sidebar (MailView's rows, FolderTree's folders).

export const MESSAGE = "text/ncmail-message";
export const BULK = "text/ncmail-bulk";

/** What a drop may move: the messages and conversations of one folder. */
export interface Dropped { messageIds: string[]; threadIds: string[]; folderId?: string }

/** The drag this window started and has not ended yet: its type and data. A page in another window (or the web
 * version's browser) can start a drag with the same types and any data, so a drop counts only when it carries exactly
 * this. */
let current: { type: string; data: string; accountId?: string | null } | null = null;

/** A drag of messages starts in this window. It ends (forgotten) when the drag does, wherever it was dropped.
 * `accountId`: the account the messages belong to (null: several accounts, from All inboxes). Mail is moved within an
 * account only, so the folders of another account take no drop. */
export function startMailDrag(type: string, data: string, accountId?: string | null) {
  current = { type, data, accountId };
  if (typeof window !== "undefined") window.addEventListener("dragend", endMailDrag, { once: true });
}

export function endMailDrag() {
  current = null;
}

/** Whether the messages being dragged may be dropped on a folder of `accountId`: not while they come from another
 * account, or from several. A drag that did not say where its messages are from is left to the mail server. */
export function mailDropAllowedIn(accountId: string): boolean {
  if (!current || current.accountId === undefined) return true;
  return current.accountId === accountId;
}

const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);

/** What a drop onto a folder moves (`get`: the drop's data of a type), or null when it isn't this window's own drag.
 * Only the messages and conversations are taken from it, never anything else a payload might hold. */
export function droppedMail(get: (type: string) => string): Dropped | null {
  const d = current;
  if (!d || get(d.type) !== d.data) return null;
  if (d.type === MESSAGE) return d.data ? { messageIds: [d.data], threadIds: [] } : null;
  if (d.type !== BULK) return null;
  let v: any;
  try { v = JSON.parse(d.data); } catch { return null; }
  const out: Dropped = { messageIds: strings(v?.messageIds), threadIds: strings(v?.threadIds) };
  if (typeof v?.folderId === "string") out.folderId = v.folderId;
  return out.messageIds.length || out.threadIds.length ? out : null;
}
