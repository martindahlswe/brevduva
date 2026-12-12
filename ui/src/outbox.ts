import { fmtTime } from "./format.ts";
import { t } from "./i18n.ts";
import { whenLabel } from "./schedule.tsx";

/** A message in the outbox (`GET /api/outbox`): waiting for its send time, waiting to be tried again, or not sent. */
export interface ScheduledItem {
  id: string; subject: string; to: string[]; sendAt: string;
  status?: string; error?: string | null; scheduled?: boolean;
  /** "later": tried again at sendAt; "offline": when the connection is back. */
  retry?: "later" | "offline" | null;
}

/** What the outbox list shows: scheduled messages, ones that will be tried again, ones that were not sent. */
export const inOutbox = (o: ScheduledItem) => (o.status === "pending" && (!!o.scheduled || !!o.retry)) || o.status === "failed";

/** "Will try again at 14:05" / "Waiting for the connection", for a message whose sending failed before. */
export function retryLabel(o: ScheduledItem) {
  if (o.retry === "offline") return t("Waiting for the connection");
  const at = new Date(o.sendAt);
  return at.toDateString() === new Date().toDateString() ? t("Will try again at {time}", { time: fmtTime(at) }) : t("Will try again {when}", { when: whenLabel(at) });
}
