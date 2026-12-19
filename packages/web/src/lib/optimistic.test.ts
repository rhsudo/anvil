// The optimistic star/mute/snooze machine (packages/web/src/lib/optimistic.ts). Ported in spirit from the donor's
// tests/optimistic-patches.test.ts: its rollback, replace and expire cases, against Anvil's machine, which settles on
// the server's next snapshot instead of patching local state. Left out: the donor's reply, review and metadata patches
// (Anvil waits for Forgejo on those, G10/G11).
import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { ConnectError } from "@connectrpc/connect";
import type { QueueSnapshot } from "../client/anvil/v1/queue_pb.ts";
import {
  type Expectation,
  type Pending,
  startOptimistic,
} from "./optimistic.ts";

const url = "https://forgejo.example/o/r/pulls/1";
const star: Expectation = { url, field: "starred", value: true };
// A plain object, not `create(QueueSnapshotSchema, …)`: loading the generated module would fail under node's
// type stripping, which has no TypeScript enums (queue.proto has one).
const snapshot = (starred: boolean) =>
  ({ rows: [{ member: { url }, starred }] }) as unknown as QueueSnapshot;

/** Starts one action, recording each state it shows and when it settles. */
function run(call: () => Promise<unknown>) {
  const states: Pending["state"][] = [];
  let error = "";
  let done = false;
  const p = startOptimistic(
    star,
    call,
    (u) => {
      states.push(u.state);
      error = u.error;
    },
    () => (done = true),
  );
  return { p, states, error: () => error, done: () => done };
}

const flush = () => new Promise((r) => setImmediate(r));

void test("the action shows at once and settles only on a snapshot that reflects it", async () => {
  const r = run(() => Promise.resolve());
  assert.equal(r.states[0], "pending", "shown while the request runs");
  await flush();
  assert.equal(r.states.at(-1), "sent");
  r.p.send(snapshot(false));
  assert.equal(r.done(), false, "a stale snapshot does not settle it");
  r.p.send(snapshot(true));
  assert.equal(r.done(), true);
});

void test("a failed request reverts with the server message, then gives way to the snapshots", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const r = run(() => Promise.reject(new ConnectError("PR is gone")));
    await flush();
    assert.equal(r.states.at(-1), "failed");
    assert.match(r.error(), /PR is gone/);
    mock.timers.tick(6_000);
    assert.equal(r.done(), true, "the failure note expires");
  } finally {
    mock.timers.reset();
  }
});

void test("a sent action whose snapshot never comes stops waiting", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const r = run(() => Promise.resolve());
    await flush();
    assert.equal(r.states.at(-1), "sent");
    mock.timers.tick(9_999);
    assert.equal(r.done(), false);
    mock.timers.tick(1);
    assert.equal(r.done(), true, "the next snapshot decides from then on");
  } finally {
    mock.timers.reset();
  }
});
