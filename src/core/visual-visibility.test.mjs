import { test } from "node:test";
import assert from "node:assert/strict";
import {
  isVisualVisible,
  subscribeVisualVisibility,
  watchVisualVisibility,
} from "./visual-visibility.ts";

test("tracks visibility without depending on focus and removes the listener", () => {
  const doc = new EventTarget();
  doc.hidden = false;
  const changes = [];
  const stop = watchVisualVisibility(doc, (visible) => changes.push(visible));
  doc.hidden = true;
  doc.dispatchEvent(new Event("visibilitychange"));
  doc.hidden = false;
  doc.dispatchEvent(new Event("visibilitychange"));
  stop();
  doc.hidden = true;
  doc.dispatchEvent(new Event("visibilitychange"));
  assert.deepEqual(changes, [true, false, true]);
});

const deferred = () => {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
};

test("native minimized state is initialized after subscription and ignores stale responses", async () => {
  const doc = new EventTarget();
  doc.hidden = false;
  const registration = deferred();
  const queries = [];
  let resize;
  let disposed = false;
  const native = {
    listenResize(callback) {
      resize = callback;
      return registration.promise;
    },
    isMinimized() {
      const query = deferred();
      queries.push(query);
      return query.promise;
    },
  };
  const changes = [];
  const events = [];
  const unsubscribe = subscribeVisualVisibility((value) => events.push(value));
  const stop = watchVisualVisibility(doc, (value) => changes.push(value), native);
  assert.equal(isVisualVisible(), true);
  assert.equal(queries.length, 0);
  registration.resolve(() => {
    disposed = true;
  });
  await Promise.resolve();
  assert.equal(queries.length, 1);
  resize();
  assert.equal(queries.length, 2);
  queries[1].resolve(true);
  await Promise.resolve();
  queries[0].resolve(false);
  await Promise.resolve();
  assert.equal(isVisualVisible(), false);
  resize();
  queries[2].resolve(false);
  await Promise.resolve();
  assert.equal(isVisualVisible(), true);
  doc.hidden = true;
  doc.dispatchEvent(new Event("visibilitychange"));
  doc.hidden = false;
  doc.dispatchEvent(new Event("visibilitychange"));
  assert.deepEqual(changes, [true, false, true, false, true]);
  assert.deepEqual(events.slice(-4), [false, true, false, true]);
  resize();
  stop();
  queries[3].resolve(true);
  await Promise.resolve();
  assert.equal(isVisualVisible(), true);
  assert.equal(disposed, true);
  unsubscribe();
});

test("native occlusion hides visuals and restores when the window is exposed", async () => {
  const doc = new EventTarget();
  doc.hidden = false;
  let occluded = true;
  let notifyOcclusion;
  const changes = [];
  const stop = watchVisualVisibility(doc, (value) => changes.push(value), {
    listenResize: async () => () => {},
    listenOccluded: async (callback) => {
      notifyOcclusion = callback;
      return () => {};
    },
    isMinimized: async () => false,
    isOccluded: async () => occluded,
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(isVisualVisible(), false);
  assert.deepEqual(changes, [true, false]);
  occluded = false;
  notifyOcclusion(false);
  assert.equal(isVisualVisible(), true);
  assert.deepEqual(changes, [true, false, true]);
  stop();
});

test("unknown occlusion state leaves visuals visible", async () => {
  const doc = new EventTarget();
  doc.hidden = false;
  const original = console.error;
  console.error = () => {};
  try {
    const changes = [];
    const stop = watchVisualVisibility(doc, (value) => changes.push(value), {
      listenResize: async () => () => {},
      isMinimized: async () => false,
      isOccluded: async () => {
        throw new Error("unavailable");
      },
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(isVisualVisible(), true);
    assert.deepEqual(changes, [true]);
    stop();
  } finally {
    console.error = original;
  }
});

test("late native registration is disposed without querying after cleanup", async () => {
  const doc = new EventTarget();
  doc.hidden = false;
  const registration = deferred();
  let disposed = false;
  let queries = 0;
  const stop = watchVisualVisibility(doc, () => {}, {
    listenResize: () => registration.promise,
    isMinimized: async () => {
      queries++;
      return false;
    },
  });
  stop();
  registration.resolve(() => {
    disposed = true;
  });
  await Promise.resolve();
  assert.equal(disposed, true);
  assert.equal(queries, 0);
});

test("native API failure falls back to document visibility", async () => {
  const doc = new EventTarget();
  doc.hidden = false;
  const original = console.error;
  console.error = () => {};
  try {
    const changes = [];
    const stop = watchVisualVisibility(doc, (value) => changes.push(value), {
      listenResize: async () => {
        throw new Error("unavailable");
      },
      isMinimized: async () => false,
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.deepEqual(changes, [true]);
    doc.hidden = true;
    doc.dispatchEvent(new Event("visibilitychange"));
    assert.equal(isVisualVisible(), false);
    stop();
  } finally {
    console.error = original;
  }
});
