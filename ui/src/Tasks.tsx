import { Resizer } from "./Resizer.tsx";
import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { hintFor } from "./commands.ts";
import { isMac, withHint } from "./shortcuts.ts";
import { createPortal } from "react-dom";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { PhoneBar, usePhoneSearch } from "./phone.tsx";
import { EmptyState, IconButton, useDialog, useToast } from "./ui.tsx";
import { fmtShortDate, fmtTime } from "./format.ts";
import { TASK_GROUPS, clockOf, dueDay, dueFrom, dueLabel, dueUnder, stepTo, taskGroup, taskWords, tasksShown } from "./extras.ts";
import { addDays, sow } from "./calendarDates.ts";
import "./tasks.css";
import { N_, fmtNumber, serverText, t, tn } from "./i18n.ts";
import { TimePicker } from "./TimePicker.tsx";

/**
 * Tasks: the task lists of your Nextcloud (Tasks) or any CalDAV server, next to Mail, Calendar and Contacts. The lists
 * are copied like calendars (core tasks.rs), so they open at once and changes made offline go to the server later. A
 * task made from a message links back to it.
 */
export interface TaskList { id: string; name: string; color: string; enabled: boolean; readOnly: boolean; account: string; alsoCalendar: boolean }
export interface Task {
  id: string; listId: string; uid: string; title: string; note: string; due: string | null; priority: number; done: boolean;
  completed: string | null; url: string; parent: string; categories: string[]; repeats: boolean; color: string; readOnly: boolean; messageId: string | null;
}
interface Answer { tasks: Task[]; errors: { listId: string; error: string; syncedAt: string | null }[]; pending: number; failed: string[] }

const DUE = { date: fmtShortDate, time: fmtTime };

const PRIORITIES: [number, string][] = [[0, N_("None")], [1, N_("High")], [5, N_("Medium")], [9, N_("Low")]];

