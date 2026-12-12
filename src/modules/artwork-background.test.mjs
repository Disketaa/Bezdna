import assert from "node:assert/strict";
import { test } from "node:test";
import { mountArtworkBackground } from "./artwork-background.ts";

function fixture() {
  const animations = [];
  class Element {
    attributes = new Set();
    children = [];
    style = { setProperty() {} };
    setAttribute(name) {
      this.attributes.add(name);
    }
    removeAttribute(name) {
      this.attributes.delete(name);
    }
    toggleAttribute(name, value) {
      if (value) this.setAttribute(name);
      else this.removeAttribute(name);
    }
    append(...children) {
      for (const child of children) {
        this.children = this.children.filter((element) => element !== child);
        this.children.push(child);
      }
    }
    prepend(child) {
      this.children.unshift(child);
    }
    getAnimations() {
      const { promise, resolve, reject } = Promise.withResolvers();
      const animation = { finished: promise, finish: resolve, cancel: reject };
      animations.push(animation);
      return [animation];
    }
    remove() {}
  }
  const main = new Element();
  main.ownerDocument = { createElement: () => new Element() };
  const background = mountArtworkBackground(main);
  return { background, layer: main.children[0], animations };
}

const palette = (r, g, b) =>
  new Uint8ClampedArray([r, g, b, 255, r, g, b, 255, r, g, b, 255, r, g, b, 255]);

test("the background runs only while playback is enabled", () => {
  const { background, layer } = fixture();
  assert.equal(layer.attributes.has("data-playing"), false);
  background.setPlaying(true);
  assert.equal(layer.attributes.has("data-playing"), true);
  background.setPlaying(false);
  background.setArtwork(palette(255, 0, 0), 2);
  assert.equal(layer.attributes.has("data-playing"), false);
  background.dispose();
});

test("a cancelled fade advances to the latest artwork, and disposal stops pending changes", async () => {
  const { background, layer, animations } = fixture();
  background.setArtwork(palette(255, 0, 0), 2);
  background.setArtwork(palette(0, 255, 0), 2);
  background.setArtwork(palette(0, 0, 255), 2);
  animations[0].cancel();
  await Promise.resolve();
  assert.equal(animations.length, 2);
  assert.match(layer.children.at(-1).style.backgroundImage, /rgb\(0 0 255\)/);
  background.setArtwork(palette(255, 255, 0), 2);
  background.dispose();
  await Promise.resolve();
  assert.equal(animations.length, 2);
});
