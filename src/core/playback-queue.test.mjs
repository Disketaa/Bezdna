import { test } from "node:test";
import assert from "node:assert/strict";
import { isHistoryNavigation } from "./queue-navigation.ts";
import {
  PlaybackQueueExecutor,
  DiveEmptyResult,
  DivePendingRetry,
  DiveCompensationError,
  QueueIntentUnavailable,
  canPrepareDive,
  insertEntriesAfterCurrent,
  insertEntriesBefore,
  moveEntryBefore,
  preservesNavigationIndices,
  removeEntry,
  replaceQueue,
  restoreInitialQueue,
  selectEntry,
  shuffleUpcomingEntries,
} from "./playback-queue.ts";

test("automatic selection cannot advance a queue whose cursor changed", async () => {
  const transport = backend();
  const executor = new PlaybackQueueExecutor(transport);
  const continuation = selectEntry("c", "b");
  transport.change((state) => ({ ...state, current_index: 0 }));
  await assert.rejects(executor.execute(continuation), QueueIntentUnavailable);
  assert.equal((await executor.read()).current_index, 0);
  const selected = await executor.execute(selectEntry("b"));
  const authorized = selectEntry("c", "b", selected.revision);
  transport.change((state) => ({
    ...state,
    entries: [...state.entries.slice(0, 2), entry("manual-next"), ...state.entries.slice(2)],
  }));
  await assert.rejects(executor.execute(authorized), QueueIntentUnavailable);
  assert.equal((await executor.read()).current_index, 1);
  assert.equal((await executor.execute(continuation)).current_index, 3);
});

test("background appends preserve pending skip indices, but cursor and prefix changes do not", () => {
  const before = { current_index: 0, entries: [entry("a"), entry("b")] };
  assert.equal(
    preservesNavigationIndices(before, { ...before, entries: [...before.entries, entry("dive")] }),
    true,
  );
  assert.equal(preservesNavigationIndices(before, { ...before, current_index: 1 }), false);
  assert.equal(
    preservesNavigationIndices(before, {
      ...before,
      entries: [before.entries[0], entry("b", "replacement")],
    }),
    false,
  );
  const unavailable = entry("b");
  unavailable.track.playable = false;
  assert.equal(
    preservesNavigationIndices(before, { ...before, entries: [before.entries[0], unavailable] }),
    false,
  );
  assert.equal(
    preservesNavigationIndices(before, { ...before, entries: before.entries.slice(0, 1) }),
    false,
  );
});

const entry = (id, trackId = id) => ({
  id,
  origin: "manual",
  track: { id: trackId, title: id, artist: "artist", duration_ms: 1 },
});

function backend(entries = [entry("a"), entry("b"), entry("c")]) {
  let state = {
    revision: 0,
    entries,
    current_index: entries.length > 1 ? 1 : null,
    exclusions: ["excluded"],
  };
  return {
    async get() {
      return structuredClone(state);
    },
    async replace(expected, value) {
      if (expected !== state.revision)
        throw { type: "revision_conflict", expected, actual: state.revision };
      state = structuredClone({ ...value, revision: state.revision + 1 });
      return structuredClone(state);
    },
    change(fn) {
      state = fn(structuredClone(state));
      state.revision += 1;
    },
  };
}

test("serializes concurrent intents and preserves occurrence identity and cursor", async () => {
  const store = backend([entry("a", "same"), entry("b", "same"), entry("c")]);
  const executor = new PlaybackQueueExecutor(store);
  const [first, second] = await Promise.all([
    executor.execute(moveEntryBefore("b", "a")),
    executor.execute(removeEntry("a")),
  ]);
  assert.deepEqual(
    first.entries.map((item) => item.id),
    ["b", "a", "c"],
  );
  assert.deepEqual(
    second.entries.map((item) => item.id),
    ["b", "c"],
  );
  assert.equal(second.entries[second.current_index].id, "b");
  assert.deepEqual(second.exclusions, ["excluded"]);
});

test("re-evaluates an ID-based intent against a new snapshot on conflict", async () => {
  const store = backend();
  const replace = store.replace;
  let conflict = true;
  store.replace = async (...args) => {
    if (conflict) {
      conflict = false;
      store.change((state) => ({
        ...state,
        entries: [entry("x"), ...state.entries],
        current_index: 2,
      }));
    }
    return replace(...args);
  };
  const result = await new PlaybackQueueExecutor(store).execute(moveEntryBefore("c", "a"));
  assert.deepEqual(
    result.entries.map((item) => item.id),
    ["x", "c", "a", "b"],
  );
  assert.equal(result.entries[result.current_index].id, "b");
});

