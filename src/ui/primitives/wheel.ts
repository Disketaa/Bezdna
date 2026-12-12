export function wheelDirection(event: WheelEvent): number {
  return Math.sign(Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY);
}
