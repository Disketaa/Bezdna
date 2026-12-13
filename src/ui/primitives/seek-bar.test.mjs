import test from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

class Element {
  style = {};
  listeners = {};
  value = "0";
  max = "100";
  setAttribute() {}
  toggleAttribute(name, force) {
    this.attributes ??= new Set();
    const enabled = force ?? !this.attributes.has(name);
    if (enabled) this.attributes.add(name);
    else this.attributes.delete(name);
    return enabled;
  }
  hasAttribute(name) {
    return this.attributes?.has(name) ?? false;
  }
  getBoundingClientRect() {
    return { width: 0 };
  }
  dispatchEvent(event) {
    this.events ??= [];
    this.events.push(event);
    return true;
  }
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
  assert.equal(seek.hasAttribute("loading"), true);
  assert.equal(seek.range.disabled, true);
  assert.equal(dismissed, 1);
  assert.doesNotThrow(() => seek.range.listeners.change());
  assert.equal(seek.progress.style.width, "25%");
  seek.loading = false;
  assert.equal(seek.hasAttribute("loading"), false);
  assert.equal(seek.range.disabled, false);
  seek.duration = 0;
  seek.loading = false;
  assert.equal(seek.range.disabled, true);
});

test("continuous slider emits drag values and clamps wheel changes", () => {
  const slider = new BezdnaSeekBar();
  slider.behavior = {
    wheelStep: 5,
    continuous: true,
    preview: () => ({ text: "", shortcuts: "" }),
  };
  slider.duration = 100;
  slider.position = 98;
  slider.range.value = "99";
  slider.range.listeners.input();
  assert.equal(slider.events.at(-1).detail, 99);
  let prevented = false;
  slider.range.listeners.wheel({
    deltaY: -1,
    preventDefault: () => (prevented = true),
    clientX: 0,
  });
  assert.equal(prevented, true);
  assert.equal(slider.events.at(-1).detail, 100);
  slider.range.value = "2";
  slider.range.listeners.wheel({ deltaY: 1, preventDefault() {}, clientX: 0 });
  assert.equal(slider.events.at(-1).detail, 0);
  slider.loading = true;
  const count = slider.events.length;
  slider.range.listeners.wheel({
    deltaY: -1,
    preventDefault() {
      throw new Error("disabled");
    },
  });
  assert.equal(slider.events.length, count);
});

test("playback slider ignores wheel input", () => {
  const seek = new BezdnaSeekBar();
  seek.duration = 200000;
  seek.position = 50000;
  let prevented = false;
  seek.range.listeners.wheel({
    deltaY: -1,
    preventDefault: () => (prevented = true),
  });
  assert.equal(prevented, false);
  assert.equal(seek.range.valueAsNumber, 50000);
  assert.equal(seek.events?.length ?? 0, 0);
});

test("hover preview follows external volume changes without moving the pointer", () => {
  const slider = new BezdnaSeekBar();
  slider.behavior = {
    wheelStep: 5,
    continuous: true,
    followPosition: true,
    preview: (target, position, hoverTarget) => ({
      text: `${target}%`,
      shortcuts: String(hoverTarget < position),
    }),
  };
  slider.duration = 100;
  slider.range.getBoundingClientRect = () => ({ left: 0, width: 100 });
  const previews = [];
  slider.tooltip = { setPreview: (...args) => previews.push(args) };
  slider.range.listeners.pointermove({ clientX: 25 });
  slider.position = 60;
  assert.deepEqual(previews.at(-1).slice(0, 3), ["60%", "true", 25]);
  slider.range.listeners.pointerleave();
  slider.position = 70;
  assert.equal(previews.length, 2);
});
