export function shuffleUpcoming<T>(
  queue: T[],
  currentIndex: number,
  history: number[],
  random = Math.random,
): { queue: T[]; history: number[] } {
  const previousIndex = history.at(-1);
  const indices = queue
    .map((_, index) => index)
    .filter((index) => index > currentIndex && index !== previousIndex);
  const shuffled = [...indices];
  for (let i = shuffled.length - 1; i > 0; i--) {
    const j = Math.floor(random() * (i + 1));
    [shuffled[i], shuffled[j]] = [shuffled[j]!, shuffled[i]!];
  }
  const result = [...queue];
  const remap = new Map<number, number>();
  indices.forEach((destination, i) => {
    const source = shuffled[i]!;
    result[destination] = queue[source]!;
    remap.set(source, destination);
  });
  return { queue: result, history: history.map((index) => remap.get(index) ?? index) };
}
