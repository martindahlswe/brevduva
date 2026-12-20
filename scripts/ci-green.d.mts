// Types for ci-green.mjs (the tests import it)
export type Run = { databaseId: number; status: string; conclusion: string; event: string; headBranch: string; createdAt: string };
export type Verdict = { state: "wait" | "passed" | "failed"; why: string };
export function latestRun(runs: Run[]): Run | null;
export function verdict(run: Run | null): Verdict;
export function waitForCi(options: { list: () => Run[]; now?: () => number; sleep?: (ms: number) => Promise<void>; limitMinutes?: number; findMinutes?: number; everySeconds?: number; log?: (s: string) => void }): Promise<Verdict>;
