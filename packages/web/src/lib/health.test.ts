// The failed banner's state (packages/web/src/lib/health.ts).
import assert from "node:assert/strict";
import { test } from "node:test";
import { type Health, onHealthCheck, onHealthEvent, onHealthMissed, unreachable } from "./health.ts";

void test("a stream event moves the tick and never touches the banner, which is Check's", () => {
  const s: Health = {
    tick: 0,
    failed: "reached max restart intensity",
    streamError: "stream closed",
    missed: 0,
  };
  onHealthEvent(s, { tick: 4n, failed: "" });
  assert.deepEqual(s, {
    tick: 4,
    failed: "reached max restart intensity",
    streamError: "",
    missed: 0,
  });
  onHealthEvent(s, { tick: 0n, failed: "another reason" });
  assert.deepEqual(s, {
    tick: 4,
    failed: "reached max restart intensity",
    streamError: "",
    missed: 0,
  });
});

void test("a check sets the failure, and a later one from a restarted Anvil clears it", () => {
  const s: Health = { tick: 3, failed: "", streamError: "", missed: 0 };
  onHealthCheck(s, { failed: "reached max restart intensity" });
  assert.equal(s.failed, "reached max restart intensity");
  onHealthCheck(s, { failed: "" });
  assert.deepEqual(s, { tick: 3, failed: "", streamError: "", missed: 0 });
});

void test("one unanswered check is a restart; two in a row is unreachable, until the next answer", () => {
  const s: Health = { tick: 3, failed: "", streamError: "", missed: 0 };
  onHealthMissed(s);
  assert.equal(unreachable(s), false);
  onHealthMissed(s);
  assert.equal(unreachable(s), true);
  onHealthCheck(s, { failed: "" });
  assert.equal(unreachable(s), false);
});
