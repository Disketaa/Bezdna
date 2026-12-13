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
function setup({ reducedMotion = true } = {}) {
  const timers = new Map();
  let nextTimer = 0;
  const view = Object.assign(new Target(), {
    matchMedia: () => ({ matches: reducedMotion }),
    setTimeout(fn) {
      const id = ++nextTimer;
      timers.set(id, fn);
      return id;
    },
    clearTimeout(id) {
      timers.delete(id);
    },
    getComputedStyle: () => ({
      getPropertyValue: (name) => (name === "--motion-interaction" ? "140ms" : "8px"),
    }),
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
      attributes: {},
      offsetWidth: 100,
      offsetHeight: 80,
      setAttribute(name, value) {
        this.attributes[name] = value;
      },
      toggleAttribute() {},
      focus() {
        doc.activeElement = this;
      },
      remove() {
        this.isConnected = false;
      },
      contains(node) {
        return node === this || this.buttons.includes(node);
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
  return { doc, view, timers, lifecycle: createContextMenuLifecycle(doc), menu: () => menu };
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
  assert.equal(s.doc.activeElement, s.menu().buttons[0]);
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
test("inspector action makes the animated closing menu inert before opening the editor", () => {
  const s = setup({ reducedMotion: false });
  let menuWasInert = false;
  s.lifecycle.open(
    event,
    [{ id: "layoutInspector", label: "Editor" }],
    new Map([
      [
        "layoutInspector",
        () =>
          (menuWasInert =
            s.menu().isConnected &&
            s.menu().inert &&
            s.menu().attributes["aria-hidden"] === "true"),
      ],
    ]),
    null,
  );
  s.doc.dispatch("menu-select", { target: s.menu(), detail: "layoutInspector" });
  assert.equal(menuWasInert, true);
  assert.equal(s.menu().isConnected, true);
  for (const callback of s.timers.values()) callback();
  assert.equal(s.menu().isConnected, false);
  s.lifecycle.dispose();
});
test("all-disabled menus take focus and outside focus cannot activate controls", () => {
  const s = setup();
  const prior = new Element();
  s.doc.activeElement = prior;
  s.lifecycle.open(event, [{ id: "disabled", label: "a", disabled: true }], new Map(), null);
  assert.equal(s.doc.activeElement, s.menu());
  s.doc.activeElement = prior;
  for (const name of ["Enter", " "]) {
    const pressed = key(name);
    s.doc.dispatch("keydown", pressed);
    assert.equal(pressed.prevented, true);
    assert.equal(pressed.stopped, true);
  }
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
