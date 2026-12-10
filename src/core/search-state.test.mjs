import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/core/search-state.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  plugins: [
    {
      name: "search-ipc",
      setup(plugin) {
        plugin.onResolve({ filter: /^\.\/ipc$/ }, () => ({ path: "ipc", namespace: "mock" }));
        plugin.onLoad({ filter: /.*/, namespace: "mock" }, () => ({
          contents:
            "export const player = globalThis.searchPlayer; export const listenSearch = globalThis.searchListen;",
          loader: "js",
        }));
      },
    },
  ],
});
let listener;
globalThis.searchListen = async (handler) => {
  listener = handler;
  return () => {};
};
globalThis.searchPlayer = {
  searchStream: async () => {},
  searchArtistPopular: async () => [],
  searchArtistRecent: async () => [],
};
const { SearchState } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("artist queue preserves selection, playable filtering and enqueue contract", () => {
  const search = new SearchState();
  search.popular = [{ id: "one" }, { id: "unavailable", playable: false }];
  search.recent = [{ id: "recent" }];
  search.setArtistPreferences("recent", false);
  let detail;
  search.addEventListener("track-select", (event) => {
    detail = event.detail;
  });
  search.playArtistQueue();
  assert.equal(detail.track.id, "recent");
  search.setArtistPreferences("popular", false);
  search.addEventListener("track-enqueue", (event) => {
    detail = event.detail;
  });
  assert.equal(search.enqueueArtistQueue(), true);
  assert.deepEqual(
    detail.tracks.map((track) => track.id),
    ["one"],
  );
});

test("search ignores updates from older requests", async () => {
  const search = new SearchState();
  await search.runSearch("first");
  const first = listener;
  await search.runSearch("second");
  first({ search_id: "1", source: "yandex", items: [{ id: "stale" }], best: null, artists: [] });
  listener({
    search_id: "2",
    source: "yandex",
    items: [{ id: "current" }],
    best: null,
    artists: [],
  });
  assert.deepEqual(
    search.tracks.map((track) => track.id),
    ["current"],
  );
});
