// Release: waits for main's CI run on the tagged commit and fails unless it passed, so nothing is released from a
// commit CI found broken (and a tag pushed during CI waits for it, instead of queueing beside it on the runners).
//   node scripts/ci-green.mjs <commit>     (GH_TOKEN and GITHUB_REPOSITORY as in a workflow; uses gh)
// CI_GREEN_LIMIT: minutes to wait in all (90); CI_GREEN_FIND: minutes to wait for a run to appear (10).
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

/** The newest CI run on main for that commit, as gh lists it, or null. */
export function latestRun(runs) {
  const mine = runs.filter((r) => r.event === "push" && r.headBranch === "main");
  mine.sort((a, b) => String(b.createdAt).localeCompare(String(a.createdAt)));
  return mine[0] ?? null;
}

/** What to do about a run: "wait", "passed" or "failed" (with why). */
export function verdict(run) {
  if (!run) return { state: "wait", why: "no CI run for this commit yet" };
  if (run.status !== "completed") return { state: "wait", why: `CI run ${run.databaseId} is ${run.status}` };
  if (run.conclusion === "success") return { state: "passed", why: `CI run ${run.databaseId} passed` };
  return { state: "failed", why: `CI run ${run.databaseId} ended ${run.conclusion}` };
}

/**
 * Polls list() (the runs for the commit) until the run passes or fails; gives up when no run has appeared after
 * findMinutes, or after limitMinutes in all.
 */
export async function waitForCi({ list, now = () => Date.now(), sleep = (ms) => new Promise((r) => setTimeout(r, ms)),
  limitMinutes = 90, findMinutes = 10, everySeconds = 30, log = console.log }) {
  const start = now();
  let last = "";
  for (;;) {
    const v = verdict(latestRun(list()));
    if (v.why !== last) { log(v.why); last = v.why; }
    if (v.state !== "wait") return v;
    const waited = (now() - start) / 60000;
    if (v.why.startsWith("no CI run") && waited >= findMinutes) return { state: "failed", why: `no CI run for this commit after ${findMinutes} minutes` };
    if (waited >= limitMinutes) return { state: "failed", why: `CI was not done after ${limitMinutes} minutes` };
    await sleep(everySeconds * 1000);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const commit = process.argv[2];
  if (!/^[0-9a-f]{40}$/.test(commit ?? "")) { console.error("usage: node scripts/ci-green.mjs <full commit hash>"); process.exit(2); }
  const repo = process.env.GITHUB_REPOSITORY ?? "martindahlswe/brevduva";
  const list = () => JSON.parse(execFileSync("gh", ["run", "list", "--repo", repo, "--workflow", "ci.yml", "--commit", commit,
    "--json", "databaseId,status,conclusion,event,headBranch,createdAt", "--limit", "20"], { encoding: "utf8" }));
  const v = await waitForCi({ list, limitMinutes: Number(process.env.CI_GREEN_LIMIT ?? 90), findMinutes: Number(process.env.CI_GREEN_FIND ?? 10) });
  if (v.state !== "passed") { console.log(`::error::${v.why}: releases are made from commits CI passed only`); process.exit(1); }
}
