import { test } from "node:test";
import assert from "node:assert/strict";
import { discardSkippedBetween, isHistoryNavigation, stepQueuedSkip } from "./queue-navigation.ts";

test("rewinding and advancing recognizes occurrence history rather than track identity", () => {
  const entries = ["a", "b", "c", "d"].map((id) => ({ id }));
  const history = new Set();
  for (const [from, to, expected] of [
    ["c", "b", true],
    ["b", "c", true],
    ["c", "b", true],
    ["b", "a", true],
    ["a", "b", true],
    ["b", "c", true],
    ["c", "d", false],
  ]) {
    assert.equal(isHistoryNavigation(entries, from, to, history), expected, `${from} -> ${to}`);
  }
});

test("rapid navigation uses the pending occurrence and does not confuse duplicate tracks", () => {
  const entries = ["a", "b", "c"].map((id) => ({ id, track: { id: "same" } }));
  const history = new Set();
  let current = "b";
  for (const [target, expected] of [
    ["a", true],
    ["b", true],
    ["a", true],
    ["c", false],
  ]) {
    assert.equal(isHistoryNavigation(entries, current, target, history), expected);
    current = target;
  }
});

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

test("rapid skips preserve every step and skip unavailable tracks", () => {
  const queue = [{}, {}, { playable: false }, {}, {}];
  let state = { index: 0, history: [], seekToStart: false };
  state = stepQueuedSkip(queue, state, 1, false);
  state = stepQueuedSkip(queue, state, 1, false);
  state = stepQueuedSkip(queue, state, 1, false);
  assert.deepEqual(state, { index: 4, history: [0, 1, 3], seekToStart: false });
  state = stepQueuedSkip(queue, state, -1, false);
  assert.deepEqual(state, { index: 3, history: [0, 1], seekToStart: false });
});

test("previous at the beginning seeks or wraps according to repeat", () => {
  const queue = [{}, {}];
  const state = { index: 0, history: [], seekToStart: false };
  assert.equal(stepQueuedSkip(queue, state, -1, false).seekToStart, true);
  assert.equal(stepQueuedSkip(queue, state, -1, true).index, 1);
});

test("previous follows queue order instead of playback history", () => {
  const queue = Array.from({ length: 10 }, () => ({}));
  const state = { index: 8, history: [1], seekToStart: false };
  assert.equal(stepQueuedSkip(queue, state, -1, false).index, 7);
  queue[7] = { playable: false };
  assert.equal(stepQueuedSkip(queue, state, -1, false).index, 6);
});
