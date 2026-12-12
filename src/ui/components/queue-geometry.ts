export function queueGeometry(width: number, gap: number): { step: number; cardWidth: number } {
  const cardWidth = (width - 5 * gap) / 6;
  return { cardWidth, step: cardWidth + gap };
}

export function queueWindow(length: number, scroll: number, width: number, step: number) {
  if (step <= 0 || width <= 0 || length <= 0) return { start: 0, end: 0 };
  const start = Math.min(length, Math.max(0, Math.floor(scroll / step) - 3));
  const end = Math.max(start, Math.min(length, Math.ceil((scroll + width) / step) + 3));
  return { start, end };
}

export function scrollInterpolation(elapsed: number): number {
  return 1 - 0.7 ** (elapsed / (1000 / 60));
}
