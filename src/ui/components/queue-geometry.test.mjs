import { test } from "node:test";
import assert from "node:assert/strict";
import {
  queueEdgeReveal,
  queueEdges,
  queueFlingPosition,
  queueGeometry,
  queueSnapPosition,
  queueWindow,
  scrollInterpolation,
} from "./queue-geometry.ts";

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

test("the incoming edge card grows into the space released by its neighbour", () => {
  const width = 660;
  const gap = 12;
  const { cardWidth, step } = queueGeometry(width, gap);
  const halfway = queueEdgeReveal(gap + cardWidth / 2, cardWidth, gap);
  assert.deepEqual(halfway, { width: 0, gap });
  for (const scroll of [0.25, 30, 55, 75, 100, step - 0.25]) {
    const edges = queueEdges(10, scroll, width, step, gap);
    for (const space of [edges.left, edges.right]) {
      const reveal = queueEdgeReveal(space, cardWidth, gap);
      assert.ok(reveal.width + reveal.gap <= space);
      if (reveal.width > 0) assert.equal(reveal.gap, gap);
    }
  }
  assert.deepEqual(queueEdgeReveal(step, cardWidth, gap), { width: cardWidth, gap });
});

test("snap advances when the outgoing first card is nearly hidden", () => {
  const width = 660;
  const gap = 12;
  const { step } = queueGeometry(width, gap);
  const snap = (scroll, direction) => queueSnapPosition(10, scroll, width, step, gap, direction);
  assert.equal(snap(0.1 * step, 1), 0);
  assert.equal(snap(0.45 * step, 1), step);
  assert.equal(snap(0.57 * step, 1), step);
  assert.equal(snap(0.65 * step, 1), step);
  assert.equal(snap(0.9 * step, 1), step);
  assert.equal(snap(0.65 * step, -1), step);
  assert.equal(snap(0.35 * step, -1), step);
  assert.equal(snap(0.1 * step, -1), 0);
  assert.equal(snap(step - 0.5, 1), step);
});

test("only a recent fast drag flings the queue, in the direction of release", () => {
  assert.equal(queueFlingPosition(160, 100, 0.3, 0), null);
  assert.equal(queueFlingPosition(160, 100, 3, 80), null);
  assert.equal(queueFlingPosition(160, 100, 1, 0), 300);
  assert.equal(queueFlingPosition(460, 100, -1, 0), 300);
  assert.equal(queueFlingPosition(100, 100, 20, 0), 400);
});
