// A person's Nextcloud status (1.6): a dot on their picture, and the line under their name on a contact card. Only the
// statuses that say something are shown (online, away, do not disturb, busy): offline and unknown look the same as
// someone with no Nextcloud account, so no dot says nothing wrong.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { intlLocale, t } from "./i18n.ts";
import type { NcConn } from "./nc.ts";
import { usePerson, type NcPerson } from "./people.ts";

type Status = NonNullable<NcPerson["status"]>;
const SHOWN = new Set(["online", "away", "dnd", "busy"]);

export function statusLabel(s: Status["status"]): string {
  return s === "online" ? t("Online") : s === "away" ? t("Away") : s === "dnd" ? t("Do not disturb") : s === "busy" ? t("Busy") : t("Offline");
}

/** "until 14:00", or with the day when it is not today. */
function until(clearAt: number, now = new Date()): string {
  const d = new Date(clearAt * 1000);
  const time = d.toLocaleTimeString(intlLocale(), { hour: "2-digit", minute: "2-digit" });
  if (d.toDateString() === now.toDateString()) return t("until {time}", { time });
  return t("until {time}", { time: `${d.toLocaleDateString(intlLocale(), { weekday: "short", day: "numeric", month: "short" })} ${time}` });
}

/** What the status says in words: their own message (with its emoji and end) or else the status's name. */
export function statusWords(s: Status): string {
  const said = [s.icon, s.message].filter(Boolean).join(" ") || statusLabel(s.status);
  return s.clearAt && s.clearAt * 1000 > Date.now() ? `${said} · ${until(s.clearAt)}` : said;
}

export const showsStatus = (s: Status | undefined): s is Status => !!s && SHOWN.has(s.status);

/** The dot alone, on a wrapper that is `position: relative`. */
export function StatusDot({ status }: { status: Status | undefined }) {
  if (!showsStatus(status)) return null;
  return <span className={`status-dot st-${status.status}`} role="img" aria-label={statusWords(status)} title={statusWords(status)} />;
}

/** Whether the element has been on screen (asked only then: a long contact list asks for the rows one sees). */
function useSeen<T extends Element>(): [React.RefObject<T | null>, boolean] {
  const ref = useRef<T>(null);
  const [seen, setSeen] = useState(typeof IntersectionObserver === "undefined");
  useEffect(() => {
    if (seen || !ref.current) return;
    const o = new IntersectionObserver((es) => { if (es.some((e) => e.isIntersecting)) { setSeen(true); o.disconnect(); } });
    o.observe(ref.current);
    return () => o.disconnect();
  }, [seen]);
  return [ref, seen];
}

/** A picture (`children`) with the status dot of the person at `email` on `conn` (null: the main Nextcloud). */
export function WithStatus({ email, conn, children, className = "" }: { email: string | null | undefined; conn: NcConn | null; children: ReactNode; className?: string }) {
  const [ref, seen] = useSeen<HTMLSpanElement>();
  const p = usePerson(email, conn, { status: true, when: seen });
  return <span ref={ref} className={`av-wrap ${className}`}>{children}<StatusDot status={p?.status} /></span>;
}
