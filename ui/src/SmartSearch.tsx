import { useRef, useState } from "react";
import { useActions } from "./commands.ts";
import { Icon } from "./icons.tsx";
import { jobWords, runJob, useSmartReady, type Job, type QueryResult, type Running } from "./smart.ts";
import "./smart.css";

/**
 * "Ask in plain words" in the search box: a question ("the PDF Johan sent before Christmas") is turned into the search's
 * own query by the model on this computer (smart.ts). The service keeps only what the search's parser accepts, or
 * falls back to the question's words; the query is put in the search box and searched as any typed search is. The model
 * never makes up results: only the search finds mail.
 */
export interface Ask {
  ready: boolean; on: boolean; busy: boolean;
  setOn: (on: boolean) => void;
  submit: (question: string) => void;
  /** The search box was edited: the note about the last question goes. */
  edited: () => void;
  panel: React.ReactNode;
}

export function useAsk(search: (q: string) => void, focus: () => void): Ask {
  const ready = useSmartReady();
  const [on, setOnState] = useState(false);
  const [job, setJob] = useState<Job<QueryResult> | null | undefined>(undefined);
  const [done, setDone] = useState<{ question: string; r: QueryResult } | null>(null);
  const [err, setErr] = useState("");
  const running = useRef<Running<QueryResult> | null>(null);
  const setOn = (v: boolean) => { setOnState(v); setErr(""); if (v) setDone(null); focus(); };

  useActions("smartSearch", () => ({ askSearch: { ok: ready, run: () => setOn(true) } }));

  const submit = async (question: string) => {
    const q = question.trim();
    if (!q || running.current) return;
    setErr(""); setDone(null); setJob(null);
    const r = runJob<QueryResult>({ kind: "query", question: q }, setJob);
    running.current = r;
    try {
      const j = await r.done;
      if (j.status === "done" && j.result) {
        setOnState(false);
        setDone({ question: q, r: j.result });
        search(j.result.query);
      } else if (j.status === "failed") setErr(j.error ?? "The model could not answer.");
    } catch (e: any) { setErr(e.message); }
    finally { running.current = null; setJob(undefined); }
  };
  const stop = () => { running.current?.cancel(); running.current = null; setJob(undefined); };

  const busy = job !== undefined;
  const panel = !ready ? null : busy ? (
    <div className="search-tips smart-ask" role="status">
      <span className="hint">{jobWords(job ?? null, "Making the search")}</span>
      <button className="btn sm link" onMouseDown={(e) => e.preventDefault()} onClick={stop}>Stop</button>
    </div>
  ) : err ? (
    <div className="search-tips smart-ask" role="alert"><span className="note error">{err}</span></div>
  ) : done ? (
    <div className="search-tips smart-ask" role="status">
      <span className="hint sm">
        {done.r.fallback ? "The model's search could not be used, so the words of your question are searched: " : "Your question as a search, made on this computer: "}
        <code>{done.r.query || "(nothing to search for)"}</code>
      </span>
      {done.r.dropped.length > 0 && <span className="hint sm">Left out (not something the search knows): {done.r.dropped.join(" ")}</span>}
      <span className="hint sm">“{done.question}”</span>
    </div>
  ) : on ? (
    <div className="search-tips smart-ask">
      <span className="hint sm">Ask in your own words, such as “the PDF Johan sent before Christmas”, then press Enter. The model on this computer turns it into a search; your mail is searched as usual.</span>
    </div>
  ) : null;

  return { ready, on: on && ready, busy, setOn, submit, edited: () => setDone(null), panel };
}

/** The search box's switch between a search and a question. */
export function AskButton({ ask }: { ask: Ask }) {
  return (
    <button type="button" className={`smart-ask-btn${ask.on ? " on" : ""}`} aria-pressed={ask.on} aria-label="Ask in plain words"
      title={ask.on ? "Back to a normal search" : "Ask in plain words"} onMouseDown={(e) => e.preventDefault()} onClick={() => ask.setOn(!ask.on)}>
      <Icon name="help" size={14} />
    </button>
  );
}