test("fails safely when conflict removes the intended entry", async () => {
  const store = backend();
  const replace = store.replace;
  store.replace = async (...args) => {
    store.change((state) => ({
      ...state,
      entries: state.entries.filter((item) => item.id !== "a"),
      current_index: 0,
    }));
    store.replace = replace;
    return replace(...args);
  };
  const executor = new PlaybackQueueExecutor(store);
  await assert.rejects(executor.execute(removeEntry("a")), QueueIntentUnavailable);
  assert.deepEqual(
    (await executor.read()).entries.map((item) => item.id),
    ["b", "c"],
  );
});

test("does not retry an ambiguous failure and the next operation rereads", async () => {
  const store = backend();
  const replace = store.replace;
  let calls = 0;
  store.replace = async (...args) => {
    calls += 1;
    await replace(...args);
    throw new Error("connection lost after commit");
  };
  const executor = new PlaybackQueueExecutor(store);
  await assert.rejects(executor.execute(selectEntry("c")), /connection lost/);
  assert.equal(calls, 1);
  assert.equal((await executor.read()).current_index, 2);
});

test("insertion captures entries and returned snapshots cannot mutate the backend", async () => {
  const store = backend();
  const executor = new PlaybackQueueExecutor(store);
  const added = [entry("new")];
  const intent = insertEntriesBefore(added, "b");
  added[0].id = "changed";
  const result = await executor.execute(intent);
  result.entries[1].id = "mutated";
  assert.deepEqual(
    (await executor.read()).entries.map((item) => item.id),
    ["a", "new", "b", "c"],
  );
  await assert.rejects(
    executor.execute(insertEntriesBefore([entry("new")], null)),
    QueueIntentUnavailable,
  );
});

test("bounds conflict retries and permits later operations after failure", async () => {
  const store = backend();
  const replace = store.replace;
  let calls = 0;
  store.replace = async () => {
    calls += 1;
    throw { type: "revision_conflict" };
  };
  const executor = new PlaybackQueueExecutor(store, 2);
  await assert.rejects(
    executor.execute(selectEntry("a")),
    (error) => error.type === "revision_conflict",
  );
  assert.equal(calls, 3);
  store.replace = replace;
  assert.equal((await executor.execute(selectEntry("a"))).current_index, 0);
});

test("restore retries against the confirmed revision without overwriting concurrent work", async () => {
  const store = backend([]);
  const replace = store.replace;
  store.replace = async (...args) => {
    store.change((state) => ({ ...state, entries: [entry("remote")], current_index: 0 }));
    store.replace = replace;
    return replace(...args);
  };
  const saved = { entries: [entry("saved")], current_index: 0, exclusions: [] };
  const result = await new PlaybackQueueExecutor(store).execute(restoreInitialQueue(saved));
  assert.deepEqual(
    result.entries.map((item) => item.id),
    ["remote"],
  );
  assert.equal(result.revision, 1);
});

test("restore uses the saved occurrences only for a pristine backend", async () => {
  const store = backend([]);
  const saved = { entries: [entry("saved")], current_index: 0, exclusions: [] };
  const intent = restoreInitialQueue(saved);
  saved.entries[0].id = "changed";
  const result = await new PlaybackQueueExecutor(store).execute(intent);
  assert.equal(result.entries[0].id, "saved");
  assert.equal(result.current_index, 0);
  assert.deepEqual(result.exclusions, ["excluded"]);
  assert.equal(result.revision, 1);
});

test("restore never revives a previously cleared queue", async () => {
  const store = backend([]);
  store.change((state) => ({ ...state, current_index: null }));
  const result = await new PlaybackQueueExecutor(store).execute(
    restoreInitialQueue({ entries: [entry("saved")], current_index: 0, exclusions: [] }),
  );
  assert.deepEqual(result.entries, []);
  assert.equal(result.revision, 1);
});

test("returning to a previous occurrence preserves future dive tracks", async () => {
  const dive = (id) => ({ ...entry(id, "same"), origin: "dive" });
  const store = backend([
    entry("selected", "same"),
    dive("current"),
    dive("future"),
    entry("manual", "same"),
  ]);
  const result = await new PlaybackQueueExecutor(store).execute(selectEntry("selected"));
  assert.deepEqual(
    result.entries.map((item) => item.id),
    ["selected", "current", "future", "manual"],
  );
  assert.equal(result.entries[result.current_index].id, "selected");
});

