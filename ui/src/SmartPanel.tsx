import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api, escapeHtml, type MessageFull } from "./api.ts";
import { load as cload } from "./cache.ts";
import { replyInit } from "./replies.ts";
import type { ComposeInit } from "./Compose.tsx";
import { useActions } from "./commands.ts";
import { Icon } from "./icons.tsx";
import { serverText, t, tn } from "./i18n.ts";
import { useToast } from "./ui.tsx";
import { jobWords, runJob, useSmartFeature, useSmartReady, type Action, type ActionsResult, type Job, type Running, type SummaryResult } from "./smart.ts";
import { generations } from "./smartJobs.ts";
import "./smart.css";

/** A single message this long (characters of text) gets the smart features too; a conversation from three messages. */
export const LONG_MESSAGE = 2000;
export const SMART_THREAD = 3;

/** What the panel asks for: what's new is a summary of only the messages new to you. */
type Asked = "summary" | "actions" | "news";

interface TaskList { id: string; name: string; enabled: boolean; readOnly: boolean }

/**
 * Above a conversation (or a long message): Summarize, with three suggested replies, and What do I need to do?, each
 * answered by the model on this computer (smart.ts). The answers are plain text; a reply only opens the composer.
 * The reader keys it by its conversation; within one, a new message starts it over too, and an answer asked for
 * before that is dropped (a generation number), never shown on what's there now.
 */
