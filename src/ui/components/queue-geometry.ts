const edgeTolerance = 1;

export function queueGeometry(width: number, gap: number, preferredCardWidth: number) {
  const visibleCards = Math.max(1, Math.floor((width + gap) / (preferredCardWidth + gap)));
  return { visibleCards, step: (width + gap) / visibleCards };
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

export function queueEdges(
  length: number,
  scroll: number,
  width: number,
  step: number,
  gap: number,
) {
  const cardWidth = step - gap;
  if (length <= 0 || cardWidth <= 0 || width <= 0) return null;
  const first = Math.max(0, Math.ceil((scroll - edgeTolerance) / step));
  const last = Math.min(
    length - 1,
    Math.floor((scroll + width - cardWidth + edgeTolerance) / step),
  );
  if (first > last) return null;
  const left = Math.max(0, first * step - scroll);
  const right = Math.max(0, scroll + width - (last * step + cardWidth));
  return { first, last, left, right, cardWidth };
}

export function queueEdgeReveal(space: number, cardWidth: number, gap: number) {
  const available = Math.max(0, Math.min(cardWidth, space - gap));
  const progress = Math.max(0, (available / cardWidth - 0.5) * 2);
  const eased = progress * progress * (3 - 2 * progress);
  const gapProgress = Math.min(1, (available / cardWidth) * 2);
  const reservedGap = gap * gapProgress * gapProgress * (3 - 2 * gapProgress);
  return { width: available * eased, gap: reservedGap };
}

export function queueCardEdges(
  cards: readonly { left: number }[],
  width: number,
  cardWidth: number,
  gap: number,
) {
  const first = cards.findIndex(
    ({ left }) => left >= -edgeTolerance && left + cardWidth <= width + edgeTolerance,
  );
  if (first < 0) return null;
  let last = first;
  while (last + 1 < cards.length && cards[last + 1]!.left + cardWidth <= width + edgeTolerance)
    last++;
  const left = Math.max(0, cards[first]!.left);
  const right = Math.max(0, width - cards[last]!.left - cardWidth);
  return {
    first,
    last,
    left,
    right,
    leftReveal: queueEdgeReveal(left, cardWidth, gap),
    rightReveal: queueEdgeReveal(right, cardWidth, gap),
  };
}

export function queueSnapPosition(
  length: number,
  scroll: number,
  width: number,
  step: number,
  gap: number,
  direction: number,
) {
  const nearest = Math.round(scroll / step) * step;
  const edges = queueEdges(length, scroll, width, step, gap);
  if (!edges || !direction || Math.abs(nearest - scroll) <= 1) return nearest;

  const incomingSpace = direction > 0 ? edges.right : edges.left;
  const incomingWidth = queueEdgeReveal(incomingSpace, edges.cardWidth, gap).width;
  const lower = Math.floor(scroll / step) * step;
  const upper = lower + step;
  if (direction > 0) {
    const outgoingWidth = queueEdgeReveal(edges.left, edges.cardWidth, gap).width;
    return outgoingWidth < edges.cardWidth / 2 || incomingWidth > 0 ? upper : lower;
  }
  return incomingWidth >= edges.cardWidth / 2 ? lower : upper;
}

export function queueFlingPosition(position: number, step: number, velocity: number, idle: number) {
  if (step <= 0 || idle >= 80) return null;
  const speed = velocity * (1 - idle / 80);
  if (Math.abs(speed) < 0.65) return null;
  const distance = Math.min(3 * step, Math.abs(speed) * 150);
  const projected = Math.round((position + Math.sign(speed) * distance) / step);
  const next = speed > 0 ? Math.ceil(position / step) : Math.floor(position / step);
  return (speed > 0 ? Math.max(next, projected) : Math.min(next, projected)) * step;
}
