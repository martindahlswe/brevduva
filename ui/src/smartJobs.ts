import { t } from "./i18n.ts";

/**
 * Following a smart-features job (smart.ts), apart from the page so it can be tested: start it, ask how it is going
 * until it ends, stop it (also when Stop is pressed before the service has said the job's id: the stop is sent as soon
 * as it does), and give up on a job that takes longer than the service said it could (`maxSeconds`, counted from when
 * its turn came, plus a margin).
 */

export type JobStatus = "waiting" | "loading" | "reading" | "writing" | "done" | "failed" | "cancelled";
export interface JobState { id: string; status: JobStatus; maxSeconds?: number; error?: string }

export interface JobIO<J> {
  start: () => Promise<J>;
  get: (id: string) => Promise<J>;
  stop: (id: string) => Promise<unknown>;
}
export interface FollowOptions { sleep?: (ms: number) => Promise<void>; now?: () => number; every?: number }

/** Seconds given beyond the job's own limit before the page gives up on it. */
export const MARGIN_SECONDS = 30;
const ENDED: JobStatus[] = ["done", "failed", "cancelled"];

export function followJob<J extends JobState>(io: JobIO<J>, onUpdate: (j: J) => void, opts: FollowOptions = {}): { done: Promise<J>; cancel: () => void } {
  const sleep = opts.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
  const now = opts.now ?? Date.now;
  let id = "", stopped = false, told = false;
  const tell = () => { if (id && !told) { told = true; io.stop(id).catch(() => {}); } };
  const cancel = () => { stopped = true; tell(); };
  const done = (async () => {
    let job = await io.start();
    id = job.id;
    // stopped while it was being started: stopped now that its id is known
    if (stopped) { tell(); return { ...job, status: "cancelled" as const }; }
    onUpdate(job);
    let since: number | null = null;
    while (!ENDED.includes(job.status)) {
      await sleep(opts.every ?? 500);
      if (stopped) return { ...job, status: "cancelled" as const };
      job = await io.get(id);
      if (stopped) return { ...job, status: "cancelled" as const };
      onUpdate(job);
      if (ENDED.includes(job.status)) break;
      if (job.status !== "waiting") since ??= now();
      if (since !== null && job.maxSeconds && now() - since > (job.maxSeconds + MARGIN_SECONDS) * 1000) {
        tell();
        return { ...job, status: "failed" as const, error: t("The model took too long to answer, so it was stopped. Try again, or choose a smaller model in Settings › Smart features.") };
      }
    }
    return job;
  })();
  return { done, cancel };
}

/**
 * Which conversation a panel is showing, as a number that moves on when it changes: an answer (or a step of one) that
 * was asked for an earlier conversation is dropped rather than shown on this one.
 */
export function generations() {
  let n = 0;
  return { next: () => ++n, now: () => n, current: (g: number) => g === n };
}
