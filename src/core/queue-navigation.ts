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
