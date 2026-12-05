const REVEAL_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";

export function animateRiseIn(
  el: HTMLElement | null | undefined,
  offsetY = 6,
  duration = 220,
  delay = 0,
): void {
  if (!el || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  el.animate(
    [
      { opacity: 0, transform: `translateY(${offsetY}px)` },
      { opacity: 1, transform: "translateY(0)" },
    ],
    { duration, delay, easing: REVEAL_EASING, fill: "backwards" },
  );
}

export function animatePositionFrom(el: HTMLElement, previousTop: number): void {
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const offset = previousTop - el.getBoundingClientRect().top;
  if (Math.abs(offset) < 1) return;
  el.animate([{ transform: `translateY(${offset}px)` }, { transform: "translateY(0)" }], {
    duration: 220,
    easing: REVEAL_EASING,
  });
}

export function animatePageTransition(element: HTMLElement, direction: number): void {
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  element.getAnimations().forEach((animation) => animation.cancel());
  element.animate(
    [
      { opacity: 0, transform: `translateX(${direction * 24}px)` },
      { opacity: 1, transform: "translateX(0)" },
    ],
    { duration: 220, easing: REVEAL_EASING },
  );
}

export function animateHeightFrom(
  el: HTMLElement | null | undefined,
  previousHeight: number,
  duration = 220,
): Animation | null {
  if (!el || previousHeight < 0 || window.matchMedia("(prefers-reduced-motion: reduce)").matches)
    return null;
  const nextHeight = el.getBoundingClientRect().height;
  if (Math.abs(nextHeight - previousHeight) < 2) return null;
  return el.animate([{ height: `${previousHeight}px` }, { height: `${nextHeight}px` }], {
    duration,
    easing: REVEAL_EASING,
  });
}
