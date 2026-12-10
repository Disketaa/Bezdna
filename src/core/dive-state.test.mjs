import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/core/dive-state.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
});
const { DiveState } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("queue visibility preference survives state recreation", () => {
  const storage = new Map();
  globalThis.localStorage = {
    getItem: (key) => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, value),
  };
  const first = new DiveState();
  first.setQueue([{ id: "track" }], 0, -1, [null]);
  assert.equal(first.toggleQueueHidden(), true);
  assert.equal(storage.get("bezdna:queueHidden"), "1");
  const restored = new DiveState();
  restored.setQueue([{ id: "track" }], 0, -1, [null]);
  assert.equal(restored.toggleQueue(), true);
  assert.equal(storage.get("bezdna:queueHidden"), "0");
});

test("queue occurrences and playback position survive updates independently", () => {
  const state = new DiveState();
  const tracks = [{ id: "track" }, { id: "track" }];
  state.setQueue(tracks, 0, -1, ["first", "second"]);
  state.setPosition(1200);
  state.setQueue(tracks, 0, -1, ["first", "second"]);
  assert.equal(state.positionMs, 1200);
  assert.deepEqual(state.diveEntryIds, ["first", "second"]);
  state.setQueue(tracks, 1, 0, ["first", "second"]);
  assert.equal(state.positionMs, 0);
});
