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
  assert.match(template.innerHTML, /id="dive-russian-rotor"[^>]*disabled/);
  assert.match(template.innerHTML, /Warning: enabling may change your Yandex account's last wave/);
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

test("experimental rotor serializes saves and ignores overlapping refreshes", async () => {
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
          if (command === "dive_get_config" || command === "dive_set_experimental_russian_rotor") {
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
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}#rotor`
  );
  const listeners = {};
  const input = {
    checked: false,
    disabled: true,
    id: "dive-russian-rotor",
    addEventListener: (name, handler) => {
      listeners[name] = handler;
    },
    closest: () => null,
  };
  const view = new SettingsView();
  view.classList = { toggle() {} };
  view.appendChild = () => {};
  view.querySelector = (selector) => (selector === "#dive-russian-rotor" ? input : null);
  view.querySelectorAll = () => [];
  view.render();
  const config = (enabled) => ({
    experimental_russian_rotor: enabled,
    popularity_preset: "balanced",
  });
  const flush = async () => {
    for (let i = 0; i < 8; i++) await Promise.resolve();
  };
  requests.shift().resolve(config(false));
  await flush();
  assert.equal(input.disabled, false);

  void view.refresh();
  const oldRefresh = requests.shift();
  input.checked = true;
  listeners.change();
  const save = requests.shift();
  assert.equal(save.command, "dive_set_experimental_russian_rotor");
  assert.deepEqual(save.args, { enabled: true });
  assert.equal(input.disabled, true);
  void view.refresh();
  const pendingRefresh = requests.shift();
  pendingRefresh.resolve(config(false));
  await flush();
  assert.equal(input.disabled, true);
  input.checked = true;
  listeners.change();
  assert.equal(requests.length, 0);
  save.resolve(config(true));
  await flush();
  assert.equal(input.checked, true);
  assert.equal(input.disabled, false);
  oldRefresh.resolve(config(false));
  await flush();
  assert.equal(input.checked, true);

  const originalError = console.error;
  const errors = [];
  console.error = (...args) => errors.push(args);
  try {
    input.checked = false;
    listeners.change();
    const failedSave = requests.shift();
    failedSave.reject(new Error("persistence failed"));
    await flush();
    assert.equal(input.checked, true);
    assert.equal(input.disabled, false);
    assert.equal(errors.length, 1);
  } finally {
    console.error = originalError;
  }
});
