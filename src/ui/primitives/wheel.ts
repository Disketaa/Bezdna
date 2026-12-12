export function dominantWheelDelta(event: WheelEvent): number {
  return Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
}

export function wheelDirection(event: WheelEvent): number {
  return Math.sign(dominantWheelDelta(event));
}
