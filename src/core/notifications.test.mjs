import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

globalThis.document ??= { documentElement: { lang: "en" } };

async function loadModule(entryPoint) {
  const result = await build({
    entryPoints: [entryPoint],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
  });
  return import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
  );
}

const { NotificationController } = await loadModule("src/core/notifications.ts");
const { getActionNotification, getActionTooltip, volumeIconName } =
  await loadModule("src/core/actions.ts");

function createController(reducedMotion = false) {
  const states = [];
  const controller = new NotificationController({
    prefersReducedMotion: () => reducedMotion,
    onChange: (state) => states.push(state ? { ...state } : null),
  });
  return { controller, states };
}

test("action metadata provides consistent tooltips, shortcuts, icons, and volume thresholds", () => {
  const playTip = getActionTooltip("play");
  assert.equal(playTip.shortcuts, "Space K");
  assert.equal(getActionNotification("play")?.icon, "play");

  assert.equal(volumeIconName(0, false), "volume_mute");
  assert.equal(volumeIconName(0.49, false), "volume");
  assert.equal(volumeIconName(0.5, false), "volume_max");
  assert.equal(volumeIconName(0.8, true), "volume_mute");

  const likeOn = getActionNotification("like", { active: true });
  assert.equal(likeOn?.icon, "heart_filled");
  assert.equal(likeOn?.tone, "success");

  const dislikeOn = getActionNotification("dislike", { active: true });
  assert.equal(dislikeOn?.icon, "broken_heart_filled");
  assert.equal(dislikeOn?.tone, "error");

  for (const id of ["play", "pause", "like", "dislike", "shuffle", "seekForward"]) {
    assert.equal(getActionNotification(id, { error: true })?.tone, "error");
  }
});

test("continuous volume notifications merge in place without restarting text animation", () => {
  const { controller, states } = createController(false);
  controller.show(getActionNotification("volume", { volume: 0.4, muted: false }));
  controller.show(getActionNotification("volume", { volume: 0.55, muted: false }));
  controller.show(getActionNotification("volume", { volume: 0.8, muted: false }));

  assert.equal(states.length, 3);
  assert.equal(states[0]?.continuous, false);
  assert.equal(states[1]?.continuous, true);
  assert.equal(states[2]?.continuous, true);
  assert.equal(states[2]?.icon, "volume_max");
  assert.match(states[2]?.message ?? "", /80%/);
  controller.dispose();
});

test("equivalent repeated notifications are deduplicated", () => {
  const { controller, states } = createController(false);
  const payload = getActionNotification("play");
  controller.show(payload);
  controller.show(payload);

  assert.equal(states.length, 1);
  controller.dispose();
});

test("active error notifications are not replaced by ordinary notifications", () => {
  const { controller, states } = createController(false);
  controller.show(getActionNotification("shuffle", { error: true }));
  controller.show(getActionNotification("volume", { volume: 0.7, muted: false }));
  controller.show(getActionNotification("play"));

  assert.equal(states.length, 1);
  assert.equal(states[0]?.tone, "error");

  controller.show(getActionNotification("diveToggle", { error: true }));
  assert.equal(states.length, 2);
  assert.equal(states[1]?.tone, "error");
  controller.dispose();
});

test("rapid switches between distinct actions update immediately with continuous false", () => {
  const { controller, states } = createController(false);
  controller.show(getActionNotification("play"));
  controller.show(getActionNotification("shuffle"));

  assert.equal(states.length, 2);
  assert.equal(states.at(-1)?.icon, "shuffle");
  assert.equal(states.at(-1)?.visible, true);
  assert.equal(states.at(-1)?.continuous, false);
  controller.dispose();
});

test("accumulates queue additions, removals, and seek offsets", () => {
  const added = createController(false);
  added.controller.notifyAdded(1);
  added.controller.notifyAdded(2);
  assert.match(added.states.at(-1)?.message ?? "", /^\+3\b/);
  assert.equal(added.states.at(-1)?.tone, "success");
  assert.equal(added.states.at(-1)?.continuous, true);
  added.controller.dispose();

  const removed = createController(false);
  removed.controller.notifyRemoved(1);
  removed.controller.notifyRemoved(1);
  assert.match(removed.states.at(-1)?.message ?? "", /^-2\b/);
  assert.equal(removed.states.at(-1)?.tone, "error");
  assert.equal(removed.states.at(-1)?.continuous, true);
  removed.controller.dispose();

  const seek = createController(false);
  seek.controller.notifySeek(5000, 65000);
  seek.controller.notifySeek(5000, 70000);
  assert.match(seek.states.at(-1)?.message ?? "", /\+10.*1:10/);
  assert.equal(seek.states.at(-1)?.icon, "next");
  assert.equal(seek.states.at(-1)?.continuous, true);
  seek.controller.dispose();
});

test("dispose clears active state and pending timers", () => {
  const { controller, states } = createController(false);
  controller.show(getActionNotification("queueClear"));
  assert.equal(controller.isActive(), true);
  controller.dispose();
  assert.equal(controller.isActive(), false);
  assert.equal(states.at(-1), null);
});