export function TasksApp({ tools, navOpen, onCloseNav, onManage, onOpenMessage }: {
  tools?: HTMLElement | null; navOpen: boolean; onCloseNav: () => void; onManage: () => void; onOpenMessage: (id: string) => void;
}) {
  const toast = useToast();
  const dialog = useDialog();
  const [lists, setLists] = useState<TaskList[] | null>(null);
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [loading, setLoading] = useState(false);
  const [listId, setListId] = useState<string | null>(() => localStorage.getItem("ncmail.tasks.list"));
  const [showDone, setShowDone] = useState(() => localStorage.getItem("ncmail.tasks.done") === "1");
  const [q, setQ] = useState("");
  usePhoneSearch(() => setQ(""));
  const [openId, setOpenId] = useState<string | null>(null);
  const [newTitle, setNewTitle] = useState("");
  const addInput = useRef<HTMLInputElement>(null);
  void navOpen;

  const loadLists = useCallback((refresh = false) => api<TaskList[]>(`/tasks/lists${refresh ? "?refresh=1" : ""}`).then(setLists).catch((e) => { setLists([]); toast({ kind: "error", message: e.message }); }), [toast]);
  const seq = useRef(0);
  const loadTasks = useCallback(async (refresh = false) => {
    const n = ++seq.current;
    setLoading(true);
    try {
      const r = await api<Answer>(`/tasks${refresh ? "?refresh=1" : ""}`);
      if (n !== seq.current) return;
      setAnswer(r);
      for (const f of r.failed) toast({ kind: "error", ttl: 15000, message: serverText(f) });
    } catch (e: any) { if (n === seq.current) toast({ kind: "error", message: e.message }); }
    finally { if (n === seq.current) setLoading(false); }
  }, [toast]);
  useEffect(() => { loadLists().then(() => loadTasks()); }, [loadLists, loadTasks]);
  // what changed in other apps (Nextcloud Tasks, a phone) shows when you come back
  useEffect(() => {
    const again = () => { if (!document.hidden) loadTasks(); };
    window.addEventListener("focus", again);
    return () => window.removeEventListener("focus", again);
  }, [loadTasks]);

  const shownLists = (lists ?? []).filter((l) => l.enabled);
  const list = shownLists.find((l) => l.id === listId) ?? null;
  const writable = shownLists.filter((l) => !l.readOnly);
  const target = list && !list.readOnly ? list : writable[0] ?? null;
  const pick = (id: string | null) => { setListId(id); if (id) localStorage.setItem("ncmail.tasks.list", id); else localStorage.removeItem("ncmail.tasks.list"); setOpenId(null); onCloseNav(); };
  const words = taskWords(q);
  const all = useMemo(() => (answer?.tasks ?? []).filter((tk) => shownLists.some((l) => l.id === tk.listId)), [answer, shownLists]);
  const rows = useMemo(() => tasksShown(all, list?.id ?? null, words), [all, list, words.join(" ")]); // eslint-disable-line react-hooks/exhaustive-deps
  const open = rows.filter((tk) => !tk.done), done = rows.filter((tk) => tk.done);
  const openTask = all.find((tk) => tk.id === openId) ?? null;
  const counts = (id: string | null) => all.filter((tk) => !tk.done && (!id || tk.listId === id)).length;

  /** A change shown at once; the server's answer (or a queued change) follows. */
  const change = async (tk: Task, patch: Partial<Pick<Task, "title" | "note" | "due" | "priority" | "done">>) => {
    setAnswer((a) => a && { ...a, tasks: a.tasks.map((x) => (x.id === tk.id ? { ...x, ...patch } : x)) });
    try {
      const r = await api<{ queued?: boolean }>(`/tasks/${tk.id}`, { method: "PATCH", body: JSON.stringify(patch) });
      if (r.queued) toast({ message: t("Saved here. It goes to the server when it can be reached.") });
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
    loadTasks();
  };
  const add = async () => {
    const title = newTitle.trim();
    if (!title || !target) return;
    setNewTitle("");
    try {
      const r = await api<{ id: string; queued?: boolean }>("/tasks", { method: "POST", body: JSON.stringify({ listId: target.id, title }) });
      if (r.queued) toast({ message: t("Saved here. It goes to the server when it can be reached.") });
      await loadTasks();
    } catch (e: any) { setNewTitle(title); toast({ kind: "error", message: e.message }); }
  };
  const remove = async (tk: Task) => {
    if (!(await dialog.confirm({ title: tk.title ? t("Delete “{title}”?", { title: tk.title }) : t("Delete this task?"), message: t("It is deleted from the task list on the server too."), confirmLabel: t("Delete"), danger: true }))) return;
    try { await api(`/tasks/${tk.id}`, { method: "DELETE" }); setOpenId(null); await loadTasks(); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const toggleList = async (l: TaskList, on: boolean) => {
    setLists((ls) => ls && ls.map((x) => (x.id === l.id ? { ...x, enabled: on } : x)));
    try { await api(`/tasks/lists/${l.id}`, { method: "PATCH", body: JSON.stringify({ enabled: on }) }); if (on) loadTasks(); }
    catch (e: any) { toast({ kind: "error", message: e.message }); loadLists(); }
  };
  // the task the keys act on: the one j/k (or the arrows) moved to, else the open one
  const [curId, setCurId] = useState<string | null>(null);
  const shownRows = showDone ? [...open, ...done] : open;
  const moveTo = (d: 1 | -1) => {
    const next = stepTo(shownRows, curId ?? openId, d);
    if (!next) return;
    setCurId(next.id);
    document.querySelector<HTMLElement>(`.task-row[data-id="${CSS.escape(next.id)}"] .task-main`)?.focus();
  };
  // keys: c adds a task, / or ⌘F searches, j/k or the arrows move, Enter or e opens, Space or x marks done, # or Delete
  // deletes (asking first), Esc closes; ⌘N is the app menu's New Task (brevduva:new)
  const keyLive = useRef<(e: KeyboardEvent) => void>(() => {});
  keyLive.current = (e) => {
    const tk = e.target as HTMLElement | null;
    // (⌘ on a Mac, where Ctrl keys are the text fields' own)
    const mod = (isMac ? e.metaKey && !e.ctrlKey : e.metaKey || e.ctrlKey) && !e.altKey, lower = e.key.toLowerCase();
    // ⌘R / Ctrl+R, F5 and ⇧⌘N (a Mac) refresh (main.tsx keeps the web view from reloading)
    if ((mod && !e.shiftKey && lower === "r") || (e.key === "F5" && !mod) || (isMac && mod && e.shiftKey && lower === "n")) { e.preventDefault(); loadLists(); loadTasks(true); return; }
    if (e.defaultPrevented || document.querySelector(".modal-backdrop, .ctx, .menu-pop")) return;
    // ⌘F / Ctrl+F searches, also from a field
    if (mod && !e.shiftKey && lower === "f") { e.preventDefault(); document.querySelector<HTMLInputElement>(".view-search input")?.focus(); return; }
    if (e.metaKey || e.ctrlKey || e.altKey || tk?.closest("input, textarea, select, [contenteditable]")) return;
    // on a button other than a task's own (the detail's, the lists'), Enter and Space are that button's
    if ((e.key === "Enter" || e.key === " ") && tk?.closest("button, a") && !tk.closest(".task-main")) return;
    const target = shownRows.find((x) => x.id === curId) ?? openTask;
    if (e.key === "c") addInput.current?.focus();
    else if (e.key === "/") document.querySelector<HTMLInputElement>(".view-search input")?.focus();
    else if (e.key === "Escape" && openId) setOpenId(null);
    else if (e.key === "j" || e.key === "ArrowDown") moveTo(1);
    else if (e.key === "k" || e.key === "ArrowUp") moveTo(-1);
    else if ((e.key === "Enter" || e.key === "e") && target) setOpenId(target.id);
    else if ((e.key === " " || e.key === "x") && target) { if (!target.readOnly) change(target, { done: !target.done }); }
    else if ((e.key === "#" || e.key === "Delete" || e.key === "Backspace") && target) { if (!target.readOnly) remove(target); }
    else return;
    e.preventDefault();
  };
  useEffect(() => {
    const h = (e: KeyboardEvent) => keyLive.current(e);
    // Space on a task's button: the key marks it done, the button does not also open it (a button clicks on Space's keyup)
    const up = (e: KeyboardEvent) => { if (e.key === " " && (e.target as HTMLElement | null)?.closest?.(".task-main")) e.preventDefault(); };
    // the app menu's New Task (⌘N / Ctrl+N)
    const add = (e: Event) => { if ((e as CustomEvent).detail === "tasks") addInput.current?.focus(); };
    window.addEventListener("keydown", h);
    window.addEventListener("keyup", up);
    window.addEventListener("brevduva:new", add);
    return () => { window.removeEventListener("keydown", h); window.removeEventListener("keyup", up); window.removeEventListener("brevduva:new", add); };
  }, []);

  // open tasks stand under when they are due; tasks without dates need no headings
  const now = new Date(), weekEnd = addDays(sow(now), 7);
  const groupOf = (tk: Task) => taskGroup(tk.due, now, weekEnd);
  const grouped = open.some((tk) => tk.due);
  const showDoneToo = (on: boolean) => { setShowDone(on); localStorage.setItem("ncmail.tasks.done", on ? "1" : "0"); };
  const row = (tk: Task) => {
    const late = !!tk.due && !tk.done && groupOf(tk) === "late";
    const due = !tk.due ? null : tk.done ? dueLabel(tk.due, now, DUE).text : dueUnder(groupOf(tk), tk.due, now, DUE);
    return (
      <div key={tk.id} data-id={tk.id} className={`task-row${tk.done ? " done" : ""}${openId === tk.id ? " active" : ""}`} role="listitem">
        <input type="checkbox" className="task-check" checked={tk.done} disabled={tk.readOnly} aria-label={tk.done ? t("Mark as not done") : t("Mark as done")}
          style={{ accentColor: tk.color || undefined }} onChange={(e) => change(tk, { done: e.target.checked })} />
        <button className="task-main" onClick={() => { setCurId(tk.id); setOpenId(openId === tk.id ? null : tk.id); }} onFocus={() => setCurId(tk.id)} aria-expanded={openId === tk.id}>
          <span className="task-title">{tk.priority > 0 && tk.priority <= 4 && !tk.done && <span className="task-prio" title={t("High priority")}>!</span>}{tk.title || t("(untitled)")}</span>
          <span className="task-meta">
            {due && <span className={`task-due${late ? " late" : ""}`}><Icon name="clock" size={12} />{due}</span>}
            {tk.repeats && <span title={t("Repeats")}><Icon name="refresh" size={12} /></span>}
            {!list && shownLists.length > 1 && <span className="task-list-name"><span className="dot" style={{ background: tk.color }} />{lists?.find((l) => l.id === tk.listId)?.name}</span>}
            {tk.note && <span className="task-note-hint">{tk.note.split("\n")[0]}</span>}
          </span>
        </button>
        {tk.messageId && <IconButton icon="mail" label={t("Open the message this task was made from")} size={15} onClick={() => onOpenMessage(tk.messageId!)} />}
      </div>
    );
  };

  return (
    <>
      <nav className="nav task-nav" aria-label={t("Task lists")}>
        <button className="btn primary new" disabled={!target} title={target ? withHint(t("New task"), hintFor("taskNew")) : t("Connect a task list first")} onClick={() => addInput.current?.focus()}><Icon name="plus" size={16} /> {t("New task")}</button>
        <div className="nav-scroll">
          <button className={`nav-item${!list ? " active" : ""}`} onClick={() => pick(null)}><Icon name="check" size={16} /><span className="nav-name">{t("All tasks")}</span>{counts(null) > 0 && <span className="nav-count">{fmtNumber(counts(null))}</span>}</button>
          {(lists ?? []).length > 0 && <div className="nav-heading">{t("Task lists")}</div>}
          {(lists ?? []).map((l) => (
            <div className="task-list-item" key={l.id}>
              <label className="task-list-check" title={l.enabled ? t("Shown: click to hide") : t("Hidden: click to show")}><input type="checkbox" checked={l.enabled} aria-label={t("Show {name}", { name: l.name })} style={l.color ? { "--own": l.color } as React.CSSProperties : undefined} onChange={(e) => toggleList(l, e.target.checked)} /></label>
              <button className={`nav-item${list?.id === l.id ? " active" : ""}`} disabled={!l.enabled} onClick={() => pick(l.id)} title={[`${l.name} · ${l.account}${l.readOnly ? ` ${t("(read-only)")}` : ""}`, l.alsoCalendar ? t("also a calendar") : ""].filter(Boolean).join(" · ")}>
                {!l.enabled && <span className="dot" style={{ "--own": l.color } as React.CSSProperties} />}<span className="nav-name">{l.name}</span>{l.enabled && counts(l.id) > 0 && <span className="nav-count">{fmtNumber(counts(l.id))}</span>}
              </button>
            </div>
          ))}
        </div>
        <div className="nav-footer">
          <button className="nav-item" onClick={onManage}><Icon name="calendar" size={16} /><span className="nav-name">{t("Calendars and contacts")}</span></button>
        </div>
      </nav>
      <Resizer cssVar="--nav-w" storageKey="ncmail.w.nav" min={200} max={440} label={t("Resize task lists column")} />
      <main className="task-main-pane" aria-label={t("Tasks")}>
        <PhoneBar title={list ? list.name : t("All tasks")} search={!openTask} onBack={openTask ? () => setOpenId(null) : undefined} menu={openTask ? undefined : [
          { label: t("Refresh"), icon: "refresh", disabled: loading, onClick: () => { loadLists(); loadTasks(true); } },
          { label: t("Show completed tasks"), checked: showDone, onClick: () => showDoneToo(!showDone) }]} />
        {lists && lists.length === 0 ? (
          <div className="task-empty-pane">
            <EmptyState icon="check" title={t("Connect a task list")} text={t("Your Nextcloud's task lists (Tasks), or any CalDAV server's, to see and change here. Connect the server under Calendars and contacts; if it is connected already, look again for its task lists.")}
              action={<div className="row"><button className="btn primary" onClick={onManage}><Icon name="plus" size={15} /> {t("Connect a server")}</button><button className="btn" onClick={() => loadLists(true).then(() => loadTasks(true))}>{t("Look again")}</button></div>} />
          </div>
        ) : (
          <div className={`task-split${openTask ? " with-detail" : ""}`}>
            <section className="task-list" aria-label={t("Task list")}>
              <div className="task-head">
                <h2>{list ? list.name : t("All tasks")}</h2>
                {answer && answer.pending > 0 && <span className="chip" title={t("Changes made while the server could not be reached")}>{tn("{count} waiting to be sent", "{count} waiting to be sent", answer.pending)}</span>}
              </div>
              {answer && answer.errors.length > 0 && <div className="note warning task-note" title={answer.errors.map((e) => serverText(e.error)).join("\n")}>{answer.errors.length === 1 ? t("A task list could not be brought up to date: showing it as it was last time.") : t("Some task lists could not be brought up to date: showing them as they were last time.")}</div>}
              {target && (
                <form className="task-add" onSubmit={(e) => { e.preventDefault(); add(); }}>
                  <Icon name="plus" size={16} />
                  <input ref={addInput} value={newTitle} onChange={(e) => setNewTitle(e.target.value)} placeholder={t("Add a task to {list}", { list: target.name })} aria-label={t("New task")}
                    onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); setNewTitle(""); e.currentTarget.blur(); } }} />
                </form>
              )}
              <div className="task-rows" role="list">
                {!answer ? <p className="hint task-empty">{t("Loading…")}</p> : null}
                {answer && open.length === 0 && (!showDone || done.length === 0) && <EmptyState small icon="check" title={words.length ? t("No tasks match") : t("Nothing to do")} text={words.length ? undefined : t("Tasks you add here, in Nextcloud or on your phone show up in this list.")} />}
                {open.map((tk, i) => {
                  const g = groupOf(tk);
                  return !grouped || (i > 0 && groupOf(open[i - 1]!) === g) ? row(tk)
                    : <Fragment key={tk.id}><div className={`task-section${g === "late" ? " late" : ""}`}>{t(TASK_GROUPS[g])}</div>{row(tk)}</Fragment>;
                })}
                {showDone && done.length > 0 && <div className="task-section">{t("Completed ({count})", { count: fmtNumber(done.length) })} <button className="btn link" onClick={() => showDoneToo(false)}>{t("Hide")}</button></div>}
                {showDone && done.map(row)}
                {!showDone && done.length > 0 && <button className="btn link task-more" onClick={() => showDoneToo(true)}>{tn("Show {count} completed", "Show {count} completed", done.length)}</button>}
              </div>
            </section>
            {openTask && <Resizer side="after" cssVar="--task-detail-w" storageKey="brevduva.w.taskDetail" min={280} max={720} label={t("Resize task details")} />}
            {openTask && <TaskDetail key={openTask.id} task={openTask} list={lists?.find((l) => l.id === openTask.listId)} onChange={(p) => change(openTask, p)} onDelete={() => remove(openTask)} onClose={() => setOpenId(null)} onOpenMessage={onOpenMessage} />}
          </div>
        )}
      </main>
      {tools && createPortal(
        <>
          <div className="search view-search">
            <Icon name="search" size={16} className="search-icon" />
            <input type="search" value={q} spellCheck={false} onChange={(e) => setQ(e.target.value)} placeholder={list ? t("Search {name}", { name: list.name }) : t("Search tasks")} aria-label={t("Search tasks")}
              onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); setQ(""); e.currentTarget.blur(); } }} />
            {q && <button className="search-clear" aria-label={t("Clear search")} onMouseDown={(e) => e.preventDefault()} onClick={() => setQ("")}><Icon name="x" size={14} /></button>}
          </div>
          <IconButton icon="refresh" label={t("Refresh")} className={loading ? "spin" : ""} disabled={loading} onClick={() => { loadLists(); loadTasks(true); }} />
        </>, tools)}
    </>
  );
}

