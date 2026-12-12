// Following a smart-features job (ui/src/smartJobs.ts): a Stop pressed before the service has said the job's id is
// sent once it has; a job that goes past its limit is given up; an answer for an earlier conversation is dropped.
import { test } from "node:test";
import assert from "node:assert/strict";
import { followJob, generations, MARGIN_SECONDS, type JobState } from "../ui/src/smartJobs.ts";

type J = JobState & { tokens?: number };

function fake(steps: J[], startDelay?: Promise<void>) {
  const stops: string[] = [];
  let i = 0;
  return {
    stops,
    io: {
      start: async () => { await startDelay; return steps[0]!; },
      get: async () => steps[Math.min(++i, steps.length - 1)]!,
      stop: async (id: string) => { stops.push(id); },
    },
  };
}

test("a Stop before the job's id is known is sent when it is", async () => {
  let started!: () => void;
  const { io, stops } = fake([{ id: "j1", status: "waiting", maxSeconds: 100 }], new Promise((r) => { started = r; }));
  const seen: J[] = [];
  const r = followJob(io, (j) => seen.push(j), { sleep: async () => {} });
  r.cancel(); // the POST hasn't answered yet
  assert.deepEqual(stops, []);
  started();
  const j = await r.done;
  assert.equal(j.status, "cancelled");
  assert.deepEqual(stops, ["j1"], "sent once the id came");
  assert.deepEqual(seen, [], "nothing of it is shown");
  r.cancel();
  assert.deepEqual(stops, ["j1"], "and only once");
});

test("a Stop while it runs is sent at once, and the job ends as cancelled", async () => {
  const { io, stops } = fake([{ id: "j2", status: "loading", maxSeconds: 100 }, { id: "j2", status: "writing", maxSeconds: 100 }]);
  let r!: ReturnType<typeof followJob<J>>;
  r = followJob(io, (j) => { if (j.status === "writing") r.cancel(); }, { sleep: async () => {} });
  assert.equal((await r.done).status, "cancelled");
  assert.deepEqual(stops, ["j2"]);
});

test("follows a job to its end", async () => {
  const { io, stops } = fake([{ id: "j3", status: "waiting", maxSeconds: 10 }, { id: "j3", status: "writing", maxSeconds: 10 }, { id: "j3", status: "done", maxSeconds: 10 }]);
  const seen: string[] = [];
  const j = await followJob(io, (x) => seen.push(x.status), { sleep: async () => {} }).done;
  assert.equal(j.status, "done");
  assert.deepEqual(seen, ["waiting", "writing", "done"]);
  assert.deepEqual(stops, []);
});

test("gives up on a job past its limit and a margin, counted from when its turn came", async () => {
  let clock = 0;
  const steps: J[] = [{ id: "j4", status: "waiting", maxSeconds: 60 }];
  for (let i = 0; i < 5; i++) steps.push({ id: "j4", status: "waiting", maxSeconds: 60 }); // waiting doesn't count
  steps.push({ id: "j4", status: "writing", maxSeconds: 60 });
  const { io, stops } = fake(steps);
  const j = await followJob(io, () => {}, { sleep: async () => { clock += 20_000; }, now: () => clock }).done;
  assert.equal(j.status, "failed");
  assert.match(j.error!, /took too long/);
  assert.deepEqual(stops, ["j4"], "and the service is told to stop it");
  // writing started at 120 s (after 100 s of waiting); given up after 60 + margin seconds of it
  assert.ok(clock - 120_000 > (60 + MARGIN_SECONDS) * 1000 && clock - 120_000 <= (60 + MARGIN_SECONDS) * 1000 + 20_000, `${clock}`);
});

test("an answer asked for an earlier conversation is not this one's", () => {
  const gen = generations();
  const first = gen.next();
  const asked = gen.now(); // a job started in the first conversation
  assert.equal(asked, first);
  assert.ok(gen.current(asked));
  gen.next(); // another conversation
  assert.ok(!gen.current(asked), "its answer is dropped");
  assert.ok(gen.current(gen.now()));
});
