import test from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

class Element {
  style = {};
  listeners = {};
  value = "0";
  max = "100";
  setAttribute() {}
  addEventListener(name, callback) {
    this.listeners[name] = callback;
  }
  get valueAsNumber() {
    return Number(this.value);
  }
}
globalThis.HTMLElement = Element;
globalThis.document = { createElement: () => new Element() };
globalThis.customElements = { define() {} };
const result = await build({
  entryPoints: ["src/ui/primitives/seek-bar.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  loader: { ".css": "empty" },
});
const { BezdnaSeekBar } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("seek fill tracks playback and pointer input while avoiding updates during dragging", () => {
  const seek = new BezdnaSeekBar();
  seek.duration = 200;
  seek.position = 50;
  assert.equal(seek.progress.style.width, "25%");
  assert.equal(seek.range.tabIndex, -1);
  seek.range.listeners.pointerdown({ pointerType: "touch" });
  seek.range.value = "150";
  seek.range.listeners.input();
  seek.position = 60;
  assert.equal(seek.progress.style.width, "75%");
  seek.range.listeners.pointerup();
  seek.duration = 0;
  assert.equal(seek.progress.style.width, "0%");
  assert.equal(seek.range.disabled, true);
});

test("loading disables seeking and restores it when playback is ready", () => {
  const seek = new BezdnaSeekBar();
  seek.duration = 200000;
  seek.position = 50000;
  let dismissed = 0;
  seek.tooltip = { dismiss: () => dismissed++ };
  seek.loading = true;
  assert.equal(seek.range.disabled, true);
  assert.equal(dismissed, 1);
  assert.doesNotThrow(() => seek.range.listeners.change());
  assert.equal(seek.progress.style.width, "25%");
  seek.loading = false;
  assert.equal(seek.range.disabled, false);
  seek.duration = 0;
  seek.loading = false;
  assert.equal(seek.range.disabled, true);
});
