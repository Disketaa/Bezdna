export function discardSkippedBetween<T>(queue: T[], history: number[], previous: number, current: number): { queue: T[]; history: number[]; current: number } {
  if (previous < 0 || current >= queue.length || previous >= current - 1) {
    return { queue, history, current };
  }
  const count = current - previous - 1;
  return {
    queue: [...queue.slice(0, previous + 1), ...queue.slice(current)],
    history: history.filter((index) => index <= previous || index >= current)
      .map((index) => index >= current ? index - count : index),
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
    const previous = history.pop();
    if (previous !== undefined && previous >= 0 && previous < queue.length) index = previous;
    else if (index > 0) index -= 1;
    else if (repeat) index = queue.length - 1;
    else seekToStart = true;
  }
  return { index, history, seekToStart };
}
