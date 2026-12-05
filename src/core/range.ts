export function attachRange(
  el: HTMLElement,
  onInput: (ratio: number) => void,
  onCommit?: (ratio: number) => void,
): () => void {
  let dragging = false;
  let lastRatio = 0;

  const computeRatio = (clientX: number): number | null => {
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return null;
    return Math.min(Math.max((clientX - rect.left) / rect.width, 0), 1);
  };

  const update = (clientX: number): void => {
    const ratio = computeRatio(clientX);
    if (ratio === null) return;
    lastRatio = ratio;
    onInput(ratio);
  };

  const onDown = (event: PointerEvent): void => {
    dragging = true;
    el.classList.add("range--dragging");
    el.setPointerCapture(event.pointerId);
    update(event.clientX);
  };
  const onMove = (event: PointerEvent): void => {
    if (dragging) update(event.clientX);
  };
  const onUp = (event: PointerEvent): void => {
    if (!dragging) return;
    dragging = false;
    el.classList.remove("range--dragging");
    if (el.hasPointerCapture(event.pointerId)) {
      el.releasePointerCapture(event.pointerId);
    }
    const ratio = computeRatio(event.clientX);
    if (ratio !== null) {
      lastRatio = ratio;
    }
    onCommit?.(lastRatio);
  };

  el.addEventListener("pointerdown", onDown);
  el.addEventListener("pointermove", onMove);
  el.addEventListener("pointerup", onUp);
  el.addEventListener("pointercancel", onUp);

  return () => {
    el.removeEventListener("pointerdown", onDown);
    el.removeEventListener("pointermove", onMove);
    el.removeEventListener("pointerup", onUp);
    el.removeEventListener("pointercancel", onUp);
  };
}
