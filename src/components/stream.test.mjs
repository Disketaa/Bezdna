import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";
import { fileURLToPath } from "node:url";

const result = await build({
  entryPoints: [fileURLToPath(new URL("./stream.ts", import.meta.url))],
  bundle: true, write: false, platform: "node", format: "esm",
  plugins: [{ name: "stubs", setup(build) {
    build.onResolve({ filter: /(^\.\/music-card$|\.css$)/ }, (args) => ({ path: args.path, namespace: "stub" }));
    build.onLoad({ filter: /.*/, namespace: "stub" }, () => ({ contents: "export {}", loader: "js" }));
  } }],
});
const storage = new Map([["bezdna:language", "ru"]]);
globalThis.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, String(value)),
};
globalThis.HTMLElement = class {};
globalThis.document = { documentElement: {} };
globalThis.customElements = { get: () => undefined, define() {} };
const { Stream } = await import(`data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString("base64")}`);

test("shows all remaining tracks when the queue fits", () => {
  const stream = new Stream();
  stream.tracks = ["a", "b", "c"].map((id) => ({ id }));
  stream.activeIndex = 2;
  stream.previousIndex = 1;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [0, 1, 2]);
});

test("does not expand a queue that fits in the available columns", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 6 }, (_, id) => ({ id: String(id) }));
  stream.setExpanded(true);
  assert.equal(stream.expanded, false);
  stream.visibleCardCount = 7;
  stream.setExpanded(true);
  assert.equal(stream.expanded, false);
  assert.equal(stream.toggleQueue(), true);
  assert.equal(stream.expanded, false);
  storage.delete("bezdna:queueHidden");
});

test("single-track queue visibility follows the locally saved preference", () => {
  storage.delete("bezdna:queueHidden");
  const stream = new Stream();
  stream.tracks = [{ id: "single" }];
  assert.equal(stream.isQueueBodyHidden(), false);

  assert.equal(stream.toggleQueueHidden(), true);
  const restored = new Stream();
  restored.tracks = [{ id: "single" }];
  assert.equal(restored.isQueueBodyHidden(), true);

  assert.equal(restored.toggleQueueHidden(), true);
  const shownAgain = new Stream();
  shownAgain.tracks = [{ id: "single" }];
  assert.equal(shownAgain.isQueueBodyHidden(), false);
  storage.delete("bezdna:queueHidden");
});

test("queue toggle opens and closes an expandable queue", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 7 }, (_, id) => ({ id: String(id) }));
  stream.setExpanded = (expanded) => { stream.expanded = expanded; };
  assert.equal(stream.toggleQueue(), true);
  assert.equal(stream.expanded, true);
  assert.equal(stream.toggleQueue(), true);
  assert.equal(stream.expanded, false);
});

test("queue summary shows remaining duration from the current position", () => {
  const stream = new Stream();
  const summary = { textContent: "" };
  stream.queueHeader = { querySelector: () => summary };
  const tracks = Array.from({ length: 3 }, (_, id) => ({ id: String(id), duration_ms: 600000 }));
  stream.setQueue(tracks, 1, 0);
  assert.match(summary.textContent, /20 мин/);
  stream.setPosition(300000);
  assert.match(summary.textContent, /15 мин/);
  stream.setQueue(tracks, 2, 1);
  assert.match(summary.textContent, /10 мин/);
});

test("duplicate queue entries retain their own keys when reordered", () => {
  const stream = new Stream();
  const duplicate = { id: "same" };
  stream.tracks = [duplicate, duplicate, { id: "other" }];
  stream.activeIndex = 0;
  const before = stream.computeVisibleSlots().map((slot) => slot.key);
  stream.moveQueueEntry(0, 1);
  stream.tracks.splice(1, 0, stream.tracks.splice(0, 1)[0]);
  const after = stream.computeVisibleSlots().map((slot) => slot.key);
  assert.deepEqual(after, [before[1], before[0], before[2]]);
});

test("hides the overflow card when no upcoming tracks are hidden", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  stream.activeIndex = 10;
  assert.equal(stream.hasOverflowCard(), false);
  assert.equal(stream.computeVisibleSlots().length, 6);
  stream.activeIndex = 5;
  assert.equal(stream.hasOverflowCard(), true);
});

