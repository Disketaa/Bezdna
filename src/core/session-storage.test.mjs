import assert from "node:assert/strict";
import { test } from "node:test";
import { loadSavedSession, saveSessionState } from "./session-storage.ts";

test("legacy queue data remains readable and new saves persist only session metadata", (t) => {
  const track = { id: "ym:1", title: "Track" };
  let raw = JSON.stringify({ track, queue: [track, track], queueIndex: 1, history: [0] });
  const storage = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: () => raw,
      setItem: (_key, value) => {
        raw = value;
      },
    },
  });
  t.after(() => {
    if (storage) Object.defineProperty(globalThis, "localStorage", storage);
    else delete globalThis.localStorage;
  });
  const legacy = loadSavedSession();
  assert.deepEqual(legacy.queue, [track, track]);
  assert.equal(legacy.queueIndex, 1);
  assert.deepEqual(legacy.history, [0]);

  const current = {
    track,
    entryId: "second-occurrence",
    historyIds: ["first-occurrence", "second-occurrence", "first-occurrence"],
    positionMs: 1200,
    repeat: true,
    activeTab: "dive",
    volume: 0.6,
    muted: false,
  };
  saveSessionState(current);
  assert.deepEqual(JSON.parse(raw), current);
  assert.deepEqual(loadSavedSession(), { ...current, queue: [], queueIndex: -1, history: [] });
});
