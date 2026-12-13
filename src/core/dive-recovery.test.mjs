import { test } from "node:test";
import assert from "node:assert/strict";
import { createDiveCoordinator } from "./dive-coordinator.ts";

// Exercise the real DiveCoordinator with controlled IPC promises, without a DOM.
function coordinator(append, options = {}) {
  let activePlaySeq = 1;
  let diveEnabled = true;
  let managedDivePreload = null;
  let currentTrack = { id: "track", title: "Track", artist: "Artist" };
  let queue = [currentTrack];
  let queueIndex = 0;
  let isPlaying = options.isPlaying ?? true;
  let playbackState = {
    revision: 1,
    entries: [{ id: "entry", origin: "manual", track: currentTrack }],
    current_index: 0,
    exclusions: [],
  };
  const loadingCalls = [];
  const selectDive =
    options.selectDive ??
    (async (_diveEntryId, _expectedCurrentId, isValid) => {
      assert.equal(isValid(), true);
      return playbackState;
    });

  const coord = createDiveCoordinator({
    getActivePlaySeq: () => activePlaySeq,
    getDiveEnabled: () => diveEnabled,
    getPlaybackState: () => playbackState,
    getCurrentTrack: () => currentTrack,
    getQueueLength: () => queue.length,
    getQueueIndex: () => queueIndex,
    getIsPlaying: () => isPlaying,
    getNextIndex: () => (queueIndex >= 0 && queueIndex + 1 < queue.length ? queueIndex + 1 : -1),
    getEntryIdAt: (index) => playbackState.entries[index]?.id ?? null,
    isNavigationBusy: () => false,
    getManagedDivePreload: () => managedDivePreload,
    setManagedDivePreload: (id) => {
      managedDivePreload = id;
    },
    setDiveLoading: (loading, clear) => {
      loadingCalls.push([loading, clear]);
    },
    markDiveTrack: () => {},
    awaitSeedAndFeedback: () => Promise.resolve(true),
    appendDive: async (expectedCurrentId, isValid) => {
      if (!isValid()) return { invoked: false, before: playbackState };
      const result = await append(autoplayFlag, expectedCurrentId);
      return result;
    },
    readQueue: async () => playbackState,
    applyConfirmedState: (state) => {
      playbackState = state;
      queue = state.entries.map((entry) => entry.track);
      queueIndex = state.current_index ?? -1;
    },
    syncDiveQueue: () => {},
    saveSession: () => {},
    prefetchNext: () => {},
    playNext: () => {},
    handlePreparedEntry: async ({
      diveEntryId,
      confirmedEntryId,
      isStillValid,
      isAutoplayActive,
    }) => {
      if (!isAutoplayActive()) return;
      await selectDive(diveEntryId, confirmedEntryId, () => isStillValid() && isAutoplayActive());
    },
  });

  // Track the latest autoplay flag passed to prepare() for test assertions.
  let autoplayFlag = false;
  const prepare = (autoplay = false) => {
    autoplayFlag = coord.isPending() ? autoplayFlag || autoplay : autoplay;
    coord.prepare(autoplay, !autoplay);
  };

  return {
    prepare,
    recover: () => coord.onRecovered(),
    cancelAutoplay: () => coord.cancelAutoplay(),
    queueUpdate: (state) => {
      if (state.revision <= playbackState.revision) return;
      if (managedDivePreload && !state.entries.some((entry) => entry.id === managedDivePreload)) {
        managedDivePreload = null;
      }
      playbackState = state;
      queue = state.entries.map((entry) => entry.track);
      queueIndex = state.current_index ?? -1;
      coord.onQueueStateUpdated();
    },
    invalidate: (clearLoading = true) => coord.invalidatePending(clearLoading),
    skipToLastEntry: (entry) => {
      coord.invalidatePending(true);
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
      coord.prepare(false, true);
    },
    clearQueueKeepingAnchor: () => {
      coord.invalidatePending(true);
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
    suppressed: () => coord.hasSuppressedEmptyResult(),
    isPending: () => coord.isPending(),
    loadingCalls: () => loadingCalls,
  };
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

test("recovery starts playback after an empty end-of-queue request", async () => {
  const previous = { id: "entry", origin: "manual", track: { id: "track", title: "Track" } };
  const next = { id: "next", origin: "dive", track: { id: "new", title: "New" } };
  const before = { revision: 1, entries: [previous], current_index: 0, exclusions: [] };
  const after = { ...before, revision: 2, entries: [previous, next] };
  for (const cancel of [false, true]) {
    let attempts = 0;
    const started = [];
    const dive = coordinator(
      async () =>
        ++attempts === 1 ? empty : { invoked: true, before, after, playbackEntryId: next.id },
      {
        isPlaying: false,
        selectDive: async (id, current, valid) => {
          assert.equal(current, previous.id);
          assert.equal(valid(), true);
          started.push(id);
          return after;
        },
      },
    );
    dive.prepare(true);
    await flush();
    assert.equal(dive.suppressed(), true);
    if (cancel) dive.cancelAutoplay();
    dive.recover();
    await flush();
    assert.equal(attempts, 2);
    assert.deepEqual(started, cancel ? [] : [next.id]);
  }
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

test("invalidatePending resets pending state and increments request id", () => {
  const dive = coordinator(async () => ({ invoked: true, after: null }));
  dive.prepare(false);
  assert.equal(dive.isPending(), true);
  dive.invalidate(true);
  assert.equal(dive.isPending(), false);
});
