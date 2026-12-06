import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

class Element {
  constructor() {
    this.attributes = new Map();
    this.classes = new Set();
    this.listeners = new Map();
    this.classList = {
      add: (...names) => names.forEach((name) => this.classes.add(name)),
      remove: (...names) => names.forEach((name) => this.classes.delete(name)),
      contains: (name) => this.classes.has(name),
      toggle: (name, value) => (value ? this.classes.add(name) : this.classes.delete(name)),
    };
  }
  hasAttribute(name) {
    return this.attributes.has(name);
  }
  setAttribute(name, value) {
    this.attributes.set(name, value);
  }
  removeAttribute(name) {
    this.attributes.delete(name);
  }
  toggleAttribute(name, value) {
    this.toggles = (this.toggles ?? 0) + 1;
    if (value) this.setAttribute(name, "");
    else this.removeAttribute(name);
  }
  addEventListener(name, fn) {
    const listeners = this.listeners.get(name) ?? new Set();
    listeners.add(fn);
    this.listeners.set(name, listeners);
  }
  removeEventListener(name, fn) {
    this.listeners.get(name)?.delete(fn);
  }
  emit(name, event) {
    for (const fn of this.listeners.get(name) ?? []) fn(event);
  }
  get nextSibling() {
    const siblings = this.parent?.children ?? [];
    return siblings[siblings.indexOf(this) + 1] ?? null;
  }
  remove() {
    if (!this.parent) return;
    this.parent.children.splice(this.parent.children.indexOf(this), 1);
    this.parent = null;
  }
}

class Rows {
  children = [];
  get firstChild() {
    return this.children[0] ?? null;
  }
  insertBefore(row, position) {
    row.remove();
    const index = position ? this.children.indexOf(position) : this.children.length;
    this.children.splice(index, 0, row);
    row.parent = this;
  }
  replaceChildren() {
    // oxlint-disable-next-line unicorn/no-useless-spread -- intentional snapshot: row.remove() mutates this.children during iteration
    for (const row of [...this.children]) row.remove();
  }
}

class Row extends Element {
  setTrack(track) {
    this.track = track;
  }
}

globalThis.HTMLElement = Element;
globalThis.customElements = { get: () => true };
globalThis.document = {
  documentElement: {},
  createElement: (name) => (name === "template" ? { innerHTML: "" } : new Row()),
};
globalThis.window = { matchMedia: () => ({ matches: false }) };

async function load(path) {
  const result = await build({
    entryPoints: [path],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
    loader: { ".css": "empty", ".svg": "dataurl" },
  });
  return import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
  );
}

const { TrackList } = await load("src/components/track-list.ts");
const { TrackRow } = await load("src/components/track-row.ts");
const track = (id, title) => ({ id, title, artist: "artist", duration_ms: 1 });
const list = (animated = false) => {
  const result = new TrackList();
  result.rows = new Rows();
  if (animated) result.setAttribute("animated", "");
  return result;
};

test("reuses distinct duplicate rows with current data and targeted active updates", () => {
  const component = list();
  component.setTracks([track("a", "first"), track("a", "second"), track("b", "third")]);
  const [first, second, third] = component.rows.children;
  assert.notEqual(first, second);
  component.setActiveTrackId("a");
  assert.equal(first.hasAttribute("active"), true);
  assert.equal(second.hasAttribute("active"), true);
  const untouched = third.toggles;
  component.setActiveTrackId("a");
  assert.equal(third.toggles, untouched);
  component.setTracks([track("b", "new third"), track("a", "new first"), track("a", "new second")]);
  assert.deepEqual(component.rows.children, [third, first, second]);
  assert.equal(second.track.title, "new second");
  component.markTrackUnavailable("a", "blocked");
  assert.deepEqual(
    component.getTracks().map((item) => item.title),
    ["new third", "new first", "new second"],
  );
  assert.equal(first.track.unavailable_reason, "blocked");
  assert.equal(second.track.title, "new second");
  assert.equal(component.getTracks()[2].playable, false);
  component.setTracks([track("a", "remaining")]);
  assert.deepEqual(component.rows.children, [first]);
});

test("animated duplicate removal and revival cancel obsolete leave handlers", () => {
  const component = list(true);
  component.setTracks([track("a", "one"), track("a", "two")]);
  const [first, second] = component.rows.children;
  component.setTracks([track("a", "one")]);
  assert.equal(second.inert, true);
  assert.equal(second.classList.contains("track-list__row--leaving"), true);
  component.setTracks([track("a", "one"), track("a", "revived")]);
  assert.deepEqual(component.rows.children, [first, second]);
  assert.equal(second.inert, false);
  assert.equal(second.track.title, "revived");
  second.emit("animationend", { target: second, animationName: "search-track-leave" });
  assert.equal(component.rows.children.length, 2);
  component.setTracks([]);
  first.emit("animationend", { target: first, animationName: "search-track-leave" });
  second.emit("animationend", { target: second, animationName: "search-track-leave" });
  assert.equal(component.rows.children.length, 0);
});

test("active attribute changes only update the active class", () => {
  const row = new TrackRow();
  row.buttonEl = new Element();
  row.apply = () => {
    throw new Error("track content should not be rendered");
  };
  row.setAttribute("active", "");
  row.attributeChangedCallback();
  assert.equal(row.buttonEl.classList.contains("track-row__button--active"), true);
  row.removeAttribute("active");
  row.attributeChangedCallback();
  assert.equal(row.buttonEl.classList.contains("track-row__button--active"), false);
});
