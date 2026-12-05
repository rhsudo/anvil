// The failed banner's state (ui/src/lib/health.ts).
import assert from "node:assert/strict";
import { test } from "node:test";
import { type Health, onHealthCheck, onHealthEvent } from "./health.ts";

void test("a stream event moves the tick and never touches the banner, which is Check's", () => {
  const s: Health = {
    tick: 0,
    failed: "reached max restart intensity",
    streamError: "stream closed",
  };
  onHealthEvent(s, { tick: 4n, failed: "" });
  assert.deepEqual(s, {
    tick: 4,
    failed: "reached max restart intensity",
    streamError: "",
  });
  onHealthEvent(s, { tick: 0n, failed: "another reason" });
  assert.deepEqual(s, {
    tick: 4,
    failed: "reached max restart intensity",
    streamError: "",
  });
});

void test("a check sets the failure, and a later one from a restarted Anvil clears it", () => {
  const s: Health = { tick: 3, failed: "", streamError: "" };
  onHealthCheck(s, { failed: "reached max restart intensity" });
  assert.equal(s.failed, "reached max restart intensity");
  onHealthCheck(s, { failed: "" });
  assert.deepEqual(s, { tick: 3, failed: "", streamError: "" });
});
