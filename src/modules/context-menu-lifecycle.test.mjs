import test from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/modules/context-menu-lifecycle.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  plugins: [
    {
      name: "tooltip-stub",
      setup(bundler) {
        bundler.onResolve({ filter: /primitives\/tooltip$/ }, () => ({
          path: "tooltip",
          namespace: "stub",
        }));
        bundler.onLoad({ filter: /.*/, namespace: "stub" }, () => ({
          contents: "export function dismissActiveTooltip() {}",
          loader: "js",
        }));
      },
    },
  ],
});
class Target {
  listeners = new Map();
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, new Set());
    this.listeners.get(type).add(fn);
  }
  removeEventListener(type, fn) {
    this.listeners.get(type)?.delete(fn);
  }
  dispatch(type, data) {
    for (const fn of Array.from(this.listeners.get(type) ?? [])) fn(data);
  }
}
class Element extends Target {
  isConnected = true;
  classList = { add() {}, remove() {} };
}
globalThis.HTMLElement = Element;
const { createContextMenuLifecycle } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);
function setup() {
  const view = Object.assign(new Target(), {
    matchMedia: () => ({ matches: true }),
    clearTimeout() {},
    getComputedStyle: () => ({ getPropertyValue: () => "8px" }),
  });
  const doc = Object.assign(new Target(), {
    defaultView: view,
    activeElement: null,
    documentElement: { clientWidth: 500, clientHeight: 300, hasAttribute: () => false },
    body: {
      append(node) {
        node.isConnected = true;
      },
    },
  });
  globalThis.getComputedStyle = view.getComputedStyle;
  let menu;
  doc.createElement = () => {
    menu = Object.assign(new Element(), {
      dataset: {},
      style: {},
      offsetWidth: 100,
      offsetHeight: 80,
      setAttribute() {},
      toggleAttribute() {},
      remove() {
        this.isConnected = false;
      },
      contains(node) {
        return node === this;
      },
      querySelectorAll() {
        return this.buttons;
      },
      buttons: [],
    });
    Object.defineProperty(menu, "items", {
      set(items) {
        this.buttons = items
          .filter((x) => !x.separator && !x.disabled)
          .map(() => ({
            focus() {
              doc.activeElement = this;
            },
          }));
      },
    });
    return menu;
  };
  return { doc, view, lifecycle: createContextMenuLifecycle(doc), menu: () => menu };
}
const event = { clientX: 10, clientY: 10 };
const key = (name) => ({
  key: name,
  preventDefault() {
    this.prevented = true;
  },
  stopPropagation() {
    this.stopped = true;
  },
});
test("keyboard navigation, disabled dispatch and dismissal", () => {
  const s = setup();
  let selected = 0;
  s.lifecycle.open(
    event,
    [
      { id: "disabled", label: "a", disabled: true },
      { id: "ok", label: "b" },
    ],
    new Map([
      ["disabled", () => (selected += 10)],
      ["ok", () => selected++],
    ]),
    null,
  );
  assert.equal(s.doc.activeElement, null);
  s.doc.dispatch("menu-select", { target: s.menu(), detail: "disabled" });
  assert.equal(selected, 0);
  s.doc.dispatch("keydown", key("ArrowDown"));
  assert.equal(s.doc.activeElement, s.menu().buttons[0]);
  s.doc.dispatch("menu-select", { target: s.menu(), detail: "ok" });
  assert.equal(selected, 1);
  assert.equal(s.menu().isConnected, false);
  s.lifecycle.dispose();
  assert.equal(s.doc.listeners.get("keydown").size, 0);
});
test("inspector action closes the menu before opening the editor", () => {
  const s = setup();
  let menuWasClosed = false;
  s.lifecycle.open(
    event,
    [{ id: "layoutInspector", label: "Editor" }],
    new Map([["layoutInspector", () => (menuWasClosed = !s.menu().isConnected)]]),
    null,
  );
  s.doc.dispatch("menu-select", { target: s.menu(), detail: "layoutInspector" });
  assert.equal(menuWasClosed, true);
  s.lifecycle.dispose();
});
test("escape restores focus and stale updates do not reopen a menu", () => {
  const s = setup();
  const previous = new Element();
  previous.focus = () => {
    s.doc.activeElement = previous;
  };
  s.doc.activeElement = previous;
  const opened = s.lifecycle.open(event, [{ id: "ok", label: "b" }], new Map(), null);
  s.doc.dispatch("keydown", key("Escape"));
  assert.equal(s.doc.activeElement, previous);
  opened.update([{ id: "new", label: "c" }]);
  assert.equal(s.menu().isConnected, false);
  s.lifecycle.dispose();
});

test("ignores asynchronous updates after the target is removed", () => {
  const s = setup();
  const source = new Element();
  const opened = s.lifecycle.open(event, [{ id: "old", label: "a" }], new Map(), source);
  const original = s.menu().buttons[0];
  source.isConnected = false;
  opened.update([{ id: "new", label: "b" }]);
  assert.equal(s.menu().buttons[0], original);
  s.lifecycle.dispose();
});
