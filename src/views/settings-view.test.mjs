import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

test("settings omit background effects without reading legacy storage", async () => {
  let template;
  globalThis.HTMLElement = class {};
  globalThis.customElements = { get: () => true };
  globalThis.document = {
    createElement: () => (template = { innerHTML: "", content: { cloneNode: () => ({}) } }),
  };
  globalThis.localStorage = {
    getItem() { throw new Error("Unexpected localStorage access"); },
    setItem() { throw new Error("Unexpected localStorage access"); },
    removeItem() { throw new Error("Unexpected localStorage access"); },
  };
  const result = await build({
    entryPoints: ["src/views/settings-view.ts"], bundle: true, write: false, format: "esm", platform: "node",
    loader: { ".css": "empty" },
  });
  const { SettingsView } = await import(`data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`);
  assert.doesNotMatch(template.innerHTML, /ui-lowfx|Reduced background effects|>Optimization</i);
  for (const id of ["audio-norm-toggle", "audio-clip-toggle", "yandex-connect", "listenbrainz-token"]) {
    assert.match(template.innerHTML, new RegExp(`id="${id}"`));
  }
  const view = new SettingsView();
  view.appendChild = () => {};
  view.querySelector = () => null;
  view.querySelectorAll = () => [];
  view.refresh = async () => {};
  assert.doesNotThrow(() => view.render());
});
