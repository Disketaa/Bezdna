export function attachRange(
  el: HTMLElement,
  onInput: (ratio: number) => void,
): () => void {
  let dragging = false;

  const update = (clientX: number): void => {
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return;
    const ratio = Math.min(Math.max((clientX - rect.left) / rect.width, 0), 1);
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
    dragging = false;
    el.classList.remove("range--dragging");
    if (el.hasPointerCapture(event.pointerId)) {
      el.releasePointerCapture(event.pointerId);
    }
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