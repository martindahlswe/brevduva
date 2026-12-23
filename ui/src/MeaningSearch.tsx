import { isolated } from "./bidi.ts";
import { useEffect, useState } from "react";
import "./smart.css";
import { api, type MessageItem } from "./api.ts";
import { Icon } from "./icons.tsx";
import { useRun } from "./settingsKit.tsx";
import { fmtNumber, serverText, t, tn } from "./i18n.ts";
import { fmtGB, loadSmart, setSmartStatus, useSmart, type SmartStatus } from "./smart.ts";
import { fmtMediumDate } from "./format.ts";

/**
 * Search by meaning (smart features; core smart/meaning.rs): a small embedding model on this computer reads each
 * message once into numbers, so a search also finds mail about what was asked for without the same words. Settings
 * has its card (on or off, the model's download, how much is read); a search shows the closest messages under the
 * word search's results.
 */
export interface MeaningStatus { enabled: boolean; model: string; downloaded: boolean; indexed: number; total: number; running: boolean; onBattery?: boolean }
export type MeaningHit = MessageItem & { folderId: string; folderName: string; score: number };
export interface MeaningAnswer { available: boolean; items: MeaningHit[] }

/** "1,234 of 5,678 messages read" and how far, in percent (whole). */
export function readSoFar(m: MeaningStatus): { pct: number; text: string } {
  const pct = m.total ? Math.min(100, Math.floor((100 * m.indexed) / m.total)) : 100;
  return { pct, text: t("{read} of {total} messages read", { read: fmtNumber(m.indexed), total: fmtNumber(m.total) }) };
}

/** Settings › Smart features › Search by meaning. */
export function MeaningSettings() {
  const s = useSmart();
  const { run, busy, note } = useRun();
  const [m, setM] = useState<MeaningStatus | null>(null);
  const load = () => api<MeaningStatus>("/smart/meaning").then(setM).catch(() => {});
  useEffect(() => { load(); }, [s?.enabled]);
  // while it reads the mail: how far, every few seconds
  const reading = !!m?.enabled && m.downloaded && m.indexed < m.total;
  useEffect(() => {
    if (!reading) return;
    const timer = setInterval(load, 4000);
    return () => clearInterval(timer);
  }, [reading]);
  if (!s || !m) return null;
  const model = s.models.find((x) => x.id === m.model);
  if (!model) return null;
  const dl = s.download?.model === model.id ? s.download : null;
  const going = !!s.download && (s.download.status === "downloading" || s.download.status === "verifying");
  const call = (p: string, init?: RequestInit) => run(async () => { setSmartStatus(await api<SmartStatus>(p, init)); await load(); });
  const setOn = (on: boolean) => run(async () => setM(await api<MeaningStatus>("/smart/meaning", { method: "PATCH", body: JSON.stringify({ enabled: on }) })), on ? t("Search by meaning is on") : t("Search by meaning is off; what it read is deleted"));
  const pct = dl ? Math.floor((100 * dl.received) / Math.max(1, dl.total)) : 0;
  const so = readSoFar(m);
  return (
    <section className="card meaning-settings" aria-label={t("Search by meaning")}>
      <h3>{t("Search by meaning")}</h3>
      <p className="hint">
        {t("A search also finds mail about what you ask for when it doesn't use the same words: “the heating at the summer house” finds “heat pump for the cottage”, in Swedish or English. A small model reads each message once, newest first, in the background; the word search stays as it is.")}
      </p>
      <label className="check-row">
        <input type="checkbox" checked={m.enabled} disabled={busy || !s.enabled} onChange={(e) => setOn(e.target.checked)} />
        <span><b>{t("Use search by meaning")}</b>
          <span className="field-hint">{t("It reads the subject, the sender and the start of each message's own words (where “Search inside message text” is on). Turning it off deletes what it read.")}</span></span>
      </label>
      <div className="list-row smart-model">
        <span><b>{model.name}</b> <span className="hint">{fmtGB(model.size)} · {model.licence} · <a href={model.page} target="_blank" rel="noreferrer noopener">{t("model page")}</a></span></span>
        <div className="row list-row-actions">
          {model.downloaded ? <span className="chip ok">{t("Downloaded")}</span>
            : dl && (dl.status === "downloading" || dl.status === "verifying") ? (
              <>
                <div className="progress smart-progress" role="progressbar" aria-label={t("Downloading {name}", { name: model.name })} aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}><div style={{ width: `${pct}%` }} /></div>
                <span className="hint sm">{dl.status === "verifying" ? t("Checking the file…") : t("{received} of {total}", { received: fmtGB(dl.received), total: fmtGB(dl.total) })}</span>
              </>
            ) : <button className="btn sm" disabled={busy || going || !s.enabled || s.supported === false} onClick={() => call(`/smart/models/${model.id}/download`, { method: "POST" })}>{model.partial > 0 ? t("Resume") : t("Download")}</button>}
        </div>
        {dl?.status === "failed" && <div className="note error" role="alert">{serverText(dl.error)}</div>}
      </div>
      {m.enabled && !model.downloaded && <div className="note warning">{t("Download the search model to start.")}</div>}
      {m.enabled && model.downloaded && (
        <div className="meaning-progress">
          <div className="progress smart-progress" role="progressbar" aria-label={t("Messages read")} aria-valuenow={so.pct} aria-valuemin={0} aria-valuemax={100}><div style={{ width: `${so.pct}%` }} /></div>
          <span className="hint sm">{m.indexed >= m.total ? t("All {total} messages read", { total: fmtNumber(m.total) }) : so.text}</span>
          {m.onBattery && m.indexed < m.total && <span className="hint sm">{t("On battery: new mail is read, the rest when the computer is plugged in.")}</span>}
        </div>
      )}
      {note}
      {/* the download's polling lives in the Model card; this asks once more when one ends */}
      {going && <DownloadWatch />}
    </section>
  );
}

