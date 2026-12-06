import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

test("vinyl genre updates fade in, clear immediately, and respect reduced motion", async () => {
  // oxlint-disable-next-line typescript/no-extraneous-class -- minimal DOM HTMLElement stub for Node tests
  globalThis.HTMLElement = class {};
  globalThis.customElements = { get: () => true };
  globalThis.document = { createElement: () => ({ innerHTML: "" }) };
  let reduced = false;
  globalThis.window = {
    matchMedia: () => ({
      get matches() {
        return reduced;
      },
    }),
  };
  const result = await build({
    entryPoints: ["src/components/album-cover.ts"],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
    loader: { ".css": "empty", ".svg": "text" },
  });
  const { AlbumCover } = await import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
  );
  const cover = new AlbumCover();
  const attributes = { genre: "rock", year: "2001" };
  cover.getAttribute = (name) => attributes[name] ?? null;
  const animations = [];
  cover.vinylText = {
    textContent: "",
    animate() {
      const animation = {
        cancelled: false,
        cancel() {
          this.cancelled = true;
        },
      };
      animations.push(animation);
      return animation;
    },
  };
  cover.applyGenre();
  assert.match(cover.vinylText.textContent, /ROCK.*2001/);
  assert.equal(animations.length, 1);
  cover.applyGenre();
  assert.equal(animations.length, 1);
  attributes.genre = "";
  cover.applyGenre();
  assert.equal(cover.vinylText.textContent, "");
  assert.equal(animations[0].cancelled, true);
  attributes.genre = "jazz";
  cover.applyGenre();
  assert.equal(animations.length, 2);
  reduced = true;
  attributes.genre = "soul";
  cover.applyGenre();
  assert.equal(animations[1].cancelled, true);
  assert.equal(animations.length, 2);
  assert.match(cover.vinylText.textContent, /SOUL/);
});
