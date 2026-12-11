import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/core/modal-state.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  define: { "import.meta.env.DEV": "true" },
});
const { ModalState } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("requests remain available until a presentation consumes them", () => {
  const state = new ModalState();
  state.request("update", { version: "2" });
  assert.deepEqual(state.takeRequest(), { kind: "update", detail: { version: "2" } });
  assert.equal(state.takeRequest(), undefined);
  assert.equal(state.isOpen, false);
});

test("modal Escape closes and restores previous focus", () => {
  class Element extends EventTarget {
    isConnected = true;
    focus() {
      globalThis.document.activeElement = this;
    }
    contains(target) {
      return target === this;
    }
    querySelectorAll() {
      return [];
    }
  }
  globalThis.Node = Element;
  globalThis.HTMLElement = Element;
  globalThis.window = new EventTarget();
  const previous = new Element();
  const panel = new Element();
  globalThis.document = { activeElement: previous, documentElement: { hasAttribute: () => false } };
  const state = new ModalState();
  let closed = false;
  state.addEventListener("modal-close", () => {
    closed = true;
  });
  state.open(panel);
  assert.equal(document.activeElement, panel);
  const event = new Event("keydown", { cancelable: true });
  Object.defineProperty(event, "key", { value: "Escape" });
  window.dispatchEvent(event);
  assert.equal(state.isOpen, false);
  assert.equal(document.activeElement, previous);
  assert.equal(closed, true);
  assert.equal(event.defaultPrevented, true);
});
