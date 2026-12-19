import { useEffect, useState } from "react";
import { N_, t } from "./i18n.ts";
import { api } from "./api.ts";
import { at, whenLabel } from "./schedule.tsx";
import type { MenuItem } from "./ui.tsx";

/** A sent message waiting for a reply ("Remind me if no reply"). `messageId`: its copy here, once Sent is synced. */
export interface FollowUp { id: string; accountId: string; messageId: string | null; subject: string; to: string[]; sentAt: string; due: string }

/**
 * The composer's choice: a number of days after the message goes ("1d", "3d", "7d"), counted from when it is sent (so
 * with send later too), or a set time (ISO).
 */
export type FollowUpChoice = string;

const DAYS: Record<string, number> = { "1d": 1, "3d": 3, "7d": 7 };
/** Shown with t(). */
export const FOLLOW_UP_LABELS: Record<string, string> = { "1d": N_("Tomorrow"), "3d": N_("In 3 days"), "7d": N_("Next week") };
/** The composer's note for each choice, written out whole (a menu label put into a sentence reads wrong). Shown with t(). */
export const FOLLOW_UP_NOTES: Record<string, string> = {
  "1d": N_("If nobody replies within a day of sending, the message comes back to your Inbox."),
  "3d": N_("If nobody replies within 3 days of sending, the message comes back to your Inbox."),
  "7d": N_("If nobody replies within a week of sending, the message comes back to your Inbox."),
};

/** When a choice is due for a message that goes at `sendAt` (now when not given): days later at 08:00, or the set time. */
export function followUpDue(choice: FollowUpChoice, sendAt = new Date()): Date {
  const days = DAYS[choice];
  return days ? at(new Date(+sendAt + days * 86400_000), 8) : new Date(choice);
}

/** The reminders, shared by the sidebar, the lists and the reader; loaded again when the server says the outbox changed. */
let list: FollowUp[] = [];
const subs = new Set<(l: FollowUp[]) => void>();
export async function refreshFollowUps(): Promise<FollowUp[]> {
  list = await api<FollowUp[]>("/follow-ups").catch(() => list);
  subs.forEach((f) => f(list));
  return list;
}
export function useFollowUps(): FollowUp[] {
  const [l, setL] = useState(list);
  useEffect(() => { subs.add(setL); setL(list); return () => { subs.delete(setL); }; }, []);
  return l;
}
/** The reminder of a message (by its id here), if it has one. */
export const followUpOf = (messageId: string, l: FollowUp[] = list) => l.find((f) => f.messageId === messageId);

/** "Remind me if no reply" for a message already sent. */
export async function remindMe(messageId: string, due: Date): Promise<FollowUp> {
  const f = await api<FollowUp>("/follow-ups", { method: "POST", body: JSON.stringify({ messageId, due: due.toISOString() }) });
  await refreshFollowUps();
  return f;
}
export async function cancelReminder(id: string): Promise<void> {
  await api(`/follow-ups/${id}`, { method: "DELETE" });
  await refreshFollowUps();
}

/** Menu entries: Tomorrow, In 3 days, Next week, then "Pick a date…". */
export function followUpMenu(onPick: (d: Date) => void, onCustom: () => void): MenuItem[] {
  return [
    ...Object.keys(DAYS).map((k) => { const d = followUpDue(k); return { label: t(FOLLOW_UP_LABELS[k]!), detail: whenLabel(d), onClick: () => onPick(d) }; }),
    { divider: true, label: "" },
    { label: t("Pick a date…"), icon: "calendar" as const, onClick: onCustom },
  ];
}