/** One task's details, changed as you go: each field is saved when you leave it. */
function TaskDetail({ task, list, onChange, onDelete, onClose, onOpenMessage }: {
  task: Task; list?: TaskList; onChange: (p: Partial<Pick<Task, "title" | "note" | "due" | "priority" | "done">>) => void; onDelete: () => void; onClose: () => void; onOpenMessage: (id: string) => void;
}) {
  const [title, setTitle] = useState(task.title);
  const [note, setNote] = useState(task.note);
  const timed = !!task.due && task.due.length > 10;
  const [dueDate, setDueDate] = useState(task.due ? dueDay(task.due) : "");
  const [dueTime, setDueTime] = useState(timed ? clockOf(new Date(task.due!)) : "");
  const ro = task.readOnly;
  const saveDue = (d: string, tk: string) => onChange({ due: dueFrom(d, tk) });
  return (
    <aside className="task-detail" aria-label={t("Task details")}>
      <div className="row task-detail-head">
        <label className="check-row"><input type="checkbox" checked={task.done} disabled={ro} onChange={(e) => onChange({ done: e.target.checked })} /><span>{task.done ? t("Done") : t("Not done")}</span></label>
        <span style={{ flex: 1 }} />
        {!ro && <IconButton icon="trash" label={t("Delete task…")} danger onClick={onDelete} />}
        <IconButton icon="x" label={t("Close")} hint="Esc" onClick={onClose} />
      </div>
      <label className="field"><span className="field-label">{t("Title")}</span>
        <input value={title} disabled={ro} onChange={(e) => setTitle(e.target.value)} onBlur={() => { if (title.trim() && title !== task.title) onChange({ title }); }}
          onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} /></label>
      <div className="row task-due-row">
        <label className="field"><span className="field-label">{t("Due")}</span>
          <input type="date" value={dueDate} disabled={ro} onChange={(e) => { setDueDate(e.target.value); saveDue(e.target.value, dueTime); }} /></label>
        <label className="field time-field"><span className="field-label">{t("Time")} <span className="field-hint">{t("(optional)")}</span></span>
          <TimePicker label={t("Due time")} optional value={dueTime} disabled={ro || !dueDate} onChange={(v) => { setDueTime(v); saveDue(dueDate, v); }} /></label>
        <label className="field"><span className="field-label">{t("Priority")}</span>
          <select value={PRIORITIES.some(([p]) => p === task.priority) ? task.priority : task.priority <= 4 ? 1 : task.priority === 5 ? 5 : 9} disabled={ro} onChange={(e) => onChange({ priority: Number(e.target.value) })}>
            {PRIORITIES.map(([p, n]) => <option key={p} value={p}>{t(n)}</option>)}
          </select></label>
      </div>
      <label className="field"><span className="field-label">{t("Notes")}</span>
        <textarea rows={8} value={note} disabled={ro} onChange={(e) => setNote(e.target.value)} onBlur={() => { if (note !== task.note) onChange({ note }); }} /></label>
      {(ro || task.repeats || task.completed) && <div className="hint task-detail-foot">
        {ro && list && <span>{t("{name} (read-only)", { name: list.name })}</span>}
        {task.repeats && <span>{t("Repeats: change how in your task app")}</span>}
        {task.completed && <span>{t("Done {date}", { date: fmtShortDate(new Date(task.completed)) })}</span>}
      </div>}
      {task.messageId && <button className="btn" onClick={() => onOpenMessage(task.messageId!)}><Icon name="mail" size={15} /> {t("Open the message")}</button>}
      {!task.messageId && /^https?:\/\//.test(task.url) && <a className="btn link" href={task.url} target="_blank" rel="noreferrer noopener">{task.url}</a>}
    </aside>
  );
}
