import { test } from "node:test";
import assert from "node:assert/strict";
import { initRevealOutline } from "./reveal.ts";

test("reveal avoids redundant opacity writes but remeasures current geometry", () => {
  const oldGlobals = Object.fromEntries(
    ["window", "document", "MutationObserver", "requestAnimationFrame", "cancelAnimationFrame"].map(
      (key) => [key, globalThis[key]],
    ),
  );
  const listeners = new Map();
  const eventTarget = {
    addEventListener(type, callback) {
      listeners.set(type, callback);
    },
    removeEventListener(type) {
      listeners.delete(type);
    },
  };
  let frame;
  let targets = [];
  const attributes = new Set();
  let onMutation;
  globalThis.window = eventTarget;
  globalThis.document = {
    ...eventTarget,
    documentElement: { hasAttribute: (name) => attributes.has(name) },
    querySelectorAll: () => targets,
  };
  let disconnected = false;
  globalThis.MutationObserver = class {
    constructor(callback) {
      onMutation = callback;
    }
    observe(target, options) {
      assert.equal(target, document.documentElement);
      assert.deepEqual(options, {
        attributes: true,
        attributeFilter: ["data-no-reveal", "data-layout-inspector-active"],
      });
    }
    disconnect() {
      disconnected = true;
    }
  };
  globalThis.requestAnimationFrame = (callback) => {
    frame = callback;
    return 1;
  };
  globalThis.cancelAnimationFrame = () => {
    frame = undefined;
  };

  const makeTarget = (left) => {
    const properties = new Map();
    const writes = [];
    return {
      left,
      writes,
      style: {
        setProperty(name, value, priority = "") {
          properties.set(name, { value, priority });
          writes.push([name, value]);
        },
        getPropertyValue(name) {
          return properties.get(name)?.value ?? "";
        },
        getPropertyPriority(name) {
          return properties.get(name)?.priority ?? "";
        },
      },
      getBoundingClientRect() {
        return {
          left: this.left,
          right: this.left + 20,
          top: 0,
          bottom: 20,
          width: 20,
          height: 20,
        };
      },
    };
  };
  const flush = () => {
    assert.ok(frame);
    const callback = frame;
    frame = undefined;
    callback();
  };
  const opacityWrites = (el) =>
    el.writes.filter(([name]) => name === "--reveal-opacity").map(([, value]) => value);

  try {
    const first = makeTarget(0);
    targets = [first];
    const cleanup = initRevealOutline();
    listeners.get("pointermove")({ clientX: 10, clientY: 10 });
    flush();
    listeners.get("pointermove")({ clientX: 11, clientY: 10 });
    flush();
    assert.deepEqual(opacityWrites(first), ["1"]);
    assert.equal(first.style.getPropertyValue("--reveal-x"), "11.0px");

    first.left = 500;
    listeners.get("scroll")();
    flush();
    assert.deepEqual(opacityWrites(first), ["1", "0"]);

    first.left = 5;
    const second = makeTarget(0);
    targets = [first, second];
    listeners.get("pointermove")({ clientX: 11, clientY: 10 });
    flush();
    assert.equal(first.style.getPropertyValue("--reveal-x"), "6.0px");
    assert.deepEqual(opacityWrites(second), ["1"]);

    first.style.setProperty("--reveal-opacity", "1", "important");
    listeners.get("scroll")();
    flush();
    assert.equal(first.style.getPropertyPriority("--reveal-opacity"), "");
    assert.deepEqual(opacityWrites(first), ["1", "0", "1", "1", "1"]);

    attributes.add("data-layout-inspector-active");
    onMutation();
    flush();
    assert.equal(first.style.getPropertyValue("--reveal-opacity"), "0");
    listeners.get("pointermove")({ clientX: 12, clientY: 10 });
    assert.equal(frame, undefined);
    attributes.delete("data-layout-inspector-active");
    onMutation();
    flush();
    assert.equal(first.style.getPropertyValue("--reveal-opacity"), "1");

    listeners.get("pointerleave")();
    flush();
    assert.equal(first.style.getPropertyValue("--reveal-opacity"), "0");
    assert.equal(second.style.getPropertyValue("--reveal-opacity"), "0");
    cleanup();
    assert.equal(disconnected, true);
    assert.equal(listeners.size, 0);
  } finally {
    for (const [key, value] of Object.entries(oldGlobals)) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  }
});
