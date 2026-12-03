import { test } from "node:test";
import assert from "node:assert/strict";
import { isHistoryNavigation } from "./queue-navigation.ts";
import {
  PlaybackQueueExecutor,
  QueueIntentUnavailable,
  appendDiveEntry,
  insertEntriesAfterCurrent,
  insertEntriesBefore,
  moveEntryBefore,
  removeEntry,
  replaceQueue,
  replaceDiveEntry,
  restoreInitialQueue,
  selectAndDiscardFutureDive,
  selectEntry,
  shuffleUpcomingEntries,
  tracksToExcludeFromDive,
} from "./playback-queue.ts";

const entry = (id, trackId = id) => ({
  id,
  origin: "manual",
  track: { id: trackId, title: id, artist: "artist", duration_ms: 1 },
});

function backend(entries = [entry("a"), entry("b"), entry("c")]) {
  let state = { revision: 0, entries, current_index: entries.length > 1 ? 1 : null, exclusions: ["excluded"] };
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

test("dive exclusions cover the full queue and a current track outside it", () => {
  const previous = entry("previous").track;
  const upcoming = entry("upcoming").track;
  const current = entry("current").track;

  assert.deepEqual(
    tracksToExcludeFromDive([previous, upcoming], current).map((track) => track.id),
    ["previous", "upcoming", "current"],
  );
  assert.deepEqual(
    tracksToExcludeFromDive([current], current).map((track) => track.id),
    ["current"],
  );
});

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
  assert.deepEqual(result.entries.map((item) => item.id), ["remote"]);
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
  const store = backend([entry("selected", "same"), dive("current"), dive("future"), entry("manual", "same")]);
  const result = await new PlaybackQueueExecutor(store).execute(selectAndDiscardFutureDive("selected"));
  assert.deepEqual(result.entries.map((item) => item.id), ["selected", "current", "future", "manual"]);
  assert.equal(result.entries[result.current_index].id, "selected");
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
    return executor.execute(historical ? selectEntry(id) : selectAndDiscardFutureDive(id));
  };
  const results = await Promise.all([
    select("b"),
    executor.execute(appendDiveEntry(dive("refill"), { selectNew: false })),
    select("a"), select("b"), select("c"),
  ]);
  const result = results.at(-1);
  assert.deepEqual(result.entries.map((item) => item.id), ["a", "b", "c"]);
  assert.equal(result.entries[result.current_index].id, "c");
  assert.deepEqual(result.exclusions, ["excluded"]);
});

test("appendDiveEntry skips when manual tracks were added ahead", async () => {
  const store = backend([entry("a"), entry("b")]);
  store.change((state) => ({ ...state, current_index: 0 }));
  const result = await new PlaybackQueueExecutor(store).execute(
    appendDiveEntry({ ...entry("w1"), origin: "dive" }, { selectNew: false }),
  );
  assert.deepEqual(result.entries.map((item) => item.id), ["a", "b"]);
  assert.equal(result.revision, 1);

  const store2 = backend([entry("a"), entry("b")]);
  store2.change((state) => ({ ...state, current_index: 1 }));
  const result2 = await new PlaybackQueueExecutor(store2).execute(
    appendDiveEntry({ ...entry("w1"), origin: "dive" }, { selectNew: true }),
  );
  assert.deepEqual(result2.entries.map((item) => item.id), ["a", "b", "w1"]);
  assert.equal(result2.current_index, 2);
});

test("replaceDiveEntry swaps a visible future preload in place", async () => {
  const dive = (id) => ({ ...entry(id), origin: "dive" });
  const store = backend([entry("a"), entry("current"), dive("old")]);
  store.change((state) => ({ ...state, current_index: 1 }));
  const result = await new PlaybackQueueExecutor(store).execute(
    replaceDiveEntry("old", dive("new"), { selectNew: false }),
  );
  assert.deepEqual(result.entries.map((item) => item.id), ["a", "current", "new"]);
  assert.equal(result.current_index, 1);

  const selected = await new PlaybackQueueExecutor(store).execute(
    replaceDiveEntry("new", dive("selected"), { selectNew: true }),
  );
  assert.deepEqual(selected.entries.map((item) => item.id), ["a", "current", "selected"]);
  assert.equal(selected.current_index, 2);
});

test("replaceDiveEntry refuses current, missing, and non-dive entries", async () => {
  const dive = (id) => ({ ...entry(id), origin: "dive" });
  const store = backend([entry("a"), dive("current"), dive("future")]);
  store.change((state) => ({ ...state, current_index: 1 }));
  const executor = new PlaybackQueueExecutor(store);
  const current = await executor.execute(
    replaceDiveEntry("current", dive("replacement"), { selectNew: false }),
  );
  assert.deepEqual(current.entries.map((item) => item.id), ["a", "current", "future"]);

  const missing = await executor.execute(
    replaceDiveEntry("missing", dive("replacement"), { selectNew: false }),
  );
  assert.deepEqual(missing.entries.map((item) => item.id), ["a", "current", "future"]);
});

test("insertEntriesAfterCurrent and shuffleUpcomingEntries preserve current cursor and ids", async () => {
  const store = backend([entry("a"), entry("b"), entry("c")]);
  const exec = new PlaybackQueueExecutor(store);
  const inserted = await exec.execute(insertEntriesAfterCurrent([entry("d"), entry("e")]));
  assert.deepEqual(inserted.entries.map((item) => item.id), ["a", "b", "d", "e", "c"]);
  assert.equal(inserted.current_index, 1);

  const shuffled = await exec.execute(shuffleUpcomingEntries());
  assert.deepEqual(shuffled.entries.slice(0, 2).map((item) => item.id), ["a", "b"]);
  assert.equal(shuffled.current_index, 1);
  assert.deepEqual(
    shuffled.entries.slice(2).map((item) => item.id).sort(),
    ["c", "d", "e"],
  );

  const cleared = await exec.execute(replaceQueue([], null));
  assert.deepEqual(cleared.entries, []);
  assert.equal(cleared.current_index, null);
});
