import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";

const hooks = registerHooks({
  resolve(specifier, context, nextResolve) {
    if (
      specifier === "../core/visual-visibility" &&
      context.parentURL === new URL("./marquee.ts", import.meta.url).href
    ) {
      return nextResolve(`${specifier}.ts`, context);
    }
    return nextResolve(specifier, context);
  },
});
let attachMarquee;
try {
  ({ attachMarquee } = await import("./marquee.ts"));
} finally {
  hooks.deregister();
}

function setup() {
  const keys = [
    "window",
    "document",
    "ResizeObserver",
    "MutationObserver",
    "requestAnimationFrame",
    "cancelAnimationFrame",
    "getComputedStyle",
  ];
  const oldGlobals = Object.fromEntries(keys.map((key) => [key, globalThis[key]]));
  const frames = new Map();
  const listeners = new Map();
  const motionListeners = new Set();
  const animations = [];
  let nextFrame = 0;
  let observer;
  let measurements = 0;
  let overflow = false;
  let notifyOnToggle = false;
  const viewport = {
    width: 100,
    get clientWidth() {
      measurements++;
      return this.width;
    },
    classList: {
      contains() {
        return overflow;
      },
      toggle(name, force) {
        assert.equal(name, "marquee--overflow");
        const changed = overflow !== force;
        overflow = force;
        if (changed && notifyOnToggle) observer.deliver();
        return force;
      },
    },
    addEventListener(type, callback) {
      listeners.set(type, callback);
    },
    removeEventListener(type, callback) {
      if (listeners.get(type) === callback) listeners.delete(type);
    },
    contains: () => false,
  };
  const content = {
    textContent: "Initial text",
    width: 200,
    get scrollWidth() {
      measurements++;
      return this.width;
    },
    get offsetWidth() {
      measurements++;
      return this.width;
    },
    animate() {
      const animation = {
        playbackRate: 1,
        cancelled: false,
        cancel() {
          this.cancelled = true;
        },
      };
      animations.push(animation);
      return animation;
    },
  };
  const motion = {
    matches: false,
    addEventListener(type, callback) {
      assert.equal(type, "change");
      motionListeners.add(callback);
    },
    removeEventListener(type, callback) {
      assert.equal(type, "change");
      motionListeners.delete(callback);
    },
  };
  globalThis.window = { matchMedia: () => motion };
  globalThis.document = { hidden: false, fonts: new EventTarget() };
  globalThis.getComputedStyle = () => {
    measurements++;
    return { paddingLeft: "0px", paddingRight: "0px" };
  };
  globalThis.requestAnimationFrame = (callback) => {
    const id = ++nextFrame;
    frames.set(id, callback);
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => {
    frames.delete(id);
  };
  globalThis.ResizeObserver = class {
    constructor(callback) {
      this.callback = callback;
      this.targets = new Set();
      this.disconnected = false;
      observer = this;
    }
    observe(target) {
      this.targets.add(target);
    }
    disconnect() {
      this.disconnected = true;
      this.targets.clear();
    }
    deliver() {
      this.callback(
        [...this.targets].map((target) => ({
          target,
          contentRect: { width: target.width, height: 20 },
        })),
        this,
      );
    }
  };
  globalThis.MutationObserver = class {
    constructor(callback) {
      this.callback = callback;
    }
    observe() {}
    disconnect() {}
  };
  const flush = () => {
    let count = 0;
    while (frames.size) {
      assert.ok(++count <= 10, "animation frames did not settle");
      const pending = [...frames.values()];
      frames.clear();
      for (const callback of pending) callback(0);
    }
  };
  return {
    viewport,
    content,
    motion,
    listeners,
    motionListeners,
    animations,
    frames,
    flush,
    get observer() {
      return observer;
    },
    get measurements() {
      return measurements;
    },
    set notifyOnToggle(value) {
      notifyOnToggle = value;
    },
    restore() {
      for (const [key, value] of Object.entries(oldGlobals)) {
        if (value === undefined) delete globalThis[key];
        else globalThis[key] = value;
      }
    },
  };
}

function withMarquee(run) {
  const dom = setup();
  let marquee;
  try {
    marquee = attachMarquee(dom.viewport, dom.content);
    dom.observer.deliver();
    dom.flush();
    run(dom, marquee);
  } finally {
    marquee?.stop();
    dom.restore();
  }
}

test("update skips geometry for unchanged text and measures changed text", () => {
  withMarquee((dom, marquee) => {
    const initial = dom.measurements;
    assert.ok(initial > 0);
    marquee.update();
    dom.flush();
    assert.equal(dom.measurements, initial);
    dom.content.textContent = "Changed text";
    marquee.update();
    dom.flush();
    assert.ok(dom.measurements > initial);
  });
});

test("ResizeObserver measures changed widths but ignores unchanged widths", () => {
  withMarquee((dom) => {
    const initial = dom.measurements;
    dom.observer.deliver();
    dom.flush();
    assert.equal(dom.measurements, initial);
    dom.viewport.width = 120;
    dom.observer.deliver();
    dom.flush();
    assert.ok(dom.measurements > initial);
    const afterViewport = dom.measurements;
    dom.content.width = 240;
    dom.observer.deliver();
    dom.flush();
    assert.ok(dom.measurements > afterViewport);
  });
});

test("overflow class changes do not cause repeated measurements", () => {
  withMarquee((dom) => {
    dom.notifyOnToggle = true;
    const initial = dom.measurements;
    dom.content.width = 80;
    dom.observer.deliver();
    dom.flush();
    const afterChange = dom.measurements;
    assert.ok(afterChange > initial);
    dom.observer.deliver();
    dom.flush();
    assert.equal(dom.measurements, afterChange);
  });
});

test("font loads remeasure and motion changes reuse measured geometry", () => {
  withMarquee((dom) => {
    const initial = dom.measurements;
    document.fonts.dispatchEvent(new Event("loadingdone"));
    dom.flush();
    assert.ok(dom.measurements > initial);
    const afterFont = dom.measurements;
    dom.motion.matches = true;
    for (const listener of dom.motionListeners) listener();
    dom.flush();
    assert.equal(dom.measurements, afterFont);
    assert.equal(dom.animations[0].cancelled, true);
  });
});

test("stop disconnects observers, listeners, frames and animation", () => {
  withMarquee((dom, marquee) => {
    assert.deepEqual(dom.observer.targets, new Set([dom.viewport, dom.content]));
    assert.equal(dom.listeners.size, 5);
    assert.equal(dom.motionListeners.size, 1);
    assert.equal(dom.animations.length, 1);
    dom.content.textContent = "Pending change";
    marquee.update();
    assert.ok(dom.frames.size > 0);
    marquee.stop();
    assert.equal(dom.observer.disconnected, true);
    assert.equal(dom.listeners.size, 0);
    assert.equal(dom.motionListeners.size, 0);
    assert.equal(dom.frames.size, 0);
    assert.equal(dom.animations[0].cancelled, true);
  });
});
