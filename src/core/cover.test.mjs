import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";
import { fileURLToPath } from "node:url";

const bundle = await build({
  entryPoints: [fileURLToPath(new URL("./cover.ts", import.meta.url))],
  bundle: true,
  write: false,
  platform: "node",
  format: "esm",
  plugins: [
    {
      name: "stubs",
      setup(pluginBuild) {
        pluginBuild.onResolve({ filter: /^\.\/(ipc|averagecolor)$/ }, (args) => ({
          path: args.path,
          namespace: "stub",
        }));
        pluginBuild.onLoad({ filter: /.*/, namespace: "stub" }, (args) => ({
          contents: args.path.endsWith("ipc")
            ? "export const player = globalThis.coverTestPlayer"
            : "export const getCoverAccentHex = () => null",
          loader: "js",
        }));
      },
    },
  ],
});
const requests = [];
globalThis.coverTestPlayer = {
  fetchImage: async (url) => {
    requests.push(url);
    if (url.endsWith("1000x1000")) throw new Error("unavailable");
    return new ArrayBuffer(1);
  },
};
const { coverUrlForTrack, fetchCoverBytes } = await import(
  `data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].text).toString("base64")}`
);

test("large Yandex cover uses high resolution without changing thumbnails", () => {
  const track = {
    id: "ym:1",
    thumbnail_url: "https://music-avatars.music.yandex.net/get-music-content/test/200x200",
  };
  assert.equal(coverUrlForTrack(track), track.thumbnail_url);
  assert.equal(
    coverUrlForTrack(track, "large"),
    "https://music-avatars.music.yandex.net/get-music-content/test/1000x1000",
  );
  assert.equal(
    coverUrlForTrack({ ...track, thumbnail_url: "https://example.com/200x200" }, "large"),
    "https://example.com/200x200",
  );
});

test("large cover has a separate cache and falls back to the original", async () => {
  const track = {
    id: "ym:2",
    thumbnail_url: "https://avatars.yandex.net/get-music-content/test/200x200",
  };
  requests.length = 0;
  await fetchCoverBytes(track);
  await fetchCoverBytes(track, "large");
  assert.deepEqual(requests, [
    track.thumbnail_url,
    "https://avatars.yandex.net/get-music-content/test/1000x1000",
    track.thumbnail_url,
  ]);
});
