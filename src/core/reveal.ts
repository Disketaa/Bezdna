import { isVisualVisible } from "./visual-visibility.ts";

const REVEAL_SELECTOR = ".reveal-outline";
const REVEAL_PROXIMITY_PX = 160;

/**
 * Tracks pointer movement globally and illuminates `.reveal-outline` borders
 * near the cursor (Windows 10 Fluent Reveal flashlight effect).
 */
export function initRevealOutline(): () => void {
  let rafId = 0;
  let pointerX = 0;
  let pointerY = 0;
  let pointerActive = false;
  const activeState = new WeakMap<HTMLElement, boolean>();

  const isDisabled = (): boolean =>
    document.documentElement.hasAttribute("data-no-reveal") ||
    document.documentElement.hasAttribute("data-layout-inspector-active");

  const flush = (): void => {
    if (!isVisualVisible()) {
      rafId = 0;
      return;
    }
    rafId = 0;
    const targets = document.querySelectorAll<HTMLElement>(REVEAL_SELECTOR);
    if (!pointerActive || isDisabled()) {
      for (const el of targets) {
        if (activeState.get(el)) {
          activeState.set(el, false);
          el.style.setProperty("--reveal-opacity", "0");
        }
      }
      return;
    }

    const items: Array<{ el: HTMLElement; rect: DOMRect }> = [];
    for (const el of targets) {
      const rect = el.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        items.push({ el, rect });
      }
    }

    for (const { el, rect } of items) {
      const dx = Math.max(rect.left - pointerX, 0, pointerX - rect.right);
      const dy = Math.max(rect.top - pointerY, 0, pointerY - rect.bottom);
      const near = dx <= REVEAL_PROXIMITY_PX && dy <= REVEAL_PROXIMITY_PX;

      if (near) {
        activeState.set(el, true);
        el.style.setProperty("--reveal-x", `${(pointerX - rect.left).toFixed(1)}px`);
        el.style.setProperty("--reveal-y", `${(pointerY - rect.top).toFixed(1)}px`);
        if (
          el.style.getPropertyValue("--reveal-opacity") !== "1" ||
          el.style.getPropertyPriority("--reveal-opacity") !== ""
        ) {
          el.style.setProperty("--reveal-opacity", "1");
        }
      } else if (activeState.get(el)) {
        activeState.set(el, false);
        el.style.setProperty("--reveal-opacity", "0");
      }
    }
  };

  const schedule = (): void => {
    if (!isVisualVisible() || rafId) return;
    rafId = requestAnimationFrame(flush);
  };

  const onPointerMove = (event: PointerEvent): void => {
    pointerX = event.clientX;
    pointerY = event.clientY;
    pointerActive = true;
    if (!isDisabled()) schedule();
  };

  const onPointerLeave = (): void => {
    if (!pointerActive) return;
    pointerActive = false;
    schedule();
  };

  const onScroll = (): void => {
    if (pointerActive && !isDisabled()) {
      schedule();
    }
  };

  window.addEventListener("pointermove", onPointerMove, { passive: true });
  document.addEventListener("pointerleave", onPointerLeave);
  window.addEventListener("blur", onPointerLeave);
  window.addEventListener("scroll", onScroll, { capture: true, passive: true });
  const observer = new MutationObserver(schedule);
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-no-reveal", "data-layout-inspector-active"],
  });

  return () => {
    if (rafId) {
      cancelAnimationFrame(rafId);
      rafId = 0;
    }
    window.removeEventListener("pointermove", onPointerMove);
    document.removeEventListener("pointerleave", onPointerLeave);
    window.removeEventListener("blur", onPointerLeave);
    window.removeEventListener("scroll", onScroll, true);
    observer.disconnect();
  };
}
