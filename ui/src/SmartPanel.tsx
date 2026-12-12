import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api, escapeHtml, type MessageFull } from "./api.ts";
import { load as cload } from "./cache.ts";
import { replyInit } from "./replies.ts";
import type { ComposeInit } from "./Compose.tsx";
import { useActions } from "./commands.ts";
import { Icon } from "./icons.tsx";
import { serverText, t } from "./i18n.ts";
import { useToast } from "./ui.tsx";
import { jobWords, runJob, useSmartReady, type Action, type ActionsResult, type Job, type Running, type SummaryResult } from "./smart.ts";
import "./smart.css";

/** A single message this long (characters of text) gets the smart features too; a conversation from three messages. */
export const LONG_MESSAGE = 2000;
export const SMART_THREAD = 3;

interface TaskList { id: string; name: string; enabled: boolean; readOnly: boolean }

/**
 * Above a conversation (or a long message): Summarize, with three suggested replies, and What do I need to do?, each
 * answered by the model on this computer (smart.ts). The answers are plain text; a reply only opens the composer.
 */
export function SmartPanel({ messageIds, accountId, accounts, onCompose }: {
  /** The conversation, oldest first (or the one message). */
  messageIds: string[]; accountId: string; accounts: AccountSummary[]; onCompose: (init: ComposeInit) => void;
}) {
  const ready = useSmartReady();
  const toast = useToast();
  const key = messageIds.join(",");
  const lastId = messageIds[messageIds.length - 1]!;
  const [summary, setSummary] = useState<SummaryResult | null>(null);
  const [actions, setActions] = useState<ActionsResult | null>(null);
  const [job, setJob] = useState<{ kind: "summary" | "actions"; job: Job | null } | null>(null);
  const [err, setErr] = useState("");
  const running = useRef<Running<unknown> | null>(null);

  // another conversation (or a new message in it): start over, with what was made for it before, if anything
  useEffect(() => {
    setSummary(null); setActions(null); setErr(""); setJob(null);
    running.current?.cancel(); running.current = null;
    if (!ready) return;
    let live = true;
    for (const kind of ["summary", "actions"] as const) {
      api<{ job: Job | null }>("/smart/jobs", { method: "POST", body: JSON.stringify({ kind, messageIds, cachedOnly: true }) })
        .then(({ job: j }) => { if (live && j?.status === "done") (kind === "summary" ? setSummary : setActions)(j.result as any); })
        .catch(() => {});
    }
    return () => { live = false; };
  }, [key, ready]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => () => running.current?.cancel(), []);

  const ask = async (kind: "summary" | "actions", refresh = false) => {
    if (running.current) return;
    setErr(""); setJob({ kind, job: null });
    const r = runJob<SummaryResult | ActionsResult>({ kind, messageIds, refresh }, (j) => setJob({ kind, job: j }));
    running.current = r as Running<unknown>;
    try {
      const j = await r.done;
      if (j.status === "done" && j.result) (kind === "summary" ? setSummary : setActions)(j.result as any);
      else if (j.status === "failed") setErr(j.error ? serverText(j.error) : t("The model could not answer."));
    } catch (e: any) { setErr(e.message); }
    finally { if (running.current === r) { running.current = null; setJob(null); } }
  };
  const stop = () => { running.current?.cancel(); running.current = null; setJob(null); };

  useActions("smart", () => ({
    summarize: { ok: ready && !job, run: () => ask("summary") },
    whatToDo: { ok: ready && !job, run: () => ask("actions") },
  }));

  // a suggested reply opens the composer as a reply to the newest message, with the text in it; nothing is sent
  const reply = async (text: string) => {
    try {
      const m = await cload<MessageFull>(`/messages/${lastId}`);
      const init = replyInit(m, accounts, accountId, false);
      onCompose({ ...init, html: `<p>${escapeHtml(text).replace(/\n/g, "<br>")}</p>${init.html ?? ""}` });
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };

  if (!ready) return null;
  return (
    <section className="smart-panel" aria-label={t("Smart features")}>
      <div className="row">
        <button className="btn sm" disabled={!!job} onClick={() => ask("summary", !!summary)}><Icon name="list" size={14} /> {summary ? t("Summarize again") : t("Summarize")}</button>
        <button className="btn sm" disabled={!!job} onClick={() => ask("actions", !!actions)}><Icon name="check" size={14} /> {t("What do I need to do?")}</button>
        {job && (
          <span className="smart-busy" role="status">
            <span className="hint sm">{jobWords(job.job, job.kind === "summary" ? t("Summarizing") : t("Looking for things to do"))}</span>
            <button className="btn sm link" onClick={stop}>{t("Stop")}</button>
          </span>
        )}
      </div>
      {err && <div className="note error" role="alert">{err}</div>}
      {summary && <SummaryView r={summary} onReply={reply} onHide={() => setSummary(null)} />}
      {actions && <ActionsView r={actions} messageId={lastId} onHide={() => setActions(null)} />}
    </section>
  );
}

function Made({ cut, onHide }: { cut: boolean; onHide: () => void }) {
  return (
    <div className="smart-made hint sm">
      <Icon name="lock" size={12} /> {cut ? t("Made on this computer (cut short: the model reached its limit). It can be wrong.") : t("Made on this computer. It can be wrong.")}
      <button className="btn link sm" onClick={onHide}>{t("Hide")}</button>
    </div>
  );
}

function Points({ title, items }: { title: string; items: string[] }) {
  if (!items.length) return null;
  return <div className="smart-points"><h4>{title}</h4><ul>{items.map((x, i) => <li key={i}>{x}</li>)}</ul></div>;
}

function SummaryView({ r, onReply, onHide }: { r: SummaryResult; onReply: (text: string) => void; onHide: () => void }) {
  const s = r.summary;
  return (
    <div className="smart-result" aria-label={t("Summary")}>
      {s.summary && <p className="smart-summary">{s.summary}</p>}
      <Points title={t("Decisions")} items={s.decisions} />
      <Points title={t("Open questions")} items={s.questions} />
      <Points title={t("Deadlines")} items={s.deadlines} />
      {s.replies.length > 0 && (
        <div className="smart-points">
          <h4>{t("Suggested replies")}</h4>
          <div className="smart-replies">
            {s.replies.map((x, i) => <button key={i} className="smart-reply" title={t("Reply with this text (opens the composer)")} onClick={() => onReply(x)}>{x}</button>)}
          </div>
        </div>
      )}
      <Made cut={r.cut} onHide={onHide} />
    </div>
  );
}

function ActionsView({ r, messageId, onHide }: { r: ActionsResult; messageId: string; onHide: () => void }) {
  const toast = useToast();
  const [lists, setLists] = useState<TaskList[] | null>(null);
  const [list, setList] = useState("");
  const [added, setAdded] = useState<Set<number>>(new Set());
  const [busy, setBusy] = useState<number | null>(null);
  useEffect(() => {
    if (!r.actions.length) return;
    api<TaskList[]>("/tasks/lists").then((l) => { const ok = l.filter((x) => x.enabled && !x.readOnly); setLists(ok); setList(ok[0]?.id ?? ""); }).catch(() => setLists([]));
  }, [r]);
  const add = async (a: Action, i: number) => {
    setBusy(i);
    try {
      await api("/tasks", { method: "POST", body: JSON.stringify({ listId: list, title: a.task, messageId, ...(a.due ? { due: a.due } : {}) }) });
      setAdded((cur) => new Set(cur).add(i));
      toast({ kind: "success", message: t("Task added: {task}", { task: a.task }) });
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
    finally { setBusy(null); }
  };
  return (
    <div className="smart-result" aria-label={t("What to do")}>
      <h4>{t("What you need to do")}</h4>
      {r.actions.length === 0 ? <p className="hint">{t("Nothing found that you are asked to do.")}</p> : (
        <>
          <ul className="smart-actions">
            {r.actions.map((a, i) => (
              <li key={i}>
                <span>{a.task}{a.due && <span className="chip">{t("by {due}", { due: a.due })}</span>}</span>
                {lists && lists.length > 0 && (added.has(i)
                  ? <span className="chip ok">{t("Added")}</span>
                  : <button className="btn sm" disabled={busy !== null} onClick={() => add(a, i)}><Icon name="plus" size={13} /> {t("Add to Tasks")}</button>)}
              </li>
            ))}
          </ul>
          {lists && lists.length > 1 && (
            <label className="row hint sm">{t("Add to")}
              <select aria-label={t("Task list")} value={list} onChange={(e) => setList(e.target.value)}>{lists.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}</select>
            </label>
          )}
          {lists && lists.length === 0 && <p className="hint sm">{t("To add these to Tasks, connect a server with task lists in Settings › Calendars and contacts.")}</p>}
        </>
      )}
      <Made cut={r.cut} onHide={onHide} />
    </div>
  );
}