test("an automatic selection cannot resurrect a Dive occurrence removed during revalidation", async () => {
  const store = backend([entry("current"), { ...entry("dive"), origin: "dive" }, entry("manual")]);
  store.change((state) => ({ ...state, current_index: 0 }));
  const replace = store.replace;
  let first = true;
  store.replace = async (...args) => {
    if (first) {
      first = false;
      store.change((state) => ({
        ...state,
        entries: state.entries.filter((item) => item.id !== "dive"),
      }));
    }
    return replace(...args);
  };
  const executor = new PlaybackQueueExecutor(store);
  await assert.rejects(executor.execute(selectEntry("dive")), QueueIntentUnavailable);
  const state = await executor.read();
  assert.equal(state.entries[state.current_index].id, "current");
  assert.equal(state.entries[state.current_index + 1].id, "manual");
});

test("navigation preserves all occurrences and exclusions across rapid selections", async () => {
  const entries = [entry("a", "same"), entry("b", "same"), entry("c"), entry("d")];
  entries[2].origin = "dive";
  entries[3].origin = "dive";
  const executor = new PlaybackQueueExecutor(backend(entries));
  await Promise.all(["d", "a", "c", "b"].map((id) => executor.execute(selectEntry(id))));
  const state = await executor.read();
  assert.deepEqual(state.entries, entries);
  assert.equal(state.entries[state.current_index].id, "b");
  assert.deepEqual(state.exclusions, ["excluded"]);
});

test("Dive admission requires the confirmed last occurrence, including unplayable tail", () => {
  const entries = [entry("a", "same"), entry("b", "same"), entry("c")];
  entries[2].track.playable = false;
  const state = { revision: 1, entries, current_index: 1, exclusions: [] };
  assert.equal(canPrepareDive(state, "b"), false);
  state.current_index = 2;
  assert.equal(canPrepareDive(state, "b"), false);
  assert.equal(canPrepareDive(state, null), false);
  assert.equal(canPrepareDive(state, "c"), true);
  assert.equal(canPrepareDive({ ...state, entries: [], current_index: null }, null), true);
});

test("queued recommendation commit rechecks the confirmed cursor", async () => {
  const store = backend([entry("a"), entry("b")]);
  const executor = new PlaybackQueueExecutor(store);
  const navigation = executor.execute(selectEntry("a"));
  let calls = 0;
  const recommendation = executor.appendDive(
    "b",
    () => true,
    async () => {
      calls++;
      return null;
    },
  );
  await navigation;
  const state = await recommendation;
  assert.deepEqual(
    state.before.entries.map((item) => item.id),
    ["a", "b"],
  );
  assert.equal(state.before.current_index, 0);
  assert.equal(calls, 0);
});

test("navigation does not wait for a pending recommendation refill", async () => {
  const store = backend([entry("a"), entry("b")]);
  const executor = new PlaybackQueueExecutor(store);
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  let started;
  const running = new Promise((resolve) => {
    started = resolve;
  });
  const append = executor.appendDive(
    "b",
    () => true,
    async (id, select) => {
      assert.equal(id, "b");
      assert.equal(select, false);
      started();
      await gate;
      throw { type: "stale_current" };
    },
  );
  await running;
  const navigation = executor.execute(selectEntry("a"));
  const result = await navigation;
  assert.deepEqual(
    result.entries.map((item) => item.id),
    ["a", "b"],
  );
  assert.equal(result.current_index, 0);
  release();
  assert.equal((await append).failure.type, "context_changed");
});

