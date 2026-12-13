import test from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const { outputFiles } = await build({
  entryPoints: [
    new URL("./queue-drag.ts", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1"),
  ],
  bundle: true,
  format: "esm",
  write: false,
});
const { QueueDragController } = await import(
  `data:text/javascript;base64,${Buffer.from(outputFiles[0].text).toString("base64")}`
);

function fakeElement(initialAttrs = {}) {
  const attrs = new Map(Object.entries(initialAttrs));
  const styles = new Map();
  let capturedPointer = null;
  let removed = false;
  const el = {
    scrollLeft: 0,
    isConnected: true,
    dataset: {},
    style: {
      setProperty: (k, v) => styles.set(k, v),
      removeProperty: (k) => styles.delete(k),
      get left() {
        return styles.get("left") ?? "";
      },
      set left(v) {
        styles.set("left", v);
      },
      get width() {
        return styles.get("width") ?? "";
      },
      set width(v) {
        styles.set("width", v);
      },
      get translate() {
        return styles.get("translate") ?? "";
      },
      set translate(v) {
        styles.set("translate", v);
      },
      get transform() {
        return styles.get("transform") ?? "";
      },
      set transform(v) {
        styles.set("transform", v);
      },
      get flexBasis() {
        return styles.get("flexBasis") ?? "";
      },
      set flexBasis(v) {
        styles.set("flexBasis", v);
      },
      get marginInlineEnd() {
        return styles.get("marginInlineEnd") ?? "";
      },
      set marginInlineEnd(v) {
        styles.set("marginInlineEnd", v);
      },
    },
    setAttribute: (k, v) => attrs.set(k, v),
    removeAttribute: (k) => attrs.delete(k),
    hasAttribute: (k) => attrs.has(k),
    toggleAttribute: (k, force) => {
      if (force) attrs.set(k, "");
      else attrs.delete(k);
    },
    setPointerCapture: (id) => {
      capturedPointer = id;
    },
    hasPointerCapture: (id) => capturedPointer === id,
    releasePointerCapture: (id) => {
      if (capturedPointer === id) capturedPointer = null;
    },
    append: () => {},
    before: () => {},
    replaceWith: () => {},
    remove: () => {
      removed = true;
    },
    getBoundingClientRect: () => ({ left: 0, width: 400 }),
    get wasRemoved() {
      return removed;
    },
  };
  return el;
}

function setupDragHarness(items) {
  const listeners = new Map();
  globalThis.window = {
    addEventListener: (type, fn) => listeners.set(type, fn),
    removeEventListener: (type, fn) => {
      if (listeners.get(type) === fn) listeners.delete(type);
    },
  };
  globalThis.Element = class MockElement {
    closest() {
      return null;
    }
  };
  globalThis.requestAnimationFrame = () => 1;
  globalThis.cancelAnimationFrame = () => {};
  globalThis.document = { createElement: () => fakeElement() };

  const element = fakeElement();
  const cards = new Map(
    items.map((id, index) => [id, { index, frame: fakeElement({ "data-entry-id": id }) }]),
  );
  let currentItems = [...items];
  const events = [];

  const drag = new QueueDragController({
    element,
    prefersReducedMotion: true,
    getGeometry: () => ({ width: 400, padding: 0, gap: 12, step: 156, cardHeight: 56 }),
    getItemCount: () => currentItems.length,
    getItemIdAt: (i) => currentItems[i],
    getItemIndex: (id) => {
      const idx = currentItems.indexOf(id);
      return idx >= 0 ? idx : undefined;
    },
    getCard: (id) => cards.get(id),
    getCards: () => cards.entries(),
    clampScroll: (p) => Math.max(0, p),
    nearestSlot: (p) => p,
    cancelScrollForPointer: () => {},
    cancelTransitions: () => {},
    onPanTo: () => {},
    onSettleTo: () => {},
    onSyncScroll: () => {},
    onResetRendered: () => {},
    onRender: () => {},
    onAnimateChange: (update) => update(),
    onRemove: (id) => events.push(["remove", id]),
    onReorder: (id, targetId) => events.push(["reorder", id, targetId]),
  });

  const startCardDrag = (id, clientX = 100, clientY = 100) => {
    const cardTarget = new globalThis.Element();
    cardTarget.closest = () => ({ dataset: { entryId: id } });
    drag.pointerDown({
      pointerId: 1,
      pointerType: "mouse",
      button: 0,
      clientX,
      clientY,
      timeStamp: 10,
      target: cardTarget,
      preventDefault: () => {},
    });
    listeners.get("pointermove")({
      pointerId: 1,
      clientX: clientX + 20,
      clientY,
      timeStamp: 20,
      preventDefault: () => {},
    });
  };

  return {
    drag,
    element,
    cards,
    listeners,
    events,
    startCardDrag,
    setItems: (next) => {
      currentItems = [...next];
    },
  };
}

test("QueueDragController cleans up lifted drag state if dragged item is removed mid-drag", () => {
  const harness = setupDragHarness(["a", "b", "c"]);
  harness.startCardDrag("b");
  assert.equal(harness.drag.active, true);
  assert.equal(harness.drag.moved, true);
  assert.equal(harness.element.hasAttribute("data-dragging"), true);
  assert.equal(harness.element.hasAttribute("data-card-dragging"), true);

  harness.setItems(["a", "c"]);
  harness.drag.handleItemsUpdated(false);

  assert.equal(harness.drag.active, false);
  assert.equal(harness.drag.moved, false);
  assert.equal(harness.element.hasAttribute("data-dragging"), false);
  assert.equal(harness.element.hasAttribute("data-card-dragging"), false);
  assert.equal(harness.cards.get("b").frame.wasRemoved, true);
  assert.equal(harness.listeners.size, 0);
});

test("QueueDragController preserves active drag when other queue items change", () => {
  const harness = setupDragHarness(["a", "b", "c"]);
  harness.startCardDrag("b");
  harness.setItems(["a", "b", "c", "d"]);
  harness.drag.handleItemsUpdated(true);

  assert.equal(harness.drag.active, true);
  assert.equal(harness.drag.moved, true);
  assert.equal(harness.cards.get("b").frame.wasRemoved, false);
});

test("QueueDragController completes pending drop when finishDrop is called", () => {
  const harness = setupDragHarness(["a", "b", "c"]);
  harness.startCardDrag("b", 100, 100);
  harness.listeners.get("pointerup")({
    type: "pointerup",
    pointerId: 1,
    button: 0,
    clientX: 120,
    clientY: 20,
    preventDefault: () => {},
  });
  assert.deepEqual(harness.events, [["remove", "b"]]);
  assert.equal(harness.drag.dropPending, true);

  harness.drag.finishDrop();
  assert.equal(harness.drag.dropPending, false);
  assert.equal(harness.drag.active, false);
});

test("QueueDragController refreshes cached boundsLeft on resize during drag", () => {
  const harness = setupDragHarness(["a", "b", "c"]);
  let currentLeft = 0;
  harness.element.getBoundingClientRect = () => ({ left: currentLeft, width: 400 });
  harness.startCardDrag("b", 100, 100);
  currentLeft = 120;
  harness.drag.refreshBounds();
  assert.equal(harness.drag.active, true);
  assert.equal(harness.drag.moved, true);
});
