const SCROLL_STEP_PX = 64;

export function stepScroll(
  element: HTMLElement | null,
  direction: number,
  stepPx = SCROLL_STEP_PX,
): boolean {
  if (!element || !direction || element.scrollHeight <= element.clientHeight) return false;
  element.scrollBy({ top: direction * stepPx, behavior: "instant" });
  return true;
}

export function scrollDirectionFromKey(event: KeyboardEvent): number {
  if (event.key === "ArrowDown" || event.code === "KeyS") return 1;
  if (event.key === "ArrowUp" || event.code === "KeyW") return -1;
  return 0;
}

export function syncScrollFade(element: HTMLElement, enabled = true): void {
  const scrollable = enabled && element.scrollHeight > element.clientHeight;
  element.classList.toggle("scroll-fade--top", scrollable && element.scrollTop > 1);
  element.classList.toggle(
    "scroll-fade--bottom",
    scrollable && element.scrollTop + element.clientHeight < element.scrollHeight - 1,
  );
}
