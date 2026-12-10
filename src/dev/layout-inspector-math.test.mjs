import { test } from "node:test";
import assert from "node:assert/strict";
import {
  LAYOUT_INSPECTOR_MAX_ZOOM,
  LAYOUT_INSPECTOR_MIN_ZOOM,
  clampInspectorZoom,
  inspectorWheelZoom,
  panInspector,
  zoomTowardsPoint,
} from "./layout-inspector-math.ts";

test("zoom clamps to the supported range", () => {
  assert.equal(clampInspectorZoom(0.0001), LAYOUT_INSPECTOR_MIN_ZOOM);
  assert.equal(clampInspectorZoom(10000), LAYOUT_INSPECTOR_MAX_ZOOM);
  assert.equal(clampInspectorZoom(1.5), 1.5);
});

test("cursor-centered zoom keeps the content point under the cursor", () => {
  const start = { scale: 1, x: 40, y: -20 };
  const point = { x: 320, y: 180 };
  const next = zoomTowardsPoint(start, 2, point.x, point.y);
  const contentX = (point.x - start.x) / start.scale;
  const contentY = (point.y - start.y) / start.scale;
  assert.ok(Math.abs(next.x + contentX * next.scale - point.x) < 1e-9);
  assert.ok(Math.abs(next.y + contentY * next.scale - point.y) < 1e-9);
  assert.equal(next.scale, 2);
});

test("zoom at the limits leaves the viewport untouched", () => {
  const view = { scale: LAYOUT_INSPECTOR_MAX_ZOOM, x: 12, y: 34 };
  assert.equal(zoomTowardsPoint(view, LAYOUT_INSPECTOR_MAX_ZOOM * 2, 100, 100), view);
});

test("panning changes translation without changing scale", () => {
  const view = { scale: 1.75, x: 10, y: 20 };
  assert.deepEqual(panInspector(view, -15, 8), { scale: 1.75, x: -5, y: 28 });
});

test("wheel direction zooms in and out", () => {
  assert.ok(inspectorWheelZoom(-120) > 1);
  assert.ok(inspectorWheelZoom(120) < 1);
});