/** Keeps the smart status fresh while a download goes on (the Model card does the same; either is enough). */
function DownloadWatch() {
  useEffect(() => { const timer = setInterval(() => { loadSmart(); }, 1000); return () => clearInterval(timer); }, []);
  return null;
}

/** Under a search's results: the messages closest in meaning, when search by meaning is on. */
export function MeaningMatches({ accountId, q, onOpen }: { accountId: string; q: string; onOpen: (m: MeaningHit) => void }) {
  const [answer, setAnswer] = useState<MeaningAnswer | null>(null);
  const [open, setOpen] = useState(true);
  useEffect(() => {
    setAnswer(null);
    if (!q.trim()) return;
    const ac = new AbortController();
    const timer = setTimeout(() => {
      api<MeaningAnswer>(`/accounts/${encodeURIComponent(accountId)}/search/meaning?q=${encodeURIComponent(q)}`, { signal: ac.signal })
        .then(setAnswer).catch(() => {});
    }, 250);
    return () => { clearTimeout(timer); ac.abort(); };
  }, [accountId, q]);
  if (!answer?.available || !answer.items.length) return null;
  return (
    <section className="meaning-matches" aria-label={t("By meaning")}>
      <button className="meaning-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name={open ? "chevronDown" : "chevronRight"} size={13} />
        <b>{t("By meaning")}</b>
        <span className="hint sm">· {tn("{count} message about what you searched for", "{count} messages about what you searched for", answer.items.length)}</span>
      </button>
      {open && (
        <ul>
          {answer.items.map((h) => (
            <li key={h.id}>
              <button className="meaning-row" onClick={() => onOpen(h)} title={t("Open the message")}>
                <span className="subj">{h.subject || t("(no subject)")}</span>
                <span className="hint sm">{[isolated(h.fromName || h.fromAddr), h.folderName, fmtMediumDate(new Date(h.date))].filter(Boolean).join(" · ")}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="smart-made hint sm"><Icon name="lock" size={12} /> {t("Found on this computer by meaning, not by the words. It can be wrong.")}</div>
    </section>
  );
}
