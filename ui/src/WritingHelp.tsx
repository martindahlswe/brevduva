import { useEffect, useRef, useState } from "react";
import { Icon } from "./icons.tsx";
import { lang, N_, serverText, t } from "./i18n.ts";
import { jobWords, runJob, type Job, type Running } from "./smart.ts";
import "./smart.css";
import type { MenuItem } from "./ui.tsx";

/**
 * Writing help and translation with the model on this computer (smart.ts, kind "write"): a reply drafted, a draft made
 * shorter, clearer, more formal or friendlier, a text translated. The answer is shown for review first; nothing is put
 * into the message, and nothing is sent, until the person chooses to.
 */

export type WriteAction = "reply" | "shorter" | "clearer" | "formal" | "friendly" | "translate";
export interface WriteResult { text: string; language: string; cut: boolean; seconds: number }

/** The languages a text can be translated into (the service knows the same codes). */
export const TRANSLATE_TO: { code: string; label: string }[] = [
  { code: "en", label: N_("English") },
  { code: "sv", label: N_("Swedish") },
  { code: "da", label: N_("Danish") },
  { code: "nb", label: N_("Norwegian") },
  { code: "fi", label: N_("Finnish") },
  { code: "de", label: N_("German") },
  { code: "fr", label: N_("French") },
  { code: "es", label: N_("Spanish") },
];
const TO_KEY = "brevduva.translateTo";
/** The language last translated into; at first the app's own (reading) or English (writing in Swedish). */
export const lastTranslateTo = (writing: boolean) => localStorage.getItem(TO_KEY) ?? (writing && lang() === "sv" ? "en" : lang());

const LABELS: Record<Exclude<WriteAction, "reply" | "translate">, string> = {
  shorter: N_("Make it shorter"),
  clearer: N_("Correct and clarify"),
  formal: N_("More formal"),
  friendly: N_("Friendlier"),
};
const DOING: Record<WriteAction, string> = {
  reply: N_("Writing a reply"), shorter: N_("Shortening"), clearer: N_("Correcting"), formal: N_("Rewriting"), friendly: N_("Rewriting"), translate: N_("Translating"),
};

/** The composer's Writing help menu: `start` asks for one of them (a reply and a translation ask a little more first). */
export function writingMenu(canReply: boolean, start: (a: WriteAction) => void): MenuItem[] {
  return [
    ...(canReply ? [{ label: t("Draft a reply…"), icon: "reply" as const, onClick: () => start("reply") }, { label: "", divider: true }] : []),
    ...(Object.keys(LABELS) as (keyof typeof LABELS)[]).map((a) => ({ label: t(LABELS[a]), onClick: () => start(a) })),
    { label: "", divider: true },
    { label: t("Translate…"), icon: "thread" as const, onClick: () => start("translate") },
  ];
}

/** A writing job: started, followed, stopped. */
function useWriteJob() {
  const [job, setJob] = useState<Job | null | undefined>(undefined); // undefined: none running; null: starting
  const [result, setResult] = useState<WriteResult | null>(null);
  const [err, setErr] = useState("");
  const running = useRef<Running<WriteResult> | null>(null);
  useEffect(() => () => running.current?.cancel(), []);
  const run = async (body: Record<string, unknown>) => {
    running.current?.cancel();
    setErr(""); setResult(null); setJob(null);
    const r = runJob<WriteResult>({ kind: "write", ...body }, setJob as (j: Job<WriteResult>) => void);
    running.current = r;
    try {
      const j = await r.done;
      if (running.current !== r) return;
      if (j.status === "done" && j.result) setResult(j.result);
      else if (j.status === "failed") setErr(j.error ? serverText(j.error) : t("The model could not answer."));
    } catch (e: any) { if (running.current === r) setErr(e.message); }
    finally { if (running.current === r) { running.current = null; setJob(undefined); } }
  };
  const stop = () => { running.current?.cancel(); running.current = null; setJob(undefined); };
  const clear = () => { stop(); setResult(null); setErr(""); };
  return { job, result, err, run, stop, clear, busy: job !== undefined };
}

function Made({ cut, writing }: { cut: boolean; writing?: boolean }) {
  return (
    <span className="hint sm smart-made">
      <Icon name="lock" size={12} /> {cut ? t("Made on this computer (cut short: the model reached its limit). It can be wrong.") : writing ? t("Made on this computer. It can be wrong. Read it before you send it.") : t("Made on this computer. It can be wrong.")}
    </span>
  );
}

function LanguageSelect({ value, onChange }: { value: string; onChange: (code: string) => void }) {
  return (
    <select aria-label={t("Translate into")} value={value} onChange={(e) => { localStorage.setItem(TO_KEY, e.target.value); onChange(e.target.value); }}>
      {TRANSLATE_TO.map((l) => <option key={l.code} value={l.code}>{t(l.label)}</option>)}
    </select>
  );
}

