import { test } from "node:test";
import assert from "node:assert/strict";
import { queueGeometry, queueWindow, scrollInterpolation } from "./queue-geometry.ts";

test("queue window remains bounded through fast reverse scrolling and queue shrink", () => {
  const { step } = queueGeometry(648, 8);
  for (const size of [10, 100, 999]) {
    for (const index of [0, size - 1, Math.floor(size / 2), 0]) {
      const { start, end } = queueWindow(size, index * step, 648, step);
      assert.ok(start >= 0 && end <= size && end - start <= 13);
    }
  }
  assert.deepEqual(queueWindow(2, 90000, 648, step), { start: 2, end: 2 });
  assert.deepEqual(queueWindow(0, 0, 648, step), { start: 0, end: 0 });
});

test("scroll interpolation covers the same distance at different refresh rates", () => {
  const remaining = (hz) => (1 - scrollInterpolation(1000 / hz)) ** hz;
  assert.ok(Math.abs(remaining(60) - remaining(144)) < 1e-12);
});
