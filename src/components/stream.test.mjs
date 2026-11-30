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
globalThis.HTMLElement = class {};
globalThis.customElements = { get: () => undefined, define() {} };
const { Stream } = await import(`data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString("base64")}`);

test("shows all remaining tracks when the queue fits", () => {
  const stream = new Stream();
  stream.tracks = ["a", "b", "c"].map((id) => ({ id }));
  stream.activeIndex = 2;
  stream.previousIndex = 1;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [0, 1, 2]);
});

test("prioritizes current, previous and future tracks in a long queue", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  stream.activeIndex = 5;
  stream.previousIndex = 4;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [4, 5, 6, 7, 8, 9]);
});

test("visible queue expands and contracts with available columns", () => {
  const stream = new Stream();
  stream.tracks = Array.from({ length: 12 }, (_, id) => ({ id: String(id) }));
  stream.activeIndex = 1;
  stream.previousIndex = 0;
  stream.visibleCardCount = 8;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [0, 1, 2, 3, 4, 5, 6, 7]);
  stream.visibleCardCount = 3;
  assert.deepEqual(stream.computeVisibleSlots().map((slot) => slot.index), [0, 1, 2]);
});
