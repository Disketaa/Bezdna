import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/core/playback-controls.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
});
const { TrackFeedbackState, VolumeState } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("feedback states remain mutually exclusive", () => {
  const state = new TrackFeedbackState();
  state.setLiked(true);
  state.setDisliked(true);
  assert.equal(state.hasAttribute("liked"), false);
  assert.equal(state.hasAttribute("disliked"), true);
  state.setLiked(true);
  assert.equal(state.hasAttribute("liked"), true);
  assert.equal(state.hasAttribute("disliked"), false);
});

test("mute restores the last audible volume and emits the existing contract", () => {
  const state = new VolumeState();
  const changes = [];
  state.addEventListener("volume-toggle", (event) => changes.push(event.detail));
  state.setAttribute("volume", "0.4");
  state.setAttribute("volume", "0");
  state.toggleMute();
  state.toggleMute();
  assert.deepEqual(changes, [
    { muted: false, volume: 0.4 },
    { muted: true, volume: 0 },
  ]);
});
