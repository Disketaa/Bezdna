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
const { TrackFeedbackState, FeedbackRevisions, VolumeState, coalesceVolumeRequests } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("feedback states remain mutually exclusive", () => {
  const state = new TrackFeedbackState();
  const changes = [];
  state.addEventListener("change", () =>
    changes.push([state.hasAttribute("liked"), state.hasAttribute("disliked")]),
  );
  state.setLiked(true);
  state.setDisliked(true);
  assert.equal(state.hasAttribute("liked"), false);
  assert.equal(state.hasAttribute("disliked"), true);
  state.setLiked(true);
  assert.equal(state.hasAttribute("liked"), true);
  assert.equal(state.hasAttribute("disliked"), false);
  state.setLiked(true);
  assert.deepEqual(changes, [
    [true, false],
    [false, true],
    [true, false],
  ]);
});

test("feedback requests retain action order and reject stale responses per track", async () => {
  const revisions = new FeedbackRevisions();
  const calls = [];
  let finishFirst;
  const firstRevision = revisions.advance("track");
  const first = revisions.submit("track", () => {
    calls.push("like");
    return new Promise((resolve) => (finishFirst = resolve));
  });
  const secondRevision = revisions.advance("track");
  const second = revisions.submit("track", async () => {
    calls.push("unlike");
    return "none";
  });
  const otherRevision = revisions.advance("other");
  await Promise.resolve();
  assert.deepEqual(calls, ["like"]);
  assert.equal(revisions.isCurrent("track", firstRevision), false);
  assert.equal(revisions.isCurrent("other", otherRevision), true);
  finishFirst("liked");
  assert.equal(await first, "liked");
  assert.equal(await second, "none");
  assert.deepEqual(calls, ["like", "unlike"]);
  assert.equal(revisions.isCurrent("track", secondRevision), true);
});

test("failed feedback requests do not block later actions", async () => {
  const revisions = new FeedbackRevisions();
  const first = revisions.submit("track", async () => {
    throw new Error("failed");
  });
  const second = revisions.submit("track", async () => "saved");
  await assert.rejects(first, /failed/);
  assert.equal(await second, "saved");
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

test("volume requests send immediately and coalesce intermediate pending values", async () => {
  const calls = [];
  const completions = [];
  const send = coalesceVolumeRequests((value) => {
    calls.push(value);
    return new Promise((resolve) => completions.push(resolve));
  });
  send(0.1);
  send(0.3);
  send(1);
  assert.deepEqual(calls, [0.1]);
  completions.shift()();
  await Promise.resolve();
  assert.deepEqual(calls, [0.1, 1]);
  send(0);
  completions.shift()();
  await Promise.resolve();
  assert.deepEqual(calls, [0.1, 1, 0]);
  completions.shift()();
  await Promise.resolve();
});
