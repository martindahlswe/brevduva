import { isolated } from "./bidi.ts";
import { useEffect, useRef, useState } from "react";
import "./smart.css";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { serverText, t, tn } from "./i18n.ts";
import { jobWords, runJob, useSmartFeature, type Job, type Running } from "./smart.ts";
import { parseDay, type CalEvent } from "./calendarDates.ts";
import { fmtShortDate } from "./format.ts";

/**
 * "Before this meeting" (smart features) in an event's details: a few lines from your recent mail with the meeting's
 * people about it, and the messages they come from. The app chooses the mail by plain rules (core smart/prep.rs: the
 * people, words of the meeting's name, the last 90 days); the model only writes the lines, and a line the mail says
 * nothing of is left out. Made when you press Prepare (an answer made before shows at once). Files in your Nextcloud
 * named like the meeting are listed under it too (found by Nextcloud's own search, core cloud/meeting_files.rs).
 */
export interface PrepFile { name: string; path: string; url: string; where: string }
export interface PrepSource { id: string; from: string; subject: string; date: string }
export interface PrepResult { lines: string[]; sources: PrepSource[]; language: string; cut: boolean; seconds: number }

/** The people the mail is looked for with: the organizer and those invited. */
export function prepPeople(e: CalEvent): string[] {
  return [...new Set([e.organizer, ...e.attendees.map((a) => a.email)].filter(Boolean).map((x) => x.toLowerCase()))];
}

/** Whether a brief is offered: not for a cancelled event, nor one that is over. */
export function prepFits(e: CalEvent, now = new Date()): boolean {
  return e.status !== "CANCELLED" && new Date(e.end).getTime() > now.getTime() && !!e.title.trim();
}

/** "Erik Holm · 17 Dec": who sent a source, and the day. */
export function sourceLine(s: PrepSource): string {
  const who = s.from.replace(/\s*<[^>]*>\s*$/, "").trim() || s.from;
  const day = /^\d{4}-\d{2}-\d{2}/.test(s.date) ? fmtShortDate(parseDay(s.date.slice(0, 10))) : "";
  return [isolated(who), day].filter(Boolean).join(" · ");
}

export function MeetingPrep({ event: e, onOpenMessage }: { event: CalEvent; onOpenMessage?: (id: string) => void }) {
  const ready = useSmartFeature("smartMeetingPrep");
  const [job, setJob] = useState<Job<PrepResult> | null>(null);
  const [result, setResult] = useState<PrepResult | null>(null);
  const [files, setFiles] = useState<PrepFile[]>([]);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const running = useRef<Running<PrepResult> | null>(null);
  const body = { kind: "prep" as const, title: e.title, people: prepPeople(e) };
  const key = JSON.stringify(body);
  const fits = ready && prepFits(e);

  // a brief made before for this meeting and this mail shows at once
  useEffect(() => {
    setResult(null); setErr(""); setBusy(false); setJob(null);
    running.current?.cancel(); running.current = null;
    if (!fits) return;
    let live = true;
    api<{ job: Job<PrepResult> | null }>("/smart/jobs", { method: "POST", body: JSON.stringify({ ...body, cachedOnly: true }) })
      .then(({ job: j }) => { if (live && j?.status === "done" && j.result) setResult(j.result); })
      .catch(() => {});
    return () => { live = false; running.current?.cancel(); running.current = null; };
  }, [key, fits]); // eslint-disable-line react-hooks/exhaustive-deps
  // the meeting's files in Nextcloud, once there is a brief (a search, not the model)
  const made = !!result;
  useEffect(() => {
    setFiles([]);
    if (!fits || !made) return;
    let live = true;
    api<{ files: PrepFile[] }>(`/nextcloud/meeting-files?title=${encodeURIComponent(e.title)}`)
      .then((r) => { if (live) setFiles(r.files.filter((f) => /^https?:\/\//i.test(f.url))); })
      .catch(() => {});
    return () => { live = false; };
  }, [e.title, fits, made]);

  if (!fits) return null;
  const ask = (refresh = false) => {
    running.current?.cancel();
    setErr(""); setBusy(true); setJob(null);
    const r = runJob<PrepResult>({ ...body, refresh }, setJob);
    running.current = r;
    r.done.then((j) => {
      if (running.current !== r) return;
      if (j.status === "done" && j.result) setResult(j.result);
      else if (j.status === "failed") setErr(j.error ? serverText(j.error) : t("The model could not answer."));
    }).catch((x) => { if (running.current === r) setErr(x.message); })
      .finally(() => { if (running.current === r) { running.current = null; setBusy(false); } });
  };
  const stop = () => { running.current?.cancel(); running.current = null; setBusy(false); };

  return (
    <section className="cal-sec meeting-prep" aria-label={t("Before this meeting")}>
      <div className="cal-sec-head prep-head">
        <Icon name="list" size={13} /> {t("Before this meeting")}
        <span className="spacer" />
        {result && !busy && result.sources.length > 0 && <button className="btn sm ghost" onClick={() => ask(true)}>{t("Again")}</button>}
      </div>
      {!result && !busy && (
        <div className="prep-offer">
          <button className="btn sm" onClick={() => ask()}>{t("Prepare")}</button>
          <span className="hint sm">{t("Reads your recent mail with these people, on this computer.")}</span>
        </div>
      )}
      {busy && (
        <div className="smart-busy" role="status">
          <span className="hint sm">{jobWords(job, t("Reading your mail about it"))}</span>
          <button className="btn sm link" onClick={stop}>{t("Stop")}</button>
        </div>
      )}
      {err && <div className="note error" role="alert">{err}</div>}
      {result && !result.sources.length && <p className="hint sm">{t("No recent mail about this meeting.")}</p>}
      {result && files.length > 0 && (
        <div className="prep-sources" role="group" aria-label={t("Files in Nextcloud")}>
          <div className="field-label">{t("Files in Nextcloud")}</div>
          {files.map((f) => (
            <a key={f.url} className="prep-source" href={f.url} target="_blank" rel="noopener noreferrer" title={f.path || f.name}>
              <Icon name="file" size={13} />
              <span className="subj">{f.name}</span>
              {f.where && <span className="hint sm">· {f.where}</span>}
            </a>
          ))}
        </div>
      )}
      {result && result.sources.length > 0 && (
        <>
          {result.lines.length > 0
            ? <ul className="prep-lines">{result.lines.map((l, i) => <li key={i}>{l}</li>)}</ul>
            : <p className="hint sm">{t("Nothing in the mail to point out.")}</p>}
          <div className="prep-sources" role="group" aria-label={t("Sources")}>
            <div className="field-label">{t("Sources")}</div>
            {result.sources.map((s) => (
              <button key={s.id} className="prep-source" disabled={!onOpenMessage} onClick={() => onOpenMessage?.(s.id)} title={t("Open the message")}>
                <Icon name="mail" size={13} />
                <span className="subj">{s.subject || t("(no subject)")}</span>
                <span className="hint sm">· {sourceLine(s)}</span>
              </button>
            ))}
          </div>
          <div className="smart-made hint sm">
            <Icon name="lock" size={12} /> {tn("From {count} message, read on this computer.", "From {count} messages, read on this computer.", result.sources.length)}{" "}
            {result.cut ? t("Cut short: the model reached its limit.") : ""} {t("It can be wrong.")}
          </div>
        </>
      )}
    </section>
  );
}
