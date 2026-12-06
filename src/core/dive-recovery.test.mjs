import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import ts from "typescript";
import { DiveEmptyResult, DivePendingRetry, canPrepareDive } from "./playback-queue.ts";

// Exercise the real main.ts coordinator with controlled IPC promises, without a DOM.
function coordinator(append) {
  const source = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
  const prepare = source.slice(
    source.indexOf("  const prepareDiveTrack ="),
    source.indexOf("  const startRadioSession ="),
  );
  const recovered = source.match(
    /const unlistenDiveRecovered = onDiveRecovered\(\(\) => \{([\s\S]*?)\n  \}\);/,
  );
  assert.ok(prepare && recovered);
  const body = ts.transpile(
    `
    let activePlaySeq = 1, loggedPlaySeq = 1, diveRequest = 0;
    let diveEnabled = true, diveTrackPending = false, diveTrackAutoplay = false;
    let pendingNavigationId = null, pendingSkip = null, managedDivePreload = null;
    let currentTrack = { id: "track", title: "Track", artist: "Artist" };
    let queue = [currentTrack], queueIndex = 0, isPlaying = true;
    let playbackState = { revision: 1, entries: [{ id: "entry", track: currentTrack }], current_index: 0 };
    const diveEmptyResult = new DiveEmptyResult(), divePendingRetry = new DivePendingRetry();
    const diveSeedReady = Promise.resolve(true);
    const playbackFeedback = Promise.resolve();
    const dive = { setDiveLoading() {} };
    const player = { diveAppendToPlaybackQueue() {} };
    const queueExecutor = { appendDive: (...args) => append(diveTrackAutoplay, ...args) };
    const entryIdAt = () => "entry", nextIndex = () => -1, diveDebug = () => {}, recordPlaybackTiming = () => {};
    ${prepare}
    return {
      prepare: (autoplay = false) => prepareDiveTrack(autoplay, !autoplay),
      recover: () => { ${recovered[1]} },
      suppressed: () => diveEmptyResult.has("entry", 1),
    };
  `,
    { target: ts.ScriptTarget.ES2022 },
  );
  return new Function("append", "DiveEmptyResult", "DivePendingRetry", "canPrepareDive", body)(
    append,
    DiveEmptyResult,
    DivePendingRetry,
    canPrepareDive,
  );
}

const flush = () => new Promise((resolve) => setImmediate(resolve));
const empty = { invoked: true, after: null };

test("recovery clears an empty result and retries as preload", async () => {
  const calls = [];
  const dive = coordinator(async (autoplay) => {
    calls.push(autoplay);
    return empty;
  });
  dive.prepare();
  await flush();
  assert.equal(dive.suppressed(), true);
  dive.prepare();
  await flush();
  assert.deepEqual(calls, [false]);
  dive.recover();
  await flush();
  assert.deepEqual(calls, [false, false]);
});

test("recovery during a pending empty request retries once without autoplay", async () => {
  let resolveFirst;
  const calls = [];
  const dive = coordinator((autoplay) => {
    calls.push(autoplay);
    return calls.length === 1
      ? new Promise((resolve) => {
          resolveFirst = resolve;
        })
      : Promise.resolve(empty);
  });
  dive.prepare();
  await flush();
  dive.recover();
  dive.recover();
  resolveFirst(empty);
  await flush();
  assert.deepEqual(calls, [false, false]);
});

test("an explicit autoplay request during pending preload remains effective", async () => {
  let resolveFirst;
  const calls = [];
  const dive = coordinator((autoplay) => {
    calls.push(autoplay);
    return calls.length === 1
      ? new Promise((resolve) => {
          resolveFirst = resolve;
        })
      : Promise.resolve(empty);
  });
  dive.prepare();
  await flush();
  dive.recover();
  dive.prepare(true);
  resolveFirst(empty);
  await flush();
  assert.deepEqual(calls, [false, true]);
});

test("a failed read after durable append does not become an empty retry", async () => {
  let resolveFirst;
  let calls = 0;
  const dive = coordinator(() => {
    calls++;
    return new Promise((resolve) => {
      resolveFirst = resolve;
    });
  });
  dive.prepare();
  await flush();
  dive.recover();
  resolveFirst({
    invoked: true,
    after: null,
    failure: {
      type: "durable_entry_needs_reconciliation",
      reservation_id: 7,
      playback_entry_id: "d",
    },
    readError: new Error("offline"),
  });
  await flush();
  assert.equal(calls, 1);
  assert.equal(dive.suppressed(), false);
});
