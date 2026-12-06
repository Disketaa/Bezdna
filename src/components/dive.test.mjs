import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";
import { fileURLToPath } from "node:url";

const result = await build({
  entryPoints: [fileURLToPath(new URL("./dive.ts", import.meta.url))],
  bundle: true,
  write: false,
  platform: "node",
  format: "esm",
  plugins: [
    {
      name: "stubs",
      setup(pluginBuild) {
        pluginBuild.onResolve({ filter: /(^\.\/music-card$|\.css$)/ }, (args) => ({
          path: args.path,
          namespace: "stub",
        }));
        pluginBuild.onLoad({ filter: /.*/, namespace: "stub" }, () => ({
          contents: "export {}",
          loader: "js",
        }));
      },
    },
  ],
});
const storage = new Map([["bezdna:language", "ru"]]);
globalThis.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, String(value)),
};
// oxlint-disable-next-line typescript/no-extraneous-class -- minimal DOM HTMLElement stub for Node tests
globalThis.HTMLElement = class {};
globalThis.document = { documentElement: {} };
globalThis.customElements = { get: () => undefined, define() {} };
const { Dive } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString("base64")}`
);

test("shows all remaining tracks when the queue fits", () => {
  const dive = new Dive();
  dive.tracks = ["a", "b", "c"].map((id) => ({ id }));
  dive.activeIndex = 2;
  dive.previousIndex = 1;
  assert.deepEqual(
    dive.computeVisibleSlots().map((slot) => slot.index),
    [0, 1, 2],
  );
});

test("does not expand a queue that fits in the available columns", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 6 }, (_, id) => ({ id: String(id) }));
  dive.setExpanded(true);
  assert.equal(dive.expanded, false);
  dive.visibleCardCount = 7;
  dive.setExpanded(true);
  assert.equal(dive.expanded, false);
  assert.equal(dive.toggleQueue(), true);
  assert.equal(dive.expanded, false);
  storage.delete("bezdna:queueHidden");
});

test("single-track queue visibility follows the locally saved preference", () => {
  storage.delete("bezdna:queueHidden");
  const dive = new Dive();
  dive.tracks = [{ id: "single" }];
  assert.equal(dive.isQueueBodyHidden(), false);

  assert.equal(dive.toggleQueueHidden(), true);
  const restored = new Dive();
  restored.tracks = [{ id: "single" }];
  assert.equal(restored.isQueueBodyHidden(), true);

  assert.equal(restored.toggleQueueHidden(), true);
  const shownAgain = new Dive();
  shownAgain.tracks = [{ id: "single" }];
  assert.equal(shownAgain.isQueueBodyHidden(), false);
  storage.delete("bezdna:queueHidden");
});

test("queue toggle opens and closes an expandable queue", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 7 }, (_, id) => ({ id: String(id) }));
  dive.setExpanded = (expanded) => {
    dive.expanded = expanded;
  };
  assert.equal(dive.toggleQueue(), true);
  assert.equal(dive.expanded, true);
  assert.equal(dive.toggleQueue(), true);
  assert.equal(dive.expanded, false);
});

test("queue summary shows remaining duration from the current position", () => {
  const dive = new Dive();
  const summary = { textContent: "" };
  dive.queueHeader = { querySelector: () => summary };
  const tracks = Array.from({ length: 3 }, (_, id) => ({ id: String(id), duration_ms: 600000 }));
  dive.setQueue(tracks, 1, 0);
  assert.match(summary.textContent, /20 мин/);
  dive.setPosition(300000);
  assert.match(summary.textContent, /15 мин/);
  dive.setQueue(tracks, 2, 1);
  assert.match(summary.textContent, /10 мин/);
});

test("duplicate queue entries retain their own keys when reordered", () => {
  const dive = new Dive();
  const duplicate = { id: "same" };
  dive.tracks = [duplicate, duplicate, { id: "other" }];
  dive.activeIndex = 0;
  const before = dive.computeVisibleSlots().map((slot) => slot.key);
  dive.moveQueueEntry(0, 1);
  dive.tracks.splice(1, 0, dive.tracks.splice(0, 1)[0]);
  const after = dive.computeVisibleSlots().map((slot) => slot.key);
  assert.deepEqual(after, [before[1], before[0], before[2]]);
});

test("hides the overflow card when no upcoming tracks are hidden", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  dive.activeIndex = 10;
  assert.equal(dive.hasOverflowCard(), false);
  assert.equal(dive.computeVisibleSlots().length, 6);
  dive.activeIndex = 5;
  assert.equal(dive.hasOverflowCard(), true);
});

test("prioritizes current, previous and future tracks in a long queue", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  dive.activeIndex = 5;
  dive.previousIndex = 4;
  assert.deepEqual(
    dive.computeVisibleSlots().map((slot) => slot.index),
    [4, 5, 6, 7, 8],
  );
});

test("visible queue expands and contracts with available columns", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  dive.activeIndex = 1;
  dive.previousIndex = 0;
  dive.visibleCardCount = 8;
  assert.deepEqual(
    dive.computeVisibleSlots().map((slot) => slot.index),
    [0, 1, 2, 3, 4, 5, 6],
  );
  dive.visibleCardCount = 3;
  assert.deepEqual(
    dive.computeVisibleSlots().map((slot) => slot.index),
    [0, 1],
  );
});

test("expanded queue exposes every track in order", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  dive.activeIndex = 3;
  dive.visibleCardCount = 6;
  dive.expanded = true;
  assert.deepEqual(
    dive.computeVisibleSlots().map((slot) => slot.index),
    Array.from({ length: 12 }, (_, i) => i),
  );
});

test("expanded queue mounts only a small window of a thousand tracks", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 1000 }, (_, id) => ({ id: String(id) }));
  dive.visibleCardCount = 6;
  dive.expanded = true;
  const slots = dive.computeVisibleSlots();
  assert.ok(slots.length < 60);
  assert.equal(slots[0].index, 0);
  dive.virtualScrollTarget = 6000;
  const scrolled = dive.computeVisibleSlots();
  assert.ok(scrolled.length < 60);
  assert.ok(scrolled[0].index > 0);
  assert.ok(dive.virtualRange.top > 0);
  assert.ok(dive.virtualRange.bottom > 0);
});

test("dive loading is independent of queue data and is idempotent", () => {
  const dive = new Dive();
  let syncs = 0;
  dive.syncQueue = () => {
    syncs += 1;
  };
  dive.setDiveLoading(true);
  dive.setDiveLoading(true);
  assert.equal(dive.diveLoading, true);
  assert.deepEqual(dive.tracks, []);
  assert.deepEqual(dive.queueEntries, []);
  assert.equal(syncs, 1);
  dive.setDiveLoading(false);
  assert.equal(dive.diveLoading, false);
  assert.equal(syncs, 2);
});

test("dive loading defers layout changes until drag completes", () => {
  const dive = new Dive();
  let loadingSyncs = 0;
  dive.drag = { active: true };
  dive.syncDiveLoading = () => {
    loadingSyncs += 1;
  };
  dive.syncQueue = () => {
    throw new Error("must not replace cards during drag");
  };
  dive.setDiveLoading(true);
  dive.setDiveLoading(false);
  assert.equal(loadingSyncs, 0);
  assert.equal(dive.pendingSync, true);
});

test("dive loading reserves the rightmost slot in a full collapsed queue", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 6 }, (_, id) => ({ id: String(id) }));
  dive.visibleCardCount = 6;
  dive.activeIndex = 5;
  dive.previousIndex = 4;
  assert.equal(dive.computeVisibleSlots().length, 6);
  dive.diveLoading = true;
  assert.deepEqual(
    dive.computeVisibleSlots().map((slot) => slot.index),
    [1, 2, 3, 4, 5],
  );
  assert.equal(dive.hasOverflowCard(), false);
});

test("dive loading stays hidden when overflow chevron is active", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 8 }, (_, id) => ({ id: String(id) }));
  dive.visibleCardCount = 6;
  dive.activeIndex = 0;
  dive.diveLoading = true;
  assert.equal(dive.hasOverflowCard(), true);
  assert.equal(dive.isDiveSkeletonVisible(), false);
  assert.deepEqual(
    dive.computeVisibleSlots().map((slot) => slot.index),
    [0, 1, 2, 3, 4],
  );
});

test("one-column loading never creates an invalid overflow layout", () => {
  const dive = new Dive();
  dive.tracks = [{ id: "current" }, { id: "next" }];
  dive.visibleCardCount = 1;
  dive.activeIndex = 0;
  dive.diveLoading = true;
  assert.equal(dive.hasOverflowCard(), false);
  assert.deepEqual(dive.computeVisibleSlots(), []);
});

test("expanded virtualization keeps scroll range stable when dive loading at the end", () => {
  const dive = new Dive();
  dive.tracks = Array.from({ length: 1000 }, (_, id) => ({ id: String(id) }));
  dive.visibleCardCount = 6;
  dive.virtualScrollTarget = 6400;
  const withoutLoading = dive.getVirtualRange();
  dive.diveLoading = true;
  assert.deepEqual(dive.getVirtualRange(), withoutLoading);
});

test("overlapping queue updates coalesce during active transition and process latest state", () => {
  const dive = new Dive();
  const calls = [];
  const origSync = dive.syncQueue.bind(dive);
  const fakeAnim = { playState: "running", onfinish: null, oncancel: null, cancel() {} };
  dive.queueEl = { querySelector: () => null, setAttribute() {} };
  dive.trackQueueAnimation(fakeAnim);
  dive.syncQueue = () => {
    calls.push(dive.diveLoading);
    origSync();
  };
  dive.tracks = [{ id: "t1" }];
  dive.setDiveLoading(true);
  assert.equal(dive.pendingTransitionSync, true);
  assert.equal(calls.length, 1);

  dive.setDiveLoading(false);
  dive.setDiveLoading(true);
  assert.equal(calls.length, 3);
  assert.equal(dive.pendingTransitionSync, true);

  dive.syncQueue = () => {
    calls.push("settled");
  };
  fakeAnim.playState = "finished";
  fakeAnim.onfinish();
  assert.equal(dive.pendingTransitionSync, false);
  assert.equal(calls[calls.length - 1], "settled");
});

test("clearing queue cancels active transitions immediately", () => {
  const dive = new Dive();
  let cancelled = false;
  const fakeAnim = {
    playState: "running",
    onfinish: null,
    oncancel: null,
    cancel() {
      cancelled = true;
      this.playState = "idle";
      this.oncancel?.();
    },
  };
  dive.trackQueueAnimation(fakeAnim);
  dive.pendingTransitionSync = true;
  dive.tracks = [];
  dive.diveLoading = false;
  dive.cancelActiveQueueAnimations();
  assert.equal(cancelled, true);
  assert.equal(dive.activeQueueAnimations.size, 0);
  assert.equal(dive.pendingTransitionSync, false);
});