export function SmartPanel({ messageIds, newFrom = 0, accountId, accounts, onCompose }: {
  /** The conversation, oldest first (or the one message). */
  messageIds: string[];
  /** How many of them (the first ones) you had read when it was opened, when some after them are new: offers What's new. */
  newFrom?: number;
  accountId: string; accounts: AccountSummary[]; onCompose: (init: ComposeInit) => void;
}) {
  const smartReady = useSmartReady();
  // each half can be turned off on its own; with both off there is no panel
  const canSummary = useSmartFeature("smartSummary"), canActions = useSmartFeature("smartActions");
  const ready = smartReady && (canSummary || canActions);
  const toast = useToast();
  const key = messageIds.join(",");
  const lastId = messageIds[messageIds.length - 1]!;
  const [summary, setSummary] = useState<SummaryResult | null>(null);
  const [news, setNews] = useState<SummaryResult | null>(null);
  // what's new: the last message read before, for context, and the new ones after it
  const hasNews = canSummary && newFrom > 0 && newFrom < messageIds.length;
  const newsIds = hasNews ? messageIds.slice(newFrom - 1) : [];
  const newsCount = messageIds.length - newFrom;
  /** with the message the tasks link to: the newest one when they were asked for */
  const [actions, setActions] = useState<{ r: ActionsResult; messageId: string } | null>(null);
  const [job, setJob] = useState<{ kind: Asked; job: Job | null } | null>(null);
  const [err, setErr] = useState("");
  const running = useRef<Running<unknown> | null>(null);
  const gen = useRef(generations()).current;

  // another conversation (or a new message in it): start over, with what was made for it before, if anything
  useEffect(() => {
    const g = gen.next();
    setSummary(null); setActions(null); setNews(null); setErr(""); setJob(null);
    running.current?.cancel(); running.current = null;
    if (!ready) return;
    if (hasNews) {
      api<{ job: Job | null }>("/smart/jobs", { method: "POST", body: JSON.stringify({ kind: "summary", messageIds: newsIds, since: 1, cachedOnly: true }) })
        .then(({ job: j }) => { if (gen.current(g) && j?.status === "done") setNews(j.result as SummaryResult); })
        .catch(() => {});
    }
    for (const kind of (["summary", "actions"] as const).filter((k) => (k === "summary" ? canSummary : canActions))) {
      api<{ job: Job | null }>("/smart/jobs", { method: "POST", body: JSON.stringify({ kind, messageIds, cachedOnly: true }) })
        .then(({ job: j }) => {
          if (!gen.current(g) || j?.status !== "done") return;
          if (kind === "summary") setSummary(j.result as SummaryResult); else setActions({ r: j.result as ActionsResult, messageId: lastId });
        })
        .catch(() => {});
    }
    return () => { gen.next(); };
  }, [key, ready, canSummary, canActions, newFrom]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => () => running.current?.cancel(), []);

  const ask = async (asked: Asked, refresh = false) => {
    if (running.current) return;
    // what this answer is for: if the conversation changes meanwhile, nothing of it lands on the new one
    const g = gen.now(), forId = lastId;
    setErr(""); setJob({ kind: asked, job: null });
    const kind = asked === "news" ? "summary" : asked;
    const body = asked === "news" ? { kind, messageIds: newsIds, since: 1, refresh } : { kind, messageIds, refresh };
    const r = runJob<SummaryResult | ActionsResult>(body, (j) => { if (gen.current(g)) setJob({ kind: asked, job: j }); });
    running.current = r as Running<unknown>;
    try {
      const j = await r.done;
      if (!gen.current(g)) return;
      if (j.status === "done" && j.result) {
        if (asked === "news") setNews(j.result as SummaryResult);
        else if (kind === "summary") setSummary(j.result as SummaryResult); else setActions({ r: j.result as ActionsResult, messageId: forId });
      } else if (j.status === "failed") setErr(j.error ? serverText(j.error) : t("The model could not answer."));
    } catch (e: any) { if (gen.current(g)) setErr(e.message); }
    finally { if (running.current === r) { running.current = null; setJob(null); } }
  };
  const stop = () => { running.current?.cancel(); running.current = null; setJob(null); };

  useActions("smart", () => ({
    summarize: { ok: canSummary && !job, run: () => ask("summary") },
    whatToDo: { ok: canActions && !job, run: () => ask("actions") },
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
        {hasNews && <button className="btn sm" disabled={!!job} onClick={() => ask("news", !!news)}
          title={tn("A summary of the {count} message that came after you last read this conversation", "A summary of the {count} messages that came after you last read this conversation", newsCount)}>
          <Icon name="inbox" size={14} /> {news ? t("What's new again") : t("What's new")}</button>}
        {canSummary && <button className="btn sm" disabled={!!job} onClick={() => ask("summary", !!summary)}><Icon name="list" size={14} /> {summary ? t("Summarize again") : t("Summarize")}</button>}
        {canActions && <button className="btn sm" disabled={!!job} onClick={() => ask("actions", !!actions)}><Icon name="check" size={14} /> {t("What do I need to do?")}</button>}
        {job && (
          <span className="smart-busy" role="status">
            <span className="hint sm">{jobWords(job.job, job.kind === "news" ? t("Reading what's new") : job.kind === "summary" ? t("Summarizing") : t("Looking for things to do"))}</span>
            <button className="btn sm link" onClick={stop}>{t("Stop")}</button>
          </span>
        )}
      </div>
      {err && <div className="note error" role="alert">{err}</div>}
      {news && hasNews && <SummaryView r={news} title={tn("New since you last read: {count} message", "New since you last read: {count} messages", newsCount)} onReply={reply} onHide={() => setNews(null)} />}
      {summary && canSummary && <SummaryView r={summary} onReply={reply} onHide={() => setSummary(null)} />}
      {actions && canActions && <ActionsView r={actions.r} messageId={actions.messageId} onHide={() => setActions(null)} />}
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

function SummaryView({ r, title, onReply, onHide }: { r: SummaryResult; title?: string; onReply: (text: string) => void; onHide: () => void }) {
  const s = r.summary;
  return (
    <div className="smart-result" aria-label={title ?? t("Summary")}>
      {title && <h4>{title}</h4>}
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
      {r.suspect && <p className="note warning">{t("The sender of a message here may be forged. Check with them another way before you do what it asks.")}</p>}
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
