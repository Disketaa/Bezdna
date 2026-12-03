import type { Track } from "./ipc";

export interface PlaybackEntry {
  id: string;
  origin: "manual" | "dive";
  track: Track;
}

export interface PlaybackReplacement {
  entries: PlaybackEntry[];
  current_index: number | null;
  exclusions: string[];
}

export interface PlaybackState extends PlaybackReplacement {
  revision: number;
}

export interface PlaybackQueueTransport {
  get(): Promise<PlaybackState>;
  replace(expected: number, replacement: PlaybackReplacement): Promise<PlaybackState>;
}

export type QueueIntent = (state: PlaybackState) => PlaybackReplacement | null;

export function tracksToExcludeFromDive(
  queue: readonly Track[],
  currentTrack?: Track | null,
): Track[] {
  const tracks = [...queue];
  if (currentTrack && !tracks.some((track) => track.id === currentTrack.id)) {
    tracks.push(currentTrack);
  }
  return tracks;
}

export class QueueIntentUnavailable extends Error {
  constructor() {
    super("Queue intent no longer applies to the confirmed snapshot");
    this.name = "QueueIntentUnavailable";
  }
}

function currentId(state: PlaybackState): string | null {
  if (state.current_index === null) return null;
  const entry = state.entries[state.current_index];
  if (!entry) throw new Error("Invalid confirmed queue cursor");
  return entry.id;
}

function replacement(
  state: PlaybackState,
  entries: PlaybackEntry[],
  selected: string | null,
): PlaybackReplacement {
  const index = selected === null ? -1 : entries.findIndex((entry) => entry.id === selected);
  return {
    entries,
    current_index: index < 0 ? null : index,
    exclusions: state.exclusions,
  };
}

function findEntry(state: PlaybackState, id: string): number {
  const index = state.entries.findIndex((entry) => entry.id === id);
  if (index < 0) throw new QueueIntentUnavailable();
  return index;
}

export function selectEntry(id: string): QueueIntent {
  return (state) => {
    const index = findEntry(state, id);
    return index === state.current_index ? null : replacement(state, state.entries, id);
  };
}

/** Restore is allowed only for a backend that has never been modified. */
export function restoreInitialQueue(saved: PlaybackReplacement): QueueIntent {
  const captured = structuredClone(saved);
  return (state) => {
    if (state.revision !== 0 || state.entries.length !== 0 || state.current_index !== null) {
      return null;
    }
    return { ...structuredClone(captured), exclusions: state.exclusions };
  };
}

/** Select an occurrence and discard only future automatically generated entries. */
export function selectAndDiscardFutureDive(id: string): QueueIntent {
  return (state) => {
    const index = findEntry(state, id);
    const selected = currentId(state);
    if (state.current_index !== null && index < state.current_index) {
      return replacement(state, state.entries, id);
    }
    const entries = state.entries.filter(
      (entry, i) => i <= index || entry.id === selected || entry.origin !== "dive",
    );
    if (entries.length === state.entries.length && selected === id) return null;
    return replacement(state, entries, id);
  };
}

export function removeEntry(id: string): QueueIntent {
  return (state) => {
    const index = findEntry(state, id);
    const selected = currentId(state);
    const entries = state.entries.filter((entry) => entry.id !== id);
    const next =
      selected === id ? (entries[Math.min(index, entries.length - 1)]?.id ?? null) : selected;
    return replacement(state, entries, next);
  };
}

// The anchor is an occurrence ID, not an index; null means append.
export function moveEntryBefore(id: string, anchorId: string | null): QueueIntent {
  return (state) => {
    const from = findEntry(state, id);
    if (anchorId === id) return null;
    if (anchorId !== null) findEntry(state, anchorId);
    const entries = state.entries.slice();
    const [entry] = entries.splice(from, 1);
    if (!entry) throw new QueueIntentUnavailable();
    const to =
      anchorId === null ? entries.length : entries.findIndex((item) => item.id === anchorId);
    entries.splice(to, 0, entry);
    return from === to ? null : replacement(state, entries, currentId(state));
  };
}

export function insertEntriesBefore(
  entries: PlaybackEntry[],
  anchorId: string | null,
): QueueIntent {
  const captured = structuredClone(entries);
  return (state) => {
    const index = anchorId === null ? state.entries.length : findEntry(state, anchorId);
    const ids = new Set(state.entries.map((entry) => entry.id));
    for (const entry of captured) {
      if (!entry.id || ids.has(entry.id)) throw new QueueIntentUnavailable();
      ids.add(entry.id);
    }
    if (!captured.length) return null;
    const next = state.entries.slice();
    next.splice(index, 0, ...structuredClone(captured));
    return replacement(state, next, currentId(state));
  };
}