test("manual and committed next playback use the same transport with immediate, delayed and failed refill", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"], now: 0 });
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  for (const mode of ["immediate", "delayed", "failed"]) {
    for (const origin of ["manual", "dive"]) {
      const store = backend([entry("a"), entry("b")]);
      const executor = new PlaybackQueueExecutor(store);
      let recommendationLoading = true;
      let audioLoading = true;
      let starts = 0;
      let retrievalStarted;
      const retrieving = new Promise((resolve) => {
        retrievalStarted = resolve;
      });
      const refill = executor
        .appendDive(
          "b",
          () => true,
          async () => {
            retrievalStarted();
            if (mode === "delayed") await wait(30_000);
            if (mode === "failed") throw new Error("recommendation provider failed");
            return null;
          },
        )
        .finally(() => {
          recommendationLoading = false;
        });
      await retrieving;
      if (mode !== "delayed") await refill;
      // Move the existing confirmed cursor back one slot without changing the target.
      if (origin === "dive") {
        store.change((state) => ({
          ...state,
          current_index: 0,
          entries: [state.entries[0], { ...state.entries[1], origin }],
        }));
      }
      const intent =
        origin === "manual" ? replaceQueue([entry("manual")], "manual") : selectEntry("b");
      const startedAt = Date.now();
      const selected = await executor.execute(intent);
      const target = selected.entries[selected.current_index];
      assert.equal(target.origin, origin);
      assert.equal(target.id, origin === "manual" ? "manual" : "b");
      const audio = wait(20).then(() => {
        starts++;
        audioLoading = false;
        return Date.now() - startedAt;
      });
      t.mock.timers.tick(20);
      assert.equal(await audio, 20, mode);
      assert.equal(audioLoading, false);
      assert.equal(recommendationLoading, mode === "delayed");
      if (mode === "delayed") t.mock.timers.tick(29_980);
      const result = await refill;
      if (mode === "failed") assert.equal(result.failure.type, "unknown");
      assert.equal(result.playbackEntryId, undefined);
      assert.equal(recommendationLoading, false);
      assert.equal(starts, 1);
      assert.equal((await executor.read()).revision, selected.revision);
    }
  }
});

test("atomic append rereads after ambiguous failure before later navigation", async () => {
  const store = backend([entry("a"), entry("b")]);
  const executor = new PlaybackQueueExecutor(store);
  let calls = 0;
  const append = executor.appendDive(
    "b",
    () => true,
    async () => {
      calls++;
      store.change((state) => ({
        ...state,
        entries: [...state.entries, { ...entry("d"), origin: "dive" }],
      }));
      throw new Error("response lost after commit");
    },
  );
  const navigation = executor.execute(selectEntry("a"));
  const result = await append;
  assert.match(result.error.message, /response lost/);
  assert.equal(result.failure.type, "unknown");
  assert.equal(result.after.entries.at(-1).id, "d");
  assert.equal(calls, 1);
  assert.deepEqual(
    (await navigation).entries.map((item) => item.id),
    ["a", "b", "d"],
  );
});

test("durable IPC rejection preserves the occurrence receipt and only rereads", async () => {
  const store = backend([entry("a"), entry("b")]);
  const calls = [];
  const executor = new PlaybackQueueExecutor({
    ...store,
    get: async () => {
      calls.push("get");
      return store.get();
    },
  });
  const receipt = {
    type: "durable_entry_needs_reconciliation",
    reservation_id: 7,
    playback_entry_id: "d",
  };
  const result = await executor.appendDive(
    "b",
    () => true,
    async () => {
      calls.push("append");
      store.change((state) => ({
        ...state,
        entries: [...state.entries, { ...entry("d"), origin: "dive" }, entry("tail")],
      }));
      throw receipt;
    },
  );
  assert.deepEqual(calls, ["get", "append", "get"]);
  assert.deepEqual(result.failure, receipt);
  assert.equal(
    result.after.entries.find((item) => item.id === result.failure.playback_entry_id).id,
    "d",
  );
});

test("invalidated playback cannot start an atomic append while waiting in executor", async () => {
  const store = backend([entry("a"), entry("b")]);
  const executor = new PlaybackQueueExecutor(store);
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  const first = executor.appendDive(
    "b",
    () => true,
    async () => {
      await gate;
      return null;
    },
  );
  let valid = true;
  let calls = 0;
  const stale = executor.appendDive(
    "b",
    () => valid,
    async () => {
      calls++;
      return null;
    },
  );
  valid = false;
  release();
  await first;
  assert.equal((await stale).invoked, false);
  assert.equal(calls, 0);
});

