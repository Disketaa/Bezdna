import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  stdin: {
    contents:
      'export { GlowEnvelopeLoop, prefersReducedMotion } from "./src/core/peaks-envelope.ts"; export { watchVisualVisibility } from "./src/core/visual-visibility.ts";',
    resolveDir: process.cwd(),
    loader: "ts",
  },
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
});
const { GlowEnvelopeLoop, prefersReducedMotion, watchVisualVisibility } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("reuses the current window's media query while reading its live matches", () => {
  const keys = ["window", "requestAnimationFrame", "cancelAnimationFrame"];
  const originals = new Map(
    keys.map((key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)]),
  );
  const query = { matches: false };
  let calls = 0;
  let frame;
  globalThis.window = {
    matchMedia(value) {
      assert.equal(value, "(prefers-reduced-motion: reduce)");
      calls++;
      return query;
    },
  };
  globalThis.requestAnimationFrame = (callback) => {
    frame = callback;
    return 1;
  };
  globalThis.cancelAnimationFrame = () => {
    frame = undefined;
  };

  try {
    const emitted = [];
    const loop = new GlowEnvelopeLoop((glow, reduced) => emitted.push([glow, reduced]));
    loop.setPlaying(true);
    assert.ok(frame);
    frame(performance.now() + 16);
    assert.equal(calls, 1);
    assert.equal(emitted.at(-1)[1], false);

    query.matches = true;
    frame(performance.now() + 32);
    assert.deepEqual(emitted.at(-1), [0, true]);
    assert.equal(calls, 1);

    delete globalThis.window;
    assert.equal(prefersReducedMotion(), false);
    const replacement = { matches: false };
    globalThis.window = {
      matchMedia() {
        calls++;
        return replacement;
      },
    };
    assert.equal(prefersReducedMotion(), false);
    replacement.matches = true;
    assert.equal(prefersReducedMotion(), true);
    assert.equal(calls, 2);
    loop.stop();
  } finally {
    for (const [key, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete globalThis[key];
    }
  }
});

test("hidden glow loops stop and resume from the current playing state", () => {
  const keys = ["window", "document", "requestAnimationFrame", "cancelAnimationFrame"];
  const originals = new Map(
    keys.map((key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)]),
  );
  const doc = { hidden: false };
  let frame;
  globalThis.document = doc;
  globalThis.window = { matchMedia: () => ({ matches: false }) };
  globalThis.requestAnimationFrame = (callback) => {
    frame = callback;
    return 1;
  };
  globalThis.cancelAnimationFrame = () => {
    frame = undefined;
  };
  try {
    const loop = new GlowEnvelopeLoop(() => {});
    loop.setPlaying(true);
    doc.hidden = true;
    const pending = frame;
    frame = undefined;
    pending(performance.now());
    loop.setPeaks([255, 0, 0, 0]);
    loop.setPlaying(true);
    assert.equal(frame, undefined);
    doc.hidden = false;
    loop.setPlaying(true);
    assert.equal(typeof frame, "function");
    loop.stop();
  } finally {
    for (const [key, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete globalThis[key];
    }
  }
});

test("native minimization cancels and restores glow without changing playback", async () => {
  const keys = ["window", "document", "requestAnimationFrame", "cancelAnimationFrame"];
  const originals = new Map(
    keys.map((key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)]),
  );
  const doc = new EventTarget();
  doc.hidden = false;
  globalThis.document = doc;
  globalThis.window = { matchMedia: () => ({ matches: false }) };
  let frame;
  let resize;
  let minimized = false;
  globalThis.requestAnimationFrame = (callback) => {
    frame = callback;
    return 1;
  };
  globalThis.cancelAnimationFrame = () => {
    frame = undefined;
  };
  const stop = watchVisualVisibility(doc, () => {}, {
    listenResize: async (callback) => {
      resize = callback;
      return () => {};
    },
    isMinimized: async () => minimized,
  });
  const loop = new GlowEnvelopeLoop(() => {});
  try {
    loop.setPlaying(true);
    assert.equal(typeof frame, "function");
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(typeof frame, "function");
    minimized = true;
    resize();
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(frame, undefined);
    minimized = false;
    resize();
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(typeof frame, "function");
  } finally {
    loop.stop();
    stop();
    for (const [key, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete globalThis[key];
    }
  }
});