function validateNewEntries(existing: PlaybackEntry[], incoming: PlaybackEntry[]): void {
  const ids = new Set(existing.map((entry) => entry.id));
  for (const entry of incoming) {
    if (!entry.id || ids.has(entry.id)) throw new QueueIntentUnavailable();
    ids.add(entry.id);
  }
}

function shuffleSlice(entries: PlaybackEntry[], startIndex: number): PlaybackEntry[] {
  if (startIndex >= entries.length - 1) return entries;
  const next = entries.slice();
  for (let i = next.length - 1; i > startIndex; i -= 1) {
    const j = startIndex + Math.floor(Math.random() * (i - startIndex + 1));
    [next[i], next[j]] = [next[j]!, next[i]!];
  }
  return next;
}

export function replaceQueue(
  entries: PlaybackEntry[],
  selectedId: string | null,
): QueueIntent {
  const captured = structuredClone(entries);
  return (state) => {
    validateNewEntries([], captured);
    return replacement(state, structuredClone(captured), selectedId);
  };
}

export function insertEntriesAfterCurrent(
  entries: PlaybackEntry[],
  shuffle = false,
): QueueIntent {
  const captured = structuredClone(entries);
  return (state) => {
    if (!captured.length) return null;
    validateNewEntries(state.entries, captured);
    const insertAt =
      state.current_index !== null
        ? Math.min(state.current_index + 1, state.entries.length)
        : 0;
    const next = state.entries.slice();
    next.splice(insertAt, 0, ...structuredClone(captured));
    const selected = currentId(state);
    const finalEntries = shuffle
      ? shuffleSlice(next, state.current_index !== null ? state.current_index + 1 : 0)
      : next;
    return replacement(state, finalEntries, selected);
  };
}

export function shuffleUpcomingEntries(): QueueIntent {
  return (state) => {
    const start = state.current_index !== null ? state.current_index + 1 : 0;
    if (start >= state.entries.length - 1) return null;
    return replacement(state, shuffleSlice(state.entries, start), currentId(state));
  };
}

export function appendDiveEntry(
  entry: PlaybackEntry,
  options: { selectNew: boolean },
): QueueIntent {
  const captured = structuredClone(entry);
  return (state) => {
    const start = state.current_index !== null ? state.current_index + 1 : 0;
    const hasUpcomingPlayable = state.entries
      .slice(start)
      .some((item) => item.track.playable !== false);
    if (hasUpcomingPlayable) return null;
    validateNewEntries(state.entries, [captured]);
    const next = [...state.entries, structuredClone(captured)];
    const selected = options.selectNew ? captured.id : currentId(state);
    return replacement(state, next, selected);
  };
}

/** Swap an already visible future Dive preload without leaving a loading gap. */
export function replaceDiveEntry(
  previousId: string,
  entry: PlaybackEntry,
  options: { selectNew: boolean },
): QueueIntent {
  const captured = structuredClone(entry);
  return (state) => {
    const index = state.entries.findIndex((item) => item.id === previousId);
    if (index < 0 || state.current_index === null || index <= state.current_index ||
        state.entries[index]?.origin !== "dive") return null;
    validateNewEntries(state.entries.filter((item) => item.id !== previousId), [captured]);
    const next = state.entries.slice();
    next.splice(index, 1, structuredClone(captured));
    const selected = options.selectNew ? captured.id : currentId(state);
    return replacement(state, next, selected);
  };
}

function isConflict(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "type" in error &&
    error.type === "revision_conflict"
  );
}

/** Serializes intents; only snapshots returned by the backend are exposed. */
export class PlaybackQueueExecutor {
  private tail: Promise<void> = Promise.resolve();
  private readonly transport: PlaybackQueueTransport;
  private readonly maxConflicts: number;

  constructor(transport: PlaybackQueueTransport, maxConflicts = 8) {
    if (!Number.isSafeInteger(maxConflicts) || maxConflicts < 0)
      throw new RangeError("Invalid conflict limit");
    this.transport = transport;
    this.maxConflicts = maxConflicts;
  }

  private serialize<T>(work: () => Promise<T>): Promise<T> {
    const result = this.tail.then(work);
    this.tail = result.then(
      () => undefined,
      () => undefined,
    );
    return result;
  }

  read(): Promise<PlaybackState> {
    return this.serialize(async () => structuredClone(await this.transport.get()));
  }

  execute(intent: QueueIntent): Promise<PlaybackState> {
    return this.serialize(async () => {
      for (let conflicts = 0; ; conflicts += 1) {
        const confirmed = await this.transport.get();
        const proposal = intent(structuredClone(confirmed));
        if (proposal === null) return structuredClone(confirmed);
        try {
          return structuredClone(await this.transport.replace(confirmed.revision, proposal));
        } catch (error) {
          if (!isConflict(error) || conflicts >= this.maxConflicts) throw error;
        }
      }
    });
  }
}