test("prioritizes current, previous and future tracks in a long queue", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  stream.activeIndex = 5;
  stream.previousIndex = 4;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [4, 5, 6, 7, 8]);
});

test("visible queue expands and contracts with available columns", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  stream.activeIndex = 1;
  stream.previousIndex = 0;
  stream.visibleCardCount = 8;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [0, 1, 2, 3, 4, 5, 6]);
  stream.visibleCardCount = 3;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [0, 1]);
});

test("expanded queue exposes every track in order", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  stream.activeIndex = 3;
  stream.visibleCardCount = 6;
  stream.expanded = true;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), Array.from({ length: 12 }, (_, i) => i));
});

test("expanded queue mounts only a small window of a thousand tracks", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 1000 }, (_, id) => ({ id: String(id) }));
  stream.visibleCardCount = 6;
  stream.expanded = true;
  const slots = stream.computeVisibleSlots();
  assert.ok(slots.length < 60);
  assert.equal(slots[0].index, 0);
  stream.virtualScrollTarget = 6000;
  const scrolled = stream.computeVisibleSlots();
  assert.ok(scrolled.length < 60);
  assert.ok(scrolled[0].index > 0);
  assert.ok(stream.virtualRange.top > 0);
  assert.ok(stream.virtualRange.bottom > 0);
});

test("wave loading is independent of queue data and is idempotent", () => {
  const stream = new Stream();
  let syncs = 0;
  stream.syncQueue = () => { syncs += 1; };
  stream.setWaveLoading(true);
  stream.setWaveLoading(true);
  assert.equal(stream.waveLoading, true);
  assert.deepEqual(stream.tracks, []);
  assert.deepEqual(stream.queueEntries, []);
  assert.equal(syncs, 1);
  stream.setWaveLoading(false);
  assert.equal(stream.waveLoading, false);
  assert.equal(syncs, 2);
});

test("wave loading defers layout changes until drag completes", () => {
  const stream = new Stream();
  let loadingSyncs = 0;
  stream.drag = { active: true };
  stream.syncWaveLoading = () => { loadingSyncs += 1; };
  stream.syncQueue = () => { throw new Error("must not replace cards during drag"); };
  stream.setWaveLoading(true);
  stream.setWaveLoading(false);
  assert.equal(loadingSyncs, 0);
  assert.equal(stream.pendingSync, true);
});

test("wave loading reserves the rightmost slot in a full collapsed queue", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 6 }, (_, id) => ({ id: String(id) }));
  stream.visibleCardCount = 6;
  stream.activeIndex = 5;
  stream.previousIndex = 4;
  assert.equal(stream.computeVisibleSlots().length, 6);
  stream.waveLoading = true;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [1, 2, 3, 4, 5]);
  assert.equal(stream.hasOverflowCard(), false);
});

test("wave loading stays hidden when overflow chevron is active", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 8 }, (_, id) => ({ id: String(id) }));
  stream.visibleCardCount = 6;
  stream.activeIndex = 0;
  stream.waveLoading = true;
  assert.equal(stream.hasOverflowCard(), true);
  assert.equal(stream.isWaveSkeletonVisible(), false);
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [0, 1, 2, 3, 4]);
});

test("one-column loading never creates an invalid overflow layout", () => {
  const stream = new Stream();
  stream.tracks = [{ id: "current" }, { id: "next" }];
  stream.visibleCardCount = 1;
  stream.activeIndex = 0;
  stream.waveLoading = true;
  assert.equal(stream.hasOverflowCard(), false);
  assert.deepEqual(stream.computeVisibleSlots(), []);
});

test("expanded virtualization keeps scroll range stable when wave loading at the end", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 1000 }, (_, id) => ({ id: String(id) }));
  stream.visibleCardCount = 6;
  stream.virtualScrollTarget = 6400;
  const withoutLoading = stream.getVirtualRange();
  stream.waveLoading = true;
  assert.deepEqual(stream.getVirtualRange(), withoutLoading);
});
