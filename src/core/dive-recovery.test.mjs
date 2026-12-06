import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import ts from "typescript";
import { DiveEmptyResult, DivePendingRetry, canPrepareDive } from "./playback-queue.ts";

// Exercise the real main.ts coordinator with controlled IPC promises, without a DOM.
function coordinator(append, options = {}) {
  const source = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
  const prepare = source.slice(
    source.indexOf("  const prepareDiveTrack ="),
    source.indexOf("  const startRadioSession ="),
  );
  const invalidateMatch = source.match(
    /  const invalidateDivePending = \(clearLoading = false\): void => \{[\s\S]*?\n  \};/,
  );
  const recovered = source.match(
    /const unlistenDiveRecovered = onDiveRecovered\(\(\) => \{([\s\S]*?)\n  \}\);/,
  );
  const playbackQueueUpdated = source.match(
    /const unlistenPlaybackQueue = onPlaybackQueueUpdated\(\(state\) => \{([\s\S]*?)\n  \}\);/,
  );
  assert.ok(prepare && invalidateMatch && recovered && playbackQueueUpdated);
  const body = ts.transpile(
    `
    let activePlaySeq = 1, loggedPlaySeq = 1, diveRequest = 0;
    let diveEnabled = true, diveTrackPending = false, diveTrackAutoplay = false;
    let pendingNavigationId = null, pendingSkip = null, managedDivePreload = null;
    let currentTrack = { id: "track", title: "Track", artist: "Artist" };
    let queue = [currentTrack], queueIndex = 0, isPlaying = true;
    let prefetchedForIndex = -1, prefetchedTarget = "";
    let playbackState = { revision: 1, entries: [{ id: "entry", origin: "manual", track: currentTrack }], current_index: 0, exclusions: [] };
    const MAX_DIVE_CONTEXT_RETRIES = 2;
    let diveContextRetries = 0;
    let diveContextRetryKey = "";
    const diveEmptyResult = new DiveEmptyResult(), divePendingRetry = new DivePendingRetry();
    ${invalidateMatch[0]}
    const diveSeedReady = Promise.resolve(true);
    const playbackFeedback = Promise.resolve();
    const loadingCalls = [];
    const dive = {
      setDiveLoading(value) { loadingCalls.push(value); },
      markDiveTrack() {},
      showQueueNotification() {},
    };
    const player = { diveAppendToPlaybackQueue() {} };
    const queueExecutor = { appendDive: (...args) => append(diveTrackAutoplay, ...args) };
    const entryIdAt = (idx) => playbackState.entries[idx]?.id ?? null;
    const nextIndex = () => {
      for (let i = queueIndex + 1; i < queue.length; i += 1) {
        if (queue[i]?.playable !== false) return i;
      }
      return -1;
    };
    const applyConfirmedState = (state) => {
      if (state.revision < playbackState.revision) return;
      playbackState = state;
      queue = state.entries.map((entry) => entry.track);
      queueIndex = state.current_index ?? -1;
      currentTrack = queueIndex >= 0 ? (queue[queueIndex] ?? null) : null;
    };
    const preservesNavigationIndices = () => true;
    const renderDiveQueue = () => {};
    const syncDiveQueue = () => {};
    const prefetchNext = () => {};
    const saveSession = () => {};
    const playNext = () => {};
    let isRadioQueue = false;
    const diveDebug = () => {}, recordPlaybackTiming = () => {};
    const indexForEntryIdInState = (state, id) => state.entries.findIndex((e) => e.id === id);
    const onQueueUpdated = (state) => { ${playbackQueueUpdated[1]} };
    ${prepare}
    return {
      prepare: (autoplay = false) => prepareDiveTrack(autoplay, !autoplay),
      recover: () => { ${recovered[1]} },
      queueUpdate: (state) => onQueueUpdated(state),
      invalidate: (clearLoading = true) => invalidateDivePending(clearLoading),
      skipToLastEntry: (entry) => {
        // Mirrors playAtIndex moving to a tail entry without future tracks.
        invalidateDivePending(true);
        activePlaySeq += 1;
        playbackState = {
          revision: playbackState.revision + 1,
          entries: [...playbackState.entries, entry],
          current_index: playbackState.entries.length,
          exclusions: [],
        };
        queue = playbackState.entries.map((item) => item.track);
        queueIndex = playbackState.current_index;
        currentTrack = entry.track;
        prepareDiveTrack(false, true);
      },
      clearQueueKeepingAnchor: () => {
        invalidateDivePending(true);
        activePlaySeq += 1;
        playbackState = {
          revision: playbackState.revision + 1,
          entries: [],
          current_index: null,
          exclusions: [],
        };
        queue = [];
        queueIndex = -1;
        currentTrack = null;
      },
      suppressed: () => diveEmptyResult.has(entryIdAt(queueIndex), activePlaySeq),
      isPending: () => diveTrackPending,
      loadingCalls: () => loadingCalls,
    };
  `,
    { target: ts.ScriptTarget.ES2022 },
  );
  return new Function(
    "append",
    "DiveEmptyResult",
    "DivePendingRetry",
    "canPrepareDive",
    "options",
    body,
  )(append, DiveEmptyResult, DivePendingRetry, canPrepareDive, options);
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

test("skipping to the last track during a pending request resets pending state and prevents stale completion from clearing the newer request", async () => {
  const resolvers = [];
  const requestedIds = [];
  const dive = coordinator((_autoplay, confirmedEntryId) => {
    requestedIds.push(confirmedEntryId);
    return new Promise((resolve) => {
      resolvers.push(resolve);
    });
  });

  dive.prepare();
  await flush();
  assert.deepEqual(requestedIds, ["entry"]);
  assert.equal(dive.isPending(), true);

  // Rapid skip to a tail track while request 1 is still pending.
  const nextTrack = { id: "track-2", title: "Track 2", artist: "Artist 2", duration_ms: 1000 };
  dive.skipToLastEntry({ id: "entry-2", origin: "dive", track: nextTrack });
  await flush();
  assert.deepEqual(requestedIds, ["entry", "entry-2"]);
  assert.equal(dive.isPending(), true);

  // Stale request 1 resolves late: it must not clear request 2's pending flag.
  resolvers[0](empty);
  await flush();
  assert.equal(dive.isPending(), true);

  // Request 2 resolves: pending clears cleanly and queue has no suppression leak.
  resolvers[1](empty);
  await flush();
  assert.equal(dive.isPending(), false);
  assert.equal(dive.suppressed(), true);
});

test("context_changed failure retries automatically up to the bounded limit without requiring recovery event", async () => {
  let calls = 0;
  const dive = coordinator(async () => {
    calls += 1;
    return { invoked: true, after: null, failure: { type: "context_changed" } };
  });

  dive.prepare();
  await flush();
  // Initial call + MAX_DIVE_CONTEXT_RETRIES (2) = 3 bounded attempts.
  assert.equal(calls, 3);
  assert.equal(dive.isPending(), false);
});

test("queue-clear invalidation unlocks subsequent Dive playback without hanging on stale request", async () => {
  let resolveFirst;
  const calls = [];
  const dive = coordinator((_autoplay, confirmedEntryId) => {
    calls.push(confirmedEntryId);
    if (calls.length === 1) {
      return new Promise((resolve) => {
        resolveFirst = resolve;
      });
    }
    return Promise.resolve(empty);
  });

  dive.prepare();
  await flush();
  dive.clearQueueKeepingAnchor();
  dive.prepare(true);
  await flush();
  assert.deepEqual(calls, ["entry", null]);
  resolveFirst(empty);
  await flush();
  assert.equal(dive.isPending(), false);
});

test("playback:queue removal leaving no upcoming tracks automatically resumes append", async () => {
  let calls = 0;
  const dive = coordinator(async () => {
    calls += 1;
    return empty;
  });

  dive.queueUpdate({
    revision: 2,
    entries: [
      { id: "entry", origin: "manual", track: { id: "track", title: "Track", artist: "Artist" } },
    ],
    current_index: 0,
    exclusions: [],
  });
  await flush();
  assert.equal(calls, 1);
});

test("all main.ts Dive invalidation sites reset diveTrackPending instead of bumping bare diveRequest", () => {
  const source = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
  const bareIncrements = [...source.matchAll(/diveRequest \+= 1;/g)];
  assert.equal(
    bareIncrements.length,
    1,
    "only invalidateDivePending may increment diveRequest directly",
  );
});
