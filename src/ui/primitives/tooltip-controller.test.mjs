import test from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/ui/primitives/tooltip.ts"],
  loader: { ".css": "empty" },
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
});
globalThis.HTMLElement = EventTarget;
globalThis.customElements = { define() {} };
const { TooltipController } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

class Target {
  listeners = new Map();
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, new Set());
    this.listeners.get(type).add(fn);
  }
  removeEventListener(type, fn) {
    this.listeners.get(type)?.delete(fn);
  }
  dispatch(type, data = {}) {
    for (const fn of this.listeners.get(type) ?? []) fn(data);
  }
}

function setup() {
  const timers = new Map();
  let id = 0;
  const view = Object.assign(new Target(), {
    innerWidth: 200,
    innerHeight: 100,
    setTimeout(fn) {
      timers.set(++id, fn);
      return id;
    },
    clearTimeout(key) {
      timers.delete(key);
    },
    getComputedStyle() {
      return {
        getPropertyValue: (key) =>
          ({
            "--primitive-space-2": "8px",
            "--tooltip-show-delay": "400ms",
            "--tooltip-hide-delay": "120ms",
          })[key],
      };
    },
  });
  const doc = Object.assign(new Target(), {
    defaultView: view,
    documentElement: { hasAttribute: () => false },
    body: {
      append(node) {
        node.parent = this;
      },
    },
    createElement() {
      return Object.assign(new Target(), {
        style: {},
        setAttribute() {},
        getBoundingClientRect: () => ({ width: 80, height: 20 }),
        remove() {
          this.removed = true;
        },
      });
    },
  });
  function anchor(left = 180, dialog = null) {
    return Object.assign(new Target(), {
      ownerDocument: doc,
      isConnected: true,
      getAttribute: (name) => (name === "aria-label" ? "Label" : ""),
      matches: (selector) => selector === ":focus-visible",
      closest: () => dialog,
      getBoundingClientRect: () => ({ left, width: 20, top: 70, bottom: 90 }),
    });
  }
  function flush() {
    for (const fn of timers.values()) fn();
  }
  return { doc, view, timers, anchor, flush };
}

test("hover re-entry cancels pending hide and document listeners are shared and cleaned", () => {
  const env = setup();
  const first = env.anchor();
  const second = env.anchor();
  const a = new TooltipController(first, () => env.doc.createElement());
  const b = new TooltipController(second, () => env.doc.createElement());
  first.dispatch("pointerenter", { pointerType: "mouse" });
  env.flush();
  const tooltip = a.tooltip;
  assert.equal(tooltip.style.left, "112px");
  assert.equal(tooltip.style.top, "42px");
  first.dispatch("pointerleave", { pointerType: "mouse" });
  first.dispatch("pointerenter", { pointerType: "mouse" });
  env.flush();
  assert.equal(a.tooltip, tooltip);
  assert.equal(tooltip.removed, undefined);
  second.dispatch("focus");
  assert.equal(tooltip.removed, true);
  assert.equal(env.doc.listeners.get("keydown").size, 1);
  env.doc.dispatch("keydown", { key: "Escape" });
  assert.equal(b.tooltip, null);
  assert.equal(env.doc.listeners.get("keydown").size, 0);
  a.disconnect();
  b.disconnect();
  assert.equal(first.listeners.get("pointerenter").size, 0);
});

test("modal tooltip is mounted in its dialog, touch does not show, pending work is cleaned", () => {
  const env = setup();
  const dialog = {
    append(node) {
      node.parent = this;
    },
  };
  const anchor = env.anchor(0, dialog);
  const controller = new TooltipController(anchor, () => env.doc.createElement());
  anchor.dispatch("pointerenter", { pointerType: "touch" });
  assert.equal(env.timers.size, 0);
  anchor.dispatch("focus");
  assert.equal(controller.tooltip.parent, dialog);
  assert.equal(controller.tooltip.style.left, "8px");
  env.doc.dispatch("scroll");
  anchor.dispatch("pointerenter", { pointerType: "mouse" });
  controller.disconnect();
  assert.equal(env.timers.size, 0);
  assert.equal(env.doc.listeners.get("scroll").size, 0);
});

test("dismissing a disabled anchor cancels pending and visible tooltips", () => {
  const env = setup();
  const anchor = env.anchor();
  const controller = new TooltipController(anchor, () => env.doc.createElement());
  anchor.dispatch("pointerenter", { pointerType: "mouse" });
  controller.dismiss();
  assert.equal(env.timers.size, 0);
  anchor.dispatch("focus");
  const tooltip = controller.tooltip;
  controller.dismiss();
  assert.equal(tooltip.removed, true);
  assert.equal(env.doc.listeners.get("keydown").size, 0);
  controller.disconnect();
});

test("scroll repositions a hovered tooltip and dismisses it once the anchor leaves the pointer", () => {
  const env = setup();
  const anchor = env.anchor();
  let hovered = true;
  let left = 80;
  anchor.matches = (selector) => selector === ":hover" && hovered;
  anchor.getBoundingClientRect = () => ({ left, width: 20, top: 70, bottom: 90 });
  const controller = new TooltipController(anchor, () => env.doc.createElement());
  anchor.dispatch("pointerenter", { pointerType: "mouse" });

  env.doc.dispatch("scroll");
  env.flush();
  const tooltip = controller.tooltip;
  assert.equal(tooltip.style.left, "50px");

  left = 68;
  env.doc.dispatch("scroll");
  assert.equal(controller.tooltip, tooltip);
  assert.equal(tooltip.style.left, "38px");

  hovered = false;
  env.doc.dispatch("scroll");
  assert.equal(controller.tooltip, null);
  assert.equal(tooltip.removed, true);
});
