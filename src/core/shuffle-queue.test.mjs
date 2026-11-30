import { test } from "node:test";
import assert from "node:assert/strict";
import { shuffleUpcoming } from "./shuffle-queue.ts";

test("shuffles future tracks without moving the current or previous track", () => {
  const result = shuffleUpcoming(["a", "b", "c", "d", "e"], 1, [4, 3], () => 0);
  assert.deepEqual(result.queue, ["a", "b", "e", "d", "c"]);
  assert.deepEqual(result.history, [2, 3]);
});

test("handles empty queues and duplicate track values", () => {
  assert.deepEqual(shuffleUpcoming([], -1, []), { queue: [], history: [] });
  const result = shuffleUpcoming(["a", "a", "b"], 0, [], () => 0);
  assert.deepEqual(result.queue, ["a", "b", "a"]);
});