/**
 * In the composer, under the text: what writing help was asked for, while the model writes, and its text to review,
 * with Use this (it replaces the text it worked on), Try again and Discard.
 */
export function WritingPanel({ action, text, replyToId, onUse, onClose }: {
  action: WriteAction;
  /** what it works on (the selection, or what was written above the signature) */
  text: string;
  /** the message a reply answers */
  replyToId?: string;
  onUse: (text: string) => void; onClose: () => void;
}) {
  const w = useWriteJob();
  const [note, setNote] = useState("");
  const [to, setTo] = useState(() => lastTranslateTo(true));
  // a rewrite starts at once; a reply and a translation ask first
  const go = () => w.run({ action, text, messageIds: action === "reply" && replyToId ? [replyToId] : undefined, instruction: action === "reply" ? note.trim() : undefined, to: action === "translate" ? to : undefined });
  useEffect(() => { if (action !== "reply" && action !== "translate") go(); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const asking = !w.busy && !w.result && !w.err && (action === "reply" || action === "translate");
  const title = action === "reply" ? t("Draft a reply") : action === "translate" ? t("Translate") : t(LABELS[action]);
  return (
    <section className="writing-panel" aria-label={t("Writing help")}>
      <div className="writing-head">
        <b>{title}</b>
        <span style={{ flex: 1 }} />
        <button type="button" className="btn icon sm ghost" aria-label={t("Close")} onClick={() => { w.stop(); onClose(); }}><Icon name="x" size={14} /></button>
      </div>
      {action !== "reply" && !w.result && <span className="hint sm">{t("Works on the selected text, or on what you wrote above the signature.")}</span>}
      {asking && action === "reply" && (
        <form className="writing-ask" onSubmit={(e) => { e.preventDefault(); go(); }}>
          <input autoFocus value={note} maxLength={300} placeholder={t("What do you want to say? (optional, e.g. “yes, Thursday works”)")} aria-label={t("What do you want to say?")} onChange={(e) => setNote(e.target.value)} />
          <button className="btn primary sm" type="submit">{t("Write")}</button>
        </form>
      )}
      {asking && action === "translate" && (
        <form className="writing-ask" onSubmit={(e) => { e.preventDefault(); go(); }}>
          <span className="hint">{t("Translate into")}</span>
          <LanguageSelect value={to} onChange={setTo} />
          <button className="btn primary sm" type="submit" disabled={!text.trim()}>{t("Translate")}</button>
          {!text.trim() && <span className="hint sm">{t("Write something first.")}</span>}
        </form>
      )}
      {w.busy && (
        <div className="smart-busy" role="status">
          <span className="hint sm">{jobWords(w.job ?? null, t(DOING[action]))}</span>
          <button type="button" className="btn sm link" onClick={w.stop}>{t("Stop")}</button>
        </div>
      )}
      {w.err && <div className="note error" role="alert">{w.err}</div>}
      {w.result && (
        <>
          <div className="writing-text" tabIndex={0}>{w.result.text}</div>
          <Made cut={w.result.cut} writing />
          <div className="row">
            <button type="button" className="btn primary sm" onClick={() => onUse(w.result!.text)}>{action === "reply" ? t("Put it in the message") : t("Use this")}</button>
            <button type="button" className="btn sm" onClick={go}>{t("Try again")}</button>
            <button type="button" className="btn sm ghost" onClick={() => { w.clear(); onClose(); }}>{t("Discard")}</button>
          </div>
        </>
      )}
      {w.err && !w.busy && <div className="row"><button type="button" className="btn sm" onClick={go}>{t("Try again")}</button></div>}
    </section>
  );
}

/** Under a message: its text translated (asked for from the message's More menu). */
export function TranslateView({ messageId, onHide }: { messageId: string; onHide: () => void }) {
  const w = useWriteJob();
  const [to, setTo] = useState(() => lastTranslateTo(false));
  const go = (code = to) => w.run({ action: "translate", messageIds: [messageId], to: code });
  useEffect(() => { go(); }, [messageId]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <section className="smart-panel" aria-label={t("Translation")}>
      <div className="row">
        <b>{t("Translation")}</b>
        <LanguageSelect value={to} onChange={(c) => { setTo(c); go(c); }} />
        {w.busy && (
          <span className="smart-busy" role="status">
            <span className="hint sm">{jobWords(w.job ?? null, t("Translating"))}</span>
            <button type="button" className="btn sm link" onClick={w.stop}>{t("Stop")}</button>
          </span>
        )}
        <span style={{ flex: 1 }} />
        <button type="button" className="btn icon sm ghost" aria-label={t("Hide")} onClick={() => { w.stop(); onHide(); }}><Icon name="x" size={14} /></button>
      </div>
      {w.err && <div className="note error" role="alert">{w.err}</div>}
      {w.result && (
        <>
          <div className="writing-text">{w.result.text}</div>
          <Made cut={w.result.cut} />
        </>
      )}
    </section>
  );
}
