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
const { getActionNotification, getActionTooltip } = await loadModule("src/core/actions.ts");

function createController(reducedMotion = false) {
  const states = [];
  const controller = new NotificationController({
    prefersReducedMotion: () => reducedMotion,
    onChange: (state) => states.push(state ? { ...state } : null),
  });
  return { controller, states };
}

test("action metadata provides consistent tooltips, shortcuts, icons, and tones", () => {
  const playTip = getActionTooltip("play");
  assert.equal(playTip.shortcuts, "Space K");
  assert.equal(getActionNotification("play")?.icon, "play");

  const likeOn = getActionNotification("like", { active: true });
  assert.equal(likeOn?.icon, "heart_filled");
  assert.equal(likeOn?.tone, "success");

  const dislikeOn = getActionNotification("dislike", { active: true });
  assert.equal(dislikeOn?.icon, "broken_heart_filled");
  assert.equal(dislikeOn?.tone, "error");

  const shuffleFail = getActionNotification("shuffle", { error: true });
  assert.equal(shuffleFail?.tone, "error");
});

test("continuous volume notifications update in place without switching", () => {
  const { controller, states } = createController(false);
  controller.show(getActionNotification("volume", { volume: 0.4, muted: false }));
  controller.show(getActionNotification("volume", { volume: 0.65, muted: false }));
  controller.show(getActionNotification("volume", { volume: 0.8, muted: false }));

  assert.equal(states.length, 3);
  assert.equal(
    states.some((s) => s?.switching),
    false,
  );
  assert.equal(states.at(-1)?.icon, "volume_max");
  assert.match(states.at(-1)?.message ?? "", /80%/);
  controller.dispose();
});

test("repeated equivalent notifications do not trigger switching", () => {
  const { controller, states } = createController(false);
  const payload = getActionNotification("play");
  controller.show(payload);
  controller.show(payload);

  assert.equal(states.length, 2);
  assert.equal(
    states.every((s) => s?.switching === false),
    true,
  );
  controller.dispose();
});

test("rapid switches update immediately without entering switching animation", () => {
  const { controller, states } = createController(false);
  controller.show(getActionNotification("play"));
  controller.show(getActionNotification("shuffle"));

  assert.equal(
    states.some((s) => s?.switching === true),
    false,
  );
  assert.equal(states.at(-1)?.icon, "shuffle");
  assert.equal(states.at(-1)?.visible, true);
  assert.equal(states.at(-1)?.switching, false);
  controller.dispose();
});

test("accumulates queue additions, removals, and seek offsets", () => {
  const added = createController(false);
  added.controller.notifyAdded(1);
  added.controller.notifyAdded(2);
  assert.match(added.states.at(-1)?.message ?? "", /^\+3\b/);
  assert.equal(added.states.at(-1)?.tone, "success");
  added.controller.dispose();

  const removed = createController(false);
  removed.controller.notifyRemoved(1);
  removed.controller.notifyRemoved(1);
  assert.match(removed.states.at(-1)?.message ?? "", /^-2\b/);
  assert.equal(removed.states.at(-1)?.tone, "error");
  removed.controller.dispose();

  const seek = createController(false);
  seek.controller.notifySeek(5000, 65000);
  seek.controller.notifySeek(5000, 70000);
  assert.match(seek.states.at(-1)?.message ?? "", /\+10.*1:10/);
  assert.equal(seek.states.at(-1)?.icon, "next");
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