test("disable during autoplay selection restores cursor and preserves the published entry", async () => {
  const store = backend([entry("a"), entry("b"), { ...entry("d"), origin: "dive" }]);
  const originalReplace = store.replace;
  let release;
  let committed;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  const afterCommit = new Promise((resolve) => {
    committed = resolve;
  });
  let first = true;
  store.replace = async (...args) => {
    const state = await originalReplace(...args);
    if (first) {
      first = false;
      committed();
      await gate;
    }
    return state;
  };
  const executor = new PlaybackQueueExecutor(store);
  let valid = true;
  let played = false;
  const selection = executor.selectDive(
    "d",
    "b",
    () => valid,
    () => {
      played = true;
    },
  );
  await afterCommit;
  valid = false;
  release();
  const state = await selection;
  assert.equal(played, false);
  assert.equal(state.entries[state.current_index].id, "b");
  assert.deepEqual(
    state.entries.map((item) => item.id),
    ["a", "b", "d"],
  );
});

test("bootstrap append never selects and stale selection restores a null cursor", async () => {
  const store = backend([]);
  const executor = new PlaybackQueueExecutor(store);
  const append = await executor.appendDive(
    null,
    () => true,
    async (id, select) => {
      assert.equal(id, null);
      assert.equal(select, false);
      store.change((state) => ({ ...state, entries: [{ ...entry("d"), origin: "dive" }] }));
      return { state: await store.get(), playback_entry_id: "d" };
    },
  );
  assert.equal(append.after.current_index, null);
  let valid = true;
  const replace = store.replace;
  store.replace = async (...args) => {
    const state = await replace(...args);
    valid = false;
    store.replace = replace;
    return state;
  };
  let played = false;
  const result = await executor.selectDive(
    "d",
    null,
    () => valid,
    () => {
      played = true;
    },
  );
  assert.equal(played, false);
  assert.equal(result.current_index, null);
  assert.deepEqual(
    result.entries.map((item) => item.id),
    ["d"],
  );
});

test("valid bootstrap selection starts exactly once", async () => {
  const store = backend([]);
  store.change((state) => ({ ...state, entries: [{ ...entry("d"), origin: "dive" }] }));
  let calls = 0;
  const result = await new PlaybackQueueExecutor(store).selectDive(
    "d",
    null,
    () => true,
    () => {
      calls++;
    },
  );
  assert.equal(result.current_index, 0);
  assert.equal(calls, 1);
});

test("failed compensation rereads a committed rollback and exposes its error", async () => {
  const store = backend([entry("a"), entry("b"), { ...entry("d"), origin: "dive" }]);
  const replace = store.replace;
  let valid = true;
  let calls = 0;
  store.replace = async (...args) => {
    calls++;
    const state = await replace(...args);
    if (calls === 1) valid = false;
    else throw new Error("rollback response lost");
    return state;
  };
  await assert.rejects(
    new PlaybackQueueExecutor(store).selectDive(
      "d",
      "b",
      () => valid,
      () => {},
    ),
    (error) => {
      assert.ok(error instanceof DiveCompensationError);
      assert.match(error.originalError.message, /response lost/);
      assert.equal(error.state.entries[error.state.current_index].id, "b");
      return true;
    },
  );
  assert.equal(calls, 2);
});

test("failed compensation rereads the still-selected cursor for safe player reconciliation", async () => {
  const store = backend([entry("a"), entry("b"), { ...entry("d"), origin: "dive" }]);
  const replace = store.replace;
  let valid = true;
  let calls = 0;
  store.replace = async (...args) => {
    if (++calls === 2) throw new Error("rollback unavailable");
    const state = await replace(...args);
    valid = false;
    return state;
  };
  await assert.rejects(
    new PlaybackQueueExecutor(store).selectDive(
      "d",
      "b",
      () => valid,
      () => {},
    ),
    (error) => {
      assert.ok(error instanceof DiveCompensationError);
      assert.equal(error.state.entries[error.state.current_index].id, "d");
      return true;
    },
  );
});

test("failed compensation and failed reread preserve both errors and unknown state", async () => {
  const store = backend([entry("a"), entry("b"), { ...entry("d"), origin: "dive" }]);
  const replace = store.replace;
  const get = store.get;
  let valid = true;
  let calls = 0;
  store.replace = async (...args) => {
    if (++calls === 2) throw new Error("rollback failed");
    const state = await replace(...args);
    valid = false;
    store.get = async () => {
      throw new Error("read failed");
    };
    return state;
  };
  await assert.rejects(
    new PlaybackQueueExecutor(store).selectDive(
      "d",
      "b",
      () => valid,
      () => {},
    ),
    (error) => {
      assert.ok(error instanceof DiveCompensationError);
      assert.equal(error.state, null);
      assert.match(error.originalError.message, /rollback failed/);
      assert.match(error.readError.message, /read failed/);
      return true;
    },
  );
  store.get = get;
});

