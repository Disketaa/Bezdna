import type { Track } from "./ipc";

export interface PlaybackEntry {
  id: string;
  origin: "manual" | "dive" | "pinned";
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

export interface DiveAppendReceipt {
  state: PlaybackState;
  playback_entry_id: string;
}

export interface PlaybackQueueTransport {
  get(): Promise<PlaybackState>;
  replace(expected: number, replacement: PlaybackReplacement): Promise<PlaybackState>;
}

export type QueueIntent = (state: PlaybackState) => PlaybackReplacement | null;

export function preservesNavigationIndices(before: PlaybackState, after: PlaybackState): boolean {
  return (
    before.current_index === after.current_index &&
    before.entries.every((entry, index) => {
      const next = after.entries[index];
      return (
        next?.id === entry.id &&
        next.track.id === entry.track.id &&
        next.track.playable === entry.track.playable
      );
    })
  );
}

export function canPrepareDive(state: PlaybackState, confirmedEntryId: string | null): boolean {
  if (state.entries.length === 0) return true;
  return (
    state.current_index === state.entries.length - 1 &&
    state.entries[state.current_index]?.id === confirmedEntryId
  );
}

export class DiveEmptyResult {
  private entryId: string | null = null;
  private playSeq = -1;

  has(entryId: string | null, playSeq: number): boolean {
    return entryId !== null && this.entryId === entryId && this.playSeq === playSeq;
  }

  record(entryId: string | null, playSeq: number): void {
    if (entryId !== null) {
      this.entryId = entryId;
      this.playSeq = playSeq;
    }
  }

  clear(): void {
    this.entryId = null;
    this.playSeq = -1;
  }
}

export class DivePendingRetry {
  private requested = false;

  request(): void {
    this.requested = true;
  }
  take(): boolean {
    const requested = this.requested;
    this.requested = false;
    return requested;
  }
}

export class DiveCompensationError extends Error {
  readonly state: PlaybackState | null;
  readonly originalError: unknown;
  readonly readError: unknown;

