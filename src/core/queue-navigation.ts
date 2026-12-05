// Keep short bursts coalesced without making a single skip wait a quarter second.
export const SKIP_SETTLE_MS = 50;

export function isHistoryNavigation(
  entries: ReadonlyArray<{ id: string }>,
  currentId: string | null,
  targetId: string,
  forwardHistory: Set<string>,
): boolean {
  const current = entries.findIndex((entry) => entry.id === currentId);
  const target = entries.findIndex((entry) => entry.id === targetId);
  if (current >= 0 && target >= 0 && target < current) {
    forwardHistory.add(currentId!);
    return true;
  }
  return forwardHistory.has(targetId);
}

export function discardSkippedBetween<T>(
  queue: T[],
  history: number[],
  previous: number,
  current: number,
): { queue: T[]; history: number[]; current: number } {
  if (previous < 0 || current >= queue.length || previous >= current - 1) {
    return { queue, history, current };
  }
  const count = current - previous - 1;
  return {
    queue: [...queue.slice(0, previous + 1), ...queue.slice(current)],
    history: history
      .filter((index) => index <= previous || index >= current)
      .map((index) => (index >= current ? index - count : index)),
    current: previous + 1,
  };
}

export function stepQueuedSkip(
  queue: ReadonlyArray<{ playable?: boolean }>,
  state: { index: number; history: number[]; seekToStart: boolean },
  direction: 1 | -1,
  repeat: boolean,
): { index: number; history: number[]; seekToStart: boolean } {
  const history = [...state.history];
  let index = state.index;
  let seekToStart = false;
  if (direction === 1) {
    const next = queue.findIndex((track, i) => i > index && track.playable !== false);
    if (next >= 0) {
      if (index >= 0 && index !== next) history.push(index);
      if (history.length > 100) history.shift();
      index = next;
    }
  } else if (queue.length > 0) {
    let previous = index - 1;
    while (previous >= 0 && queue[previous]?.playable === false) previous -= 1;
    if (previous >= 0) {
      index = previous;
      if (history.at(-1) === previous) history.pop();
    } else if (repeat) {
      let lastPlayable = queue.length - 1;
      while (lastPlayable >= 0 && queue[lastPlayable]?.playable === false) lastPlayable -= 1;
      if (lastPlayable >= 0) index = lastPlayable;
    } else seekToStart = true;
  }
  return { index, history, seekToStart };
}