test("Next or ended during a pending preload grants one retry after null", () => {
  const pending = new DivePendingRetry();
  assert.equal(pending.take(), false);
  pending.request();
  pending.request();
  assert.equal(pending.take(), true);
  assert.equal(pending.take(), false);
});

test("history navigation preserves occurrences through concurrent refill and rapid selections", async () => {
  const dive = (id) => ({ ...entry(id, "same"), origin: "dive" });
  const store = backend([entry("a", "same"), dive("b"), dive("c")]);
  store.change((state) => ({ ...state, current_index: 2 }));
  const executor = new PlaybackQueueExecutor(store);
  const entries = (await executor.read()).entries;
  const history = new Set();
  let pending = "c";
  const select = (id) => {
    const historical = isHistoryNavigation(entries, pending, id, history);
    pending = id;
    assert.equal(historical, true);
    return executor.execute(selectEntry(id));
  };
  const results = await Promise.all([
    select("b"),
    executor.appendDive(
      "c",
      () => true,
      async () => {
        throw new Error("must not append");
      },
    ),
    select("a"),
    select("b"),
    select("c"),
  ]);
  const result = results.at(-1);
  assert.deepEqual(
    result.entries.map((item) => item.id),
    ["a", "b", "c"],
  );
  assert.equal(result.entries[result.current_index].id, "c");
  assert.deepEqual(result.exclusions, ["excluded"]);
});

test("an empty recommendation is suppressed for the same occurrence and playback start", () => {
  const empty = new DiveEmptyResult();
  assert.equal(empty.has("a", 1), false);
  empty.record("a", 1);
  assert.equal(empty.has("a", 1), true);
  // Repeated playing and pause/resume reuse the same occurrence.
  assert.equal(empty.has("a", 1), true);
  assert.equal(empty.has("a", 2), false);
  assert.equal(empty.has("b", 1), false);
  empty.record(null, 0);
  assert.equal(empty.has(null, 0), false);
  assert.equal(empty.has("a", 1), true);
  empty.clear();
  assert.equal(empty.has("a", 1), false);
});

test("published Dive preload survives selection until explicitly removed", async () => {
  const preload = { ...entry("preload"), origin: "dive" };
  const executor = new PlaybackQueueExecutor(backend([entry("a"), entry("b"), preload]));
  for (const id of ["a", "b", "preload", "a"]) {
    const state = await executor.execute(selectEntry(id));
    assert.deepEqual(
      state.entries.map((item) => item.id),
      ["a", "b", "preload"],
    );
  }
  const removed = await executor.execute(removeEntry("preload"));
  assert.deepEqual(
    removed.entries.map((item) => item.id),
    ["a", "b"],
  );
});

test("repeated notifications after null do not call the recommendation source again", async () => {
  const empty = new DiveEmptyResult();
  let calls = 0;
  const prepare = async (id, seq) => {
    if (empty.has(id, seq)) return;
    calls += 1;
    const track = null;
    if (!track) empty.record(id, seq);
  };
  await prepare("last", 7);
  await prepare("last", 7);
  await prepare("last", 7);
  assert.equal(calls, 1);
  await prepare("last", 8);
  assert.equal(calls, 2);
});

test("insertEntriesAfterCurrent and shuffleUpcomingEntries preserve current cursor and ids", async () => {
  const store = backend([entry("a"), entry("b"), entry("c")]);
  const exec = new PlaybackQueueExecutor(store);
  const inserted = await exec.execute(insertEntriesAfterCurrent([entry("d"), entry("e")]));
  assert.deepEqual(
    inserted.entries.map((item) => item.id),
    ["a", "b", "d", "e", "c"],
  );
  assert.equal(inserted.current_index, 1);

  const shuffled = await exec.execute(shuffleUpcomingEntries());
  assert.deepEqual(
    shuffled.entries.slice(0, 2).map((item) => item.id),
    ["a", "b"],
  );
  assert.equal(shuffled.current_index, 1);
  assert.deepEqual(
    shuffled.entries
      .slice(2)
      .map((item) => item.id)
      .sort(),
    ["c", "d", "e"],
  );

  const cleared = await exec.execute(replaceQueue([], null));
  assert.deepEqual(cleared.entries, []);
  assert.equal(cleared.current_index, null);
});
