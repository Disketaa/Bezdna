import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/core/settings-state.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  plugins: [
    {
      name: "settings-ipc",
      setup(plugin) {
        plugin.onResolve({ filter: /^\.\/ipc$/ }, () => ({ path: "ipc", namespace: "mock" }));
        plugin.onLoad({ filter: /.*/, namespace: "mock" }, () => ({
          contents: "export const player = globalThis.settingsPlayer;",
          loader: "js",
        }));
      },
    },
  ],
});
let resolveSave;
globalThis.settingsPlayer = {
  setDivePopularityPreset: () =>
    new Promise((resolve) => {
      resolveSave = resolve;
    }),
};
const storedValues = new Map([
  ["bezdna:appearance-settings", JSON.stringify({ adaptiveColor: false, glint: false })],
]);
globalThis.localStorage = {
  getItem: (key) => storedValues.get(key) ?? null,
  setItem: (key, value) => storedValues.set(key, value),
};
globalThis.document = { documentElement: {} };
const { SettingsState } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("preset updates serialize per setting and keep the confirmed backend value", async () => {
  const state = new SettingsState();
  const save = state.setPreset("popularity_preset", "popular");
  assert.equal(state.isPresetPending("popularity_preset"), true);
  assert.equal(await state.setPreset("popularity_preset", "niche"), false);
  resolveSave({ popularity_preset: "popular" });
  assert.equal(await save, true);
  assert.equal(state.diveConfig.popularity_preset, "popular");
  assert.equal(state.isPresetPending("popularity_preset"), false);
});

test("settings search keeps translated matching available without a view", () => {
  const state = new SettingsState();
  state.searchSettings("normalization");
  assert.ok(
    state.matchingSections.some((section) =>
      section.fields.some((field) => field.key === "normalization_enabled"),
    ),
  );
});

test("removed appearance settings remain untouched for future migration", () => {
  const legacy = storedValues.get("bezdna:appearance-settings");
  const state = new SettingsState();
  assert.equal(storedValues.get("bezdna:appearance-settings"), legacy);
  assert.ok(state);
});