  constructor(state: PlaybackState | null, originalError: unknown, readError?: unknown) {
    super("Failed to restore the playback cursor after stale Dive selection");
    this.name = "DiveCompensationError";
    this.state = state;
    this.originalError = originalError;
    this.readError = readError;
  }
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
  return { entries, current_index: index < 0 ? null : index, exclusions: state.exclusions };
}

function findEntry(state: PlaybackState, id: string): number {
  const index = state.entries.findIndex((entry) => entry.id === id);
  if (index < 0) throw new QueueIntentUnavailable();
  return index;
}

export function selectEntry(
  id: string,
  expectedCurrentId?: string | null,
  expectedRevision?: number,
): QueueIntent {
  return (state) => {
    if (
      (expectedRevision !== undefined && state.revision !== expectedRevision) ||
      (expectedCurrentId !== undefined && currentId(state) !== expectedCurrentId)
    )
      throw new QueueIntentUnavailable();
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

export function replaceQueue(entries: PlaybackEntry[], selectedId: string | null): QueueIntent {
  const captured = structuredClone(entries);
  return (state) => {
    validateNewEntries([], captured);
    return replacement(state, structuredClone(captured), selectedId);
  };
}

export function insertEntriesAfterCurrent(entries: PlaybackEntry[], shuffle = false): QueueIntent {
  const captured = structuredClone(entries);
  return (state) => {
    if (!captured.length) return null;
    validateNewEntries(state.entries, captured);
    const insertAt =
      state.current_index !== null ? Math.min(state.current_index + 1, state.entries.length) : 0;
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

function isConflict(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "type" in error &&
    error.type === "revision_conflict"
  );
}

export type DiveAppendFailure =
  | {
      type: "durable_entry_needs_reconciliation";
      reservation_id: number;
      playback_entry_id: string;
    }
  | { type: "context_changed" | "persistence_failed" | "internal_failure" | "unknown" };

function classifyDiveAppendFailure(error: unknown): DiveAppendFailure {
  if (typeof error !== "object" || error === null || !("type" in error)) return { type: "unknown" };
  switch (error.type) {
    case "durable_entry_needs_reconciliation":
      if (
        "reservation_id" in error &&
        typeof error.reservation_id === "number" &&
        "playback_entry_id" in error &&
        typeof error.playback_entry_id === "string" &&
        error.playback_entry_id
      ) {
        return {
          type: error.type,
          reservation_id: error.reservation_id,
          playback_entry_id: error.playback_entry_id,
        };
      }
      return { type: "unknown" };
    case "dive_context_changed":
    case "stale_current":
    case "revision_conflict":
      return { type: "context_changed" };
    case "persistence_failed":
      return { type: error.type };
    case "reservation_busy":
    case "reservation_id_exhausted":
    case "lock_poisoned":
    case "duplicate_entry_id":
    case "empty_entry_id":
    case "revision_exhausted":
      return { type: "internal_failure" };
    default:
      return { type: "unknown" };
  }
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

  async appendDive(
    currentEntryId: string | null,
    canStart: () => boolean,
    append: (
      currentEntryId: string | null,
      selectNew: boolean,
    ) => Promise<DiveAppendReceipt | null>,
  ): Promise<{
    before: PlaybackState;
    after: PlaybackState | null;
    invoked: boolean;
    playbackEntryId?: string;
    failure?: DiveAppendFailure;
    error?: unknown;
    readError?: unknown;
  }> {
    const before = await this.read();
    if (!canStart() || !canPrepareDive(before, currentEntryId)) {
      return { before, after: null, invoked: false };
    }
    try {
      const receipt = await append(currentEntryId, false);
      return {
        before,
        after: receipt && structuredClone(receipt.state),
        invoked: true,
        playbackEntryId: receipt?.playback_entry_id,
      };
    } catch (error) {
      const failure = classifyDiveAppendFailure(error);
      try {
        const after = await this.read();
        return {
          before,
          after: after.revision >= before.revision ? after : null,
          invoked: true,
          failure,
          error,
        };
      } catch (readError) {
        return { before, after: null, invoked: true, failure, error, readError };
      }
    }
  }

  selectDive(
    id: string,
    previousId: string | null,
    isCurrent: () => boolean,
    onSelected: (state: PlaybackState) => void,
  ): Promise<PlaybackState> {
    return this.serialize(async () => {
      let state = await this.transport.get();
      if (
        !isCurrent() ||
        currentId(state) !== previousId ||
        !state.entries.some((entry) => entry.id === id)
      ) {
        return structuredClone(state);
      }
      const proposal = selectEntry(id)(state);
      if (!proposal) return structuredClone(state);
      try {
        state = await this.transport.replace(state.revision, proposal);
      } catch (error) {
        try {
          state = await this.transport.get();
        } catch (readError) {
          throw new DiveCompensationError(null, error, readError);
        }
        if (currentId(state) !== id) throw error;
      }
      if (isCurrent()) {
        onSelected(structuredClone(state));
        return structuredClone(state);
      }
      for (let conflicts = 0; currentId(state) === id; conflicts += 1) {
        if (previousId !== null && !state.entries.some((entry) => entry.id === previousId)) {
          throw new DiveCompensationError(structuredClone(state), new QueueIntentUnavailable());
        }
        try {
          state = await this.transport.replace(
            state.revision,
            replacement(state, state.entries, previousId),
          );
          break;
        } catch (error) {
          try {
            state = await this.transport.get();
          } catch (readError) {
            throw new DiveCompensationError(null, error, readError);
          }
          if (!isConflict(error) || conflicts >= this.maxConflicts) {
            throw new DiveCompensationError(structuredClone(state), error);
          }
        }
      }
      return structuredClone(state);
    });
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
