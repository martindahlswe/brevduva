import { useEffect, useState } from "react";
import { N_, fmtNumber, t, tn } from "./i18n.ts";
import { api } from "./api.ts";
import { getPref, onPrefChange, setPref } from "./prefs.ts";
import { splitStore } from "./splitStore.ts";

/**
 * The split inbox: an Inbox (and All inboxes) shown as tabs by the kind of mail, and the Screener, where a person who
 * writes to you for the first time waits until you let them in. The switch is kept by the app (new-mail notifications
 * and the dock's count follow it), so it is read from the server, once, and shared here. Every answer is also remembered
 * in a setting, so a change made in the Settings window reaches the main window at once (splitStore.ts).
 */
export type InboxTab = "important" | "newsletters" | "notifications" | "screener";
/** Label and hint shown with t(). */
export const INBOX_TABS: { id: InboxTab; label: string; hint: string }[] = [
  { id: "important", label: N_("Important"), hint: N_("Mail from people you know") },
  { id: "newsletters", label: N_("Newsletters"), hint: N_("Newsletters and mailing lists") },
  { id: "notifications", label: N_("Notifications"), hint: N_("Receipts, alerts and other mail sent by machines") },
  { id: "screener", label: N_("Screener"), hint: N_("People writing to you for the first time") },
];
export type Decision = "yes" | "no" | "newsletter";

export interface ScreenerCounts { important: number; newsletters: number; notifications: number; screener: number }
/** A sender waiting in the Screener, with their newest message here. */
export interface Waiting {
  address: string; name: string; subject: string; date: string; messageId: string; accountId: string; folderId: string; count: number; unread: number;
}
export interface ScreenerView { splitInbox: boolean; counts: ScreenerCounts; senders: Waiting[] }
/** `failed`: for No, the accounts whose mail from them could not be moved to Junk (left out when every move went). */
export interface Decided { address: string; decision: Decision; moved: number; undo: string[]; filter?: "added" | "none" | "pending"; failed?: string[] }

const split = splitStore({ get: () => getPref("splitInbox"), set: (on) => setPref("splitInbox", on) });
onPrefChange(() => split.stored());
/** Whether the split inbox was on when last known (in any window): the Inbox waits for the tabs then, instead of showing all mail first. */
export const splitLastKnown = () => split.lastKnown();

/** The Screener and the tabs' counts for one account's Inbox, or every Inbox (no account). */
export async function loadScreener(accountId?: string): Promise<ScreenerView> {
  const v = await api<ScreenerView>(`/screener${accountId ? `?accountId=${encodeURIComponent(accountId)}` : ""}`);
  if (v.splitInbox !== split.get()) split.tell(v.splitInbox);
  return v;
}

/** Whether the split inbox is on (false until known), a way to switch it, and whether it is known yet. */
export function useSplitInbox(): [boolean, (on: boolean) => Promise<void>, boolean] {
  const [on, setOn] = useState<boolean | null>(split.get());
  useEffect(() => {
    const off = split.subscribe(setOn);
    const now = split.get();
    if (now == null) loadScreener().catch(() => {}); else setOn(now);
    return off;
  }, []);
  const set = async (v: boolean) => { const r = await api<ScreenerView>("/screener", { method: "PATCH", body: JSON.stringify({ splitInbox: v }) }); split.tell(r.splitInbox); };
  return [on ?? false, set, on != null];
}

/** Yes, Newsletter or No for a sender. */
export const decide = (address: string, decision: Decision) => api<Decided>("/screener", { method: "POST", body: JSON.stringify({ address, decision }) });
/** Forgets the decision about a sender (they wait in the Screener again). */
export const undecide = (address: string) => api<{ address: string; removed: boolean }>(`/screener/${encodeURIComponent(address)}`, { method: "DELETE" });

/** What a decision's toast says. */
export function decidedText(d: Decided, who: string): string {
  if (d.decision === "yes") return t("{who} can reach your inbox", { who });
  if (d.decision === "newsletter") return t("Mail from {who} goes to Newsletters", { who });
  const parts = [t("Mail from {who} goes to Junk.", { who })];
  if (d.moved) parts.push(tn("{count} message moved to Junk.", "{count} messages moved to Junk.", d.moved, { count: fmtNumber(d.moved) }));
  if (d.failed?.length) parts.push(t("Some of their mail could not be moved to Junk and stays in the Inbox."));
  parts.push(d.filter === "added" ? t("A filter on your mail server files their new mail there too.") : t("Their new mail is moved there when it arrives."));
  return parts.join(" ");
}
