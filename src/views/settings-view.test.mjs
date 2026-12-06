import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

test("settings omit background effects without reading legacy storage", async () => {
  let template;
  // oxlint-disable-next-line typescript/no-extraneous-class -- minimal DOM HTMLElement stub for Node tests
  globalThis.HTMLElement = class {};
  globalThis.customElements = { get: () => true };
  globalThis.document = {
    documentElement: {},
    body: { append() {} },
    addEventListener() {},
    createElement: (name) =>
      name === "template"
        ? (template = { innerHTML: "", content: { cloneNode: () => ({}) } })
        : { setAttribute() {} },
  };
  globalThis.window = { addEventListener() {} };
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() {}
  };
  globalThis.localStorage = {
    getItem() {
      throw new Error("Unexpected localStorage access");
    },
    setItem() {
      throw new Error("Unexpected localStorage access");
    },
    removeItem() {
      throw new Error("Unexpected localStorage access");
    },
  };
  const result = await build({
    entryPoints: ["src/views/settings-view.ts"],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
    loader: { ".css": "empty", ".svg": "dataurl" },
  });
  const { SettingsView } = await import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
  );
  assert.doesNotMatch(template.innerHTML, /ui-lowfx|Reduced background effects|>Optimization</i);
  assert.doesNotMatch(template.innerHTML, /id="dive-russian-rotor"/);
  assert.doesNotMatch(
    template.innerHTML,
    /Warning: enabling may change your Yandex account's last wave/,
  );
  for (const id of [
    "audio-norm-toggle",
    "audio-clip-toggle",
    "yandex-action",
    "listenbrainz-action",
  ]) {
    assert.match(template.innerHTML, new RegExp(`id="${id}"`));
  }
  for (const key of [
    "language_affinity_preset",
    "popularity_preset",
    "genre_affinity_preset",
    "discovery_preset",
  ]) {
    assert.equal(
      (template.innerHTML.match(new RegExp(`data-dive-key="${key}"`, "g")) ?? []).length,
      1,
    );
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

test("dive popularity preset persists changes and disables control while saving", async () => {
  // oxlint-disable-next-line typescript/no-extraneous-class -- minimal DOM HTMLElement stub for Node tests
  globalThis.HTMLElement = class {};
  globalThis.customElements = { get: () => true };
  globalThis.document = {
    documentElement: {},
    body: { append() {} },
    addEventListener() {},
    createElement: (name) =>
      name === "template"
        ? { innerHTML: "", content: { cloneNode: () => ({}) } }
        : { setAttribute() {} },
  };
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() {}
  };
  globalThis.localStorage = { getItem: () => null, setItem() {} };
  const requests = [];
  globalThis.window = {
    addEventListener() {},
    __TAURI__: {
      core: {
        invoke(command, args) {
          if (command === "dive_get_config" || command === "dive_set_popularity_preset") {
            return new Promise((resolve, reject) =>
              requests.push({ command, args, resolve, reject }),
            );
          }
          return Promise.reject(new Error("unavailable"));
        },
      },
    },
  };
  const result = await build({
    entryPoints: ["src/views/settings-view.ts"],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
    loader: { ".css": "empty", ".svg": "dataurl" },
  });
  const { SettingsView } = await import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}#popularity`
  );
  const listeners = {};
  const valueEl = { textContent: "" };
  const button = {
    disabled: true,
    addEventListener: (name, handler) => {
      listeners[name] = handler;
    },
    querySelector: () => valueEl,
    setAttribute() {},
  };
  const view = new SettingsView();
  view.classList = { toggle() {} };
  view.appendChild = () => {};
  view.querySelector = () => null;
  view.querySelectorAll = (selector) =>
    selector === 'button[data-dive-key="popularity_preset"]' ? [button] : [];
  view.render();
  view.setDiveState(true, true);
  const config = (popularity_preset) => ({
    experimental_russian_rotor: true,
    popularity_preset,
    genre_affinity_preset: "balanced",
    discovery_preset: "balanced",
    language_affinity_preset: "source_language",
  });
  const flush = async () => {
    for (let i = 0; i < 8; i++) await Promise.resolve();
  };
  requests.shift().resolve(config("balanced"));
  await flush();
  assert.equal(button.disabled, false);
  assert.equal(valueEl.textContent, "Balanced");

  listeners.click();
  const save = requests.shift();
  assert.equal(save.command, "dive_set_popularity_preset");
  assert.deepEqual(save.args, { preset: "popular" });
  assert.equal(button.disabled, true);
  save.resolve(config("popular"));
  await flush();
  assert.equal(button.disabled, false);
  assert.equal(valueEl.textContent, "Popular");

  listeners.click();
  const failedSave = requests.shift();
  assert.equal(failedSave.command, "dive_set_popularity_preset");
  assert.equal(button.disabled, true);
  failedSave.reject(new Error("persistence failed"));
  await flush();
  assert.equal(button.disabled, false);
  assert.equal(valueEl.textContent, "Popular");
});
