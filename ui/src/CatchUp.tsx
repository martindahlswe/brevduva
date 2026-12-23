import { useEffect, useRef, useState } from "react";
import { Icon } from "./icons.tsx";
import { IconButton } from "./ui.tsx";
import { N_, serverText, t } from "./i18n.ts";
import { jobWords, runJob, type Job, type Running } from "./smart.ts";

/**
 * Catch up (smart features): the Inbox's newest unread messages, a line each, under "Needs a reply", "Dates", "FYI" and
 * "Also new". The service sorts bulk mail (lists, no-reply senders) and mail that may be forged into FYI from the
 * headers, without the model; the model writes the lines and says which messages ask you something (core smart).
 */
export type CatchGroup = "reply" | "dates" | "fyi" | "more";
export interface CatchItem { id: string; from: string; subject: string; group: CatchGroup; line: string; suspect: boolean }
export interface CatchUpResult { items: CatchItem[]; language: string; cut: boolean; seconds: number }

/** The most messages Catch up reads (the newest; core smart MAX_CATCH_UP). */
export const MAX_CATCH_UP = 12;
/** Fewer unread than this: nothing to catch up on, no strip. */
export const MIN_CATCH_UP = 3;

/** The groups, in the order shown. */
const GROUPS: { id: CatchGroup; title: string }[] = [
  { id: "reply", title: N_("Needs a reply") }, { id: "dates", title: N_("Dates") }, { id: "more", title: N_("Also new") }, { id: "fyi", title: N_("FYI") },
];

/** The strip at the top of the Inbox: how many are unread, and the way into Catch up. */
export function CatchUpStrip({ unread, open, onOpen }: { unread: number; open: boolean; onOpen: () => void }) {
  return (
    <div className="catch-strip">
      <Icon name="list" size={14} />
      <span><b>{t("Catch up")}</b> <span className="hint">· {t("{count} unread", { count: unread })}</span></span>
      {open ? <span className="hint catch-on">{t("Showing")}</span> : <button className="btn sm link" onClick={onOpen}>{t("Show")}</button>}
    </div>
  );
}

/** Catch up, in the reading pane. `ids`: the unread messages, newest first. */
export function CatchUp({ ids, onOpen, onMarkRead, onClose }: { ids: string[]; onOpen: (id: string) => void; onMarkRead: (ids: string[]) => void; onClose: () => void }) {
  const [job, setJob] = useState<Job<CatchUpResult> | null>(null);
  const [result, setResult] = useState<CatchUpResult | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const running = useRef<Running<CatchUpResult> | null>(null);
  const read = ids.slice(0, MAX_CATCH_UP);
  const key = read.join(",");

  const ask = (refresh = false) => {
    running.current?.cancel();
    setErr(""); setBusy(true); setJob(null);
    const r = runJob<CatchUpResult>({ kind: "catchup", messageIds: read, refresh }, setJob);
    running.current = r;
    r.done.then((j) => {
      if (running.current !== r) return;
      if (j.status === "done" && j.result) setResult(j.result);
      else if (j.status === "failed") setErr(j.error ? serverText(j.error) : t("The model could not answer."));
    }).catch((e) => { if (running.current === r) setErr(e.message); })
      .finally(() => { if (running.current === r) { running.current = null; setBusy(false); } });
  };
  useEffect(() => { setResult(null); ask(); return () => { running.current?.cancel(); running.current = null; }; }, [key]); // eslint-disable-line react-hooks/exhaustive-deps

  const items = result?.items ?? [];
  const fyi = items.filter((x) => x.group === "fyi");
  return (
    <section className="catch-up" aria-label={t("Catch up")}>
      <div className="catch-head">
        <b>{t("Catch up")}</b>
        <span className="hint">· {ids.length > read.length ? t("the newest {count} of {total} unread", { count: read.length, total: ids.length }) : t("{count} unread", { count: ids.length })}</span>
        <span className="spacer" />
        {result && !busy && <button className="btn sm ghost" onClick={() => ask(true)}>{t("Again")}</button>}
        <IconButton icon="x" label={t("Close")} onClick={onClose} />
      </div>
      {busy && (
        <div className="smart-busy" role="status">
          <span className="hint sm">{jobWords(job, t("Reading the new mail"))}</span>
          <button className="btn sm link" onClick={() => { running.current?.cancel(); running.current = null; setBusy(false); }}>{t("Stop")}</button>
        </div>
      )}
      {err && <div className="note error" role="alert">{err}</div>}
      {result && GROUPS.map((g) => {
        const list = items.filter((x) => x.group === g.id);
        if (!list.length) return null;
        return (
          <div key={g.id} className="catch-group" role="group" aria-label={t(g.title)}>
            <h4>{t(g.title)}</h4>
            <ul className={g.id === "fyi" ? "quiet" : undefined}>
              {list.map((x) => (
                <li key={x.id}>
                  <button className="catch-row" onClick={() => onOpen(x.id)} title={x.subject}>
                    <span className="who"><bdi>{x.from}</bdi></span>
                    <span className="line">{x.line}{x.suspect && <span className="hint"> · {t("may be forged")}</span>}</span>
                  </button>
                </li>
              ))}
            </ul>
            {g.id === "fyi" && <button className="btn sm" onClick={() => onMarkRead(fyi.map((x) => x.id))}>{t("Mark {count} as read", { count: fyi.length })}</button>}
          </div>
        );
      })}
      {result && !items.length && <p className="hint">{t("Nothing new to catch up on.")}</p>}
      {result && (
        <div className="smart-made hint sm">
          <Icon name="lock" size={12} /> {result.cut ? t("Made on this computer (cut short: the model reached its limit). It can be wrong.") : t("Made on this computer. It can be wrong.")}{" "}
          {t("FYI comes from the mail's headers (lists, no-reply senders).")}
        </div>
      )}
    </section>
  );
}
