import test from "node:test";
import assert from "node:assert/strict";
import { runPhases, summarize } from "./minimized-benchmark.mjs";

function fixture(maximized = false) {
  const calls = [];
  let minimized = false;
  return {
    calls,
    window: async (action) => {
      calls.push(action);
      if (action === "minimize") minimized = true;
      if (action === "restore" || action === "maximize") minimized = false;
      return { minimized, maximized, playerCount: 1 };
    },
    playback: async () => {},
    sleep: async () => {},
    seconds: 3,
  };
}

test("measures all phases and restores maximized state", async () => {
  const f = fixture(true);
  const phases = await runPhases(f);
  assert.deepEqual(
    phases.map((p) => p.name),
    ["visible", "minimized", "restored"],
  );
  assert.deepEqual(f.calls, [
    "inspect",
    "inspect",
    "minimize",
    "inspect",
    "restore",
    "maximize",
    "inspect",
    "restore",
    "maximize",
  ]);
});

test("restores window when minimized playback fails", async () => {
  const f = fixture();
  f.playback = async (name) => {
    if (name === "minimized") throw new Error("stopped");
  };
  await assert.rejects(runPhases(f), /stopped/);
  assert.equal(f.calls.at(-1), "restore");
});

test("attempts restore even if minimization throws", async () => {
  const f = fixture();
  const original = f.window;
  f.window = async (action) => {
    if (action === "minimize") throw new Error("failed");
    return original(action);
  };
  await assert.rejects(runPhases(f), /failed/);
  assert.equal(f.calls.at(-1), "restore");
});

test("rejects initially minimized window without changing it", async () => {
  const f = fixture();
  f.window = async () => ({ minimized: true });
  await assert.rejects(runPhases(f), /initially be visible/);
});

test("weights overlapping process samples and rejects missing coverage", () => {
  const phase = { startedAt: "2026-01-01T00:00:00.500Z", endedAt: "2026-01-01T00:00:01.500Z" };
  const row = (time, backend, webview) => ({
    type: "sample",
    timestamp_utc: `2026-01-01T00:00:0${time}.000Z`,
    interval_seconds: 1,
    root_present: true,
    cpu_percent: backend + webview,
    processes: [
      { name: "bezdna.exe", cpu_percent: backend },
      { name: "msedgewebview2.exe", cpu_percent: webview },
    ],
  });
  const rows = [row(1, 2, 4), row(2, 4, 6)];
  const result = summarize(rows, phase);
  assert.equal(result.coveredSeconds, 1);
  assert.equal(result.backendPercent, 3);
  assert.equal(result.webviewPercent, 5);
  assert.equal(result.totalPercent, 8);
  assert.throws(() => summarize(rows.slice(0, 1), phase), /coverage/);
  rows[1].root_present = false;
  assert.throws(() => summarize(rows, phase), /disappeared/);
});
