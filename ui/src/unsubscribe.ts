import { api, type MessageFull } from "./api.ts";
import type { ConfirmInput, ToastInput } from "./ui.tsx";

/**
 * Leaving a mailing list, as the message offers it (List-Unsubscribe): the service is asked for you (one-click), a
 * message is mailed to the list, or the list's own page opens. Asks first. Used under an open message and on a
 * Newsletters row. True when it was done (or the page opened).
 */
export async function unsubscribeFrom(
  m: Pick<MessageFull, "id" | "fromName" | "fromAddr" | "unsubscribe">,
  dialog: { confirm: (o: ConfirmInput) => Promise<boolean> }, toast: (t: ToastInput) => unknown,
): Promise<boolean> {
  const u = m.unsubscribe;
  const who = m.fromName || m.fromAddr;
  if (!u) { toast({ kind: "error", message: `The mail from ${who} offers no way to unsubscribe.` }); return false; }
  const question = u.method === "one-click" ? `${u.target} will be asked to stop sending to you.`
    : u.method === "mail" ? `A message asking to be removed is sent from your address to ${u.target}.`
    : `The list's own page opens in a new tab (${new URL(u.target).hostname}), where you confirm it.`;
  if (!(await dialog.confirm({ title: `Unsubscribe from ${who}?`, message: question, confirmLabel: "Unsubscribe" }))) return false;
  if (u.method === "link") { window.open(u.target, "_blank", "noopener,noreferrer"); return true; }
  try {
    await api(`/messages/${m.id}/unsubscribe`, { method: "POST" });
    toast({ kind: "success", message: `Unsubscribed from ${who}. It can take a few days before the mail stops.` });
    return true;
  } catch (e: any) { toast({ kind: "error", message: e.message }); return false; }
}

/** The same for a list row, which does not carry the message's unsubscribe details: they are read first. */
export async function unsubscribeRow(id: string, dialog: { confirm: (o: ConfirmInput) => Promise<boolean> }, toast: (t: ToastInput) => unknown): Promise<boolean> {
  try { return await unsubscribeFrom(await api<MessageFull>(`/messages/${id}`), dialog, toast); }
  catch (e: any) { toast({ kind: "error", message: e.message }); return false; }
}
