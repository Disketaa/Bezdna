import { test } from "node:test";
import assert from "node:assert/strict";
import { discardSkippedBetween } from "./queue-navigation.ts";

test("returning to a previous track keeps the current track and future tail", () => {
  const result = discardSkippedBetween(["a", "b", "c", "d", "e"], [0, 2, 4], 0, 3);
  assert.deepEqual(result.queue, ["a", "d", "e"]);
  assert.deepEqual(result.history, [0, 2]);
  assert.equal(result.current, 1);
});

test("adjacent or forward navigation leaves the queue unchanged", () => {
  const queue = ["a", "b", "c"];
  assert.deepEqual(discardSkippedBetween(queue, [], 1, 2).queue, queue);
  assert.deepEqual(discardSkippedBetween(queue, [], 2, 1).queue, queue);
});
