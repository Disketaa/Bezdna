import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

test("settings omit background effects without reading legacy storage", async () => {
  let template;
  globalThis.HTMLElement = class {};
  globalThis.customElements = { get: () => true };
  globalThis.document = {
    documentElement: {},
    body: { append() {} }, addEventListener() {},
    createElement: (name) => name === "template"
      ? (template = { innerHTML: "", content: { cloneNode: () => ({}) } })
      : { setAttribute() {} },
  };
  globalThis.window = { addEventListener() {} };
  globalThis.MutationObserver = class { observe() {} disconnect() {} };
  globalThis.localStorage = {
    getItem() { throw new Error("Unexpected localStorage access"); },
    setItem() { throw new Error("Unexpected localStorage access"); },
    removeItem() { throw new Error("Unexpected localStorage access"); },
  };
  const result = await build({
    entryPoints: ["src/views/settings-view.ts"], bundle: true, write: false, format: "esm", platform: "node",
    loader: { ".css": "empty", ".svg": "dataurl" },
  });
  const { SettingsView } = await import(`data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`);
  assert.doesNotMatch(template.innerHTML, /ui-lowfx|Reduced background effects|>Optimization</i);
  for (const id of ["audio-norm-toggle", "audio-clip-toggle", "yandex-action", "listenbrainz-action"]) {
    assert.match(template.innerHTML, new RegExp(`id="${id}"`));
  }
  for (const key of ["language_affinity_preset", "popularity_preset", "genre_affinity_preset", "discovery_preset"]) {
    assert.equal((template.innerHTML.match(new RegExp(`data-dive-key="${key}"`, "g")) ?? []).length, 1);
  }
  assert.equal((template.innerHTML.match(/data-enabled-by="general-dive"/g) ?? []).length, 4);
  const view = new SettingsView();
  view.classList = { toggle() {} };
  view.appendChild = () => {};
  view.querySelector = () => null;
  view.querySelectorAll = () => [];
  view.refresh = async () => {};
  assert.doesNotThrow(() => view.render());
});
