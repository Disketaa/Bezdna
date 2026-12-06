import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

// oxlint-disable-next-line typescript/no-extraneous-class -- minimal DOM HTMLElement stub for Node tests
globalThis.HTMLElement = class {};
globalThis.customElements = { get: () => true };
globalThis.document = { documentElement: {}, createElement: () => ({ innerHTML: "" }) };
globalThis.localStorage = { getItem: () => "ru" };

const result = await build({
  entryPoints: ["src/views/search-view.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  plugins: [
    {
      name: "stub-imports",
      setup(pluginBuild) {
        pluginBuild.onResolve({ filter: /^\.\.\/|^\.\/search-view\.css$/ }, (args) => {
          if (args.path === "../core/i18n" || args.importer.endsWith("i18n.ts")) return;
          return { path: args.path, namespace: "stub" };
        });
        pluginBuild.onLoad({ filter: /.*/, namespace: "stub" }, ({ path }) => ({
          contents:
            path.includes("component") && path.endsWith("/component")
              ? "export class Component extends HTMLElement {}"
              : path.includes("ipc")
                ? "export const player = {}; export const listenSearch = () => {};"
                : path.includes("cover")
                  ? "export const getCachedAvatarUrl = () => Promise.resolve(null);"
                  : path.includes("peaks-envelope")
                    ? "export class GlowEnvelopeLoop { setPlaying() {} setPeaks() {} stop() {} emit() {} } export const applyAmbientGlow = () => {};"
                    : path.includes("scroll-fade")
                      ? "export const syncScrollFade = () => {};"
                      : "export default '';",
          loader: "js",
        }));
      },
    },
  ],
});
const { SearchView } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("artist glow follows loading and playback, not pause or failure", () => {
  const view = new SearchView();
  const classes = new Set();
  const button = { setAttribute() {}, toggleAttribute() {}, querySelector: () => null };
  const hero = {
    classList: { toggle: (name, on) => (on ? classes.add(name) : classes.delete(name)) },
    setAttribute() {},
    querySelector: (selector) => (selector === ".reactive-outline" ? null : button),
  };
  view.querySelector = () => hero;
  view.heroArtist = { id: "artist", name: "Artist" };
  const track = { artist_id: "artist" };
  for (const [playing, loading, expected] of [
    [false, true, true],
    [true, false, true],
    [false, false, false],
  ]) {
    view.setPlaybackState(track, playing, loading);
    assert.equal(classes.has("search-view__artist-hero--playing"), expected);
  }
  view.setPlaybackState({ artist_id: "other" }, true, true);
  assert.equal(classes.size, 0);
  view.setPlaybackState(null, false);
  assert.equal(classes.size, 0);
});

test("loading completion does not replace the artist hero", () => {
  const view = new SearchView();
  const best = {
    firstElementChild: {},
    replaceChildren() {
      assert.fail("hero was replaced");
    },
  };
  view.querySelector = () => best;
  view.heroArtist = { id: "artist" };
  view.renderedHeroKey = `artist:${view.artistTrackMode}:${view.artistShuffle}`;
  view.artistLoading[view.artistTrackMode] = false;
  view.popular = [{ id: "track" }];
  view.renderBest();
});

test("artist pause remains visible while the next track loads", () => {
  const view = new SearchView();
  const attributes = new Map();
  const button = {
    setAttribute: (name, value) => attributes.set(name, value),
    toggleAttribute: (name, enabled) =>
      enabled ? attributes.set(name, "") : attributes.delete(name),
    querySelector: () => null,
  };
  const hero = {
    classList: { toggle() {} },
    setAttribute() {},
    querySelector: (selector) => (selector === ".reactive-outline" ? null : button),
  };
  view.querySelector = () => hero;
  view.heroArtist = { id: "artist", name: "Artist" };
  view.setPlaybackState({ artist_id: "artist" }, true, true);
  assert.equal(attributes.get("label"), "Пауза: Artist");
  assert.equal(attributes.has("toggled"), true);
  view.setPlaybackState({ artist_id: "artist" }, false, false);
  assert.equal(attributes.get("label"), "Играть: Artist");
  assert.equal(attributes.has("toggled"), false);
});

test("artist queue uses the selected loaded tracks", () => {
  const view = new SearchView();
  view.artistTrackMode = "recent";
  view.popular = [{ id: "popular" }];
  view.recent = [{ id: "recent" }, { id: "blocked", playable: false }];
  assert.deepEqual(
    view.selectedArtistQueue(false).map((track) => track.id),
    ["recent"],
  );
  view.artistLoading.recent = true;
  let dispatched = false;
  view.dispatchEvent = () => {
    dispatched = true;
    return true;
  };
  view.enqueueArtistQueue();
  assert.equal(dispatched, false);
});
