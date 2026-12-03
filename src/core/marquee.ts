import { isVisualVisible, subscribeVisualVisibility } from "../core/visual-visibility";

export function attachMarquee(viewport: HTMLElement, content: HTMLElement): { update: () => void; stop: () => void } {
  let animation: Animation | null = null;
  let frame = 0;
  let tweenFrame = 0;
  let hovered = false;
  let focused = false;
  let previous = "";
  let previousText = "";
  let measureDirty = false;
  let timing: { pause: number; travel: number; distance: number } | null = null;
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const isPaused = (): boolean => hovered || focused;
  const cancelTween = (): void => {
    if (tweenFrame) cancelAnimationFrame(tweenFrame);
    tweenFrame = 0;
  };
  const runTween = (duration: number, onStep: (eased: number) => void): void => {
    cancelTween();
    const start = performance.now();
    const step = (now: number): void => {
      if (!animation) {
        tweenFrame = 0;
        return;
      }
      const progress = Math.min(1, (now - start) / duration);
      onStep(1 - Math.pow(1 - progress, 3));
      tweenFrame = progress < 1 ? requestAnimationFrame(step) : 0;
    };
    tweenFrame = requestAnimationFrame(step);
  };
  const tweenRate = (target: number): void => {
    cancelTween();
    if (!animation) return;
    const startRate = animation.playbackRate;
    if (Math.abs(startRate - target) < 0.01) {
      animation.playbackRate = target;
      return;
    }
    runTween(240, (eased) => {
      if (animation) animation.playbackRate = startRate + (target - startRate) * eased;
    });
  };
  const nudgeIntoView = (target: Element | null): void => {
    if (!animation || !timing || timing.distance < 1 || !target || target === content) return;
    const item = target.closest("button, a") ?? (target !== viewport ? target : null);
    if (!item || !content.contains(item)) return;
    const viewportRect = viewport.getBoundingClientRect();
    const itemRect = item.getBoundingClientRect();
    const edgePad = 12;
    const delta =
      itemRect.left < viewportRect.left + edgePad
        ? viewportRect.left + edgePad - itemRect.left
        : itemRect.right > viewportRect.right - edgePad
          ? viewportRect.right - edgePad - itemRect.right
          : 0;
    if (Math.abs(delta) < 1) return;
    const currentX = new DOMMatrix(getComputedStyle(content).transform).m41;
    const desiredX = Math.max(-timing.distance, Math.min(0, currentX + delta));
    if (Math.abs(desiredX - currentX) < 1) return;
    animation.playbackRate = 0;
    const { pause, travel, distance } = timing;
    const startTime = pause + ((-currentX) / distance) * travel;
    const targetTime = pause + ((-desiredX) / distance) * travel;
    animation.currentTime = startTime;
    runTween(480, (eased) => {
      if (animation) animation.currentTime = startTime + (targetTime - startTime) * eased;
    });
  };
  const onEnter = (): void => {
    hovered = true;
    tweenRate(0);
  };
  const onLeave = (): void => {
    hovered = false;
    if (!isPaused()) tweenRate(1);
  };
  const onPointerOver = (event: PointerEvent): void => {
    if (event.target instanceof Element) nudgeIntoView(event.target);
  };
  const onFocusIn = (event: FocusEvent): void => {
    focused = true;
    tweenRate(0);
    if (event.target instanceof Element) nudgeIntoView(event.target);
  };
  const onFocusOut = (event: FocusEvent): void => {
    const next = event.relatedTarget;
    if (next instanceof Node && viewport.contains(next)) return;
    focused = false;
    if (!isPaused()) tweenRate(1);
  };
  const measure = (): void => {
    if (!isVisualVisible()) {
      frame = 0;
      animation?.cancel();
      animation = null;
      return;
    }
    frame = 0;
    const text = content.textContent;
    if (!measureDirty && text === previousText) return;
    previousText = text;
    measureDirty = false;
    const style = getComputedStyle(content);
    const padding = (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0);
    const clientWidth = viewport.clientWidth;
    const overflow = content.scrollWidth - padding - clientWidth >= 1 && clientWidth > 0;
    const distance = Math.max(0, content.offsetWidth - clientWidth);
    viewport.classList.toggle("marquee--overflow", overflow);
    const key = `${distance}:${content.textContent}:${motion.matches}`;
    if (key === previous) return;
    previous = key;
    cancelTween();
    animation?.cancel();
    animation = null;
    timing = null;
    if (distance < 1 || motion.matches || clientWidth === 0) return;
    const travel = Math.max(2000, distance * 35);
    const pause = 1200;
    const duration = 2 * (travel + pause);
    timing = { pause, travel, distance };
    animation = content.animate([
      { transform: "translateX(0)", offset: 0 },
      { transform: "translateX(0)", offset: pause / duration },
      { transform: `translateX(${-distance}px)`, offset: (pause + travel) / duration },
      { transform: `translateX(${-distance}px)`, offset: (2 * pause + travel) / duration },
      { transform: "translateX(0)", offset: 1 },
    ], { duration, iterations: Infinity, easing: "linear" });
    if (isPaused()) animation.playbackRate = 0;
  };
  const update = (): void => {
    if (!isVisualVisible()) {
      frame = 0;
      return;
    }
    measureDirty = true;
    if (!frame) frame = requestAnimationFrame(measure);
  };
  const observer = new ResizeObserver(update);
  observer.observe(viewport);
  observer.observe(content);
  viewport.addEventListener("pointerenter", onEnter);
  viewport.addEventListener("pointerleave", onLeave);
  viewport.addEventListener("pointerover", onPointerOver);
  viewport.addEventListener("focusin", onFocusIn);
  viewport.addEventListener("focusout", onFocusOut);
  motion.addEventListener("change", update);
  const unlistenVisibility = subscribeVisualVisibility((visible) => {
    if (visible) update();
  });
  update();
  return { update, stop: () => {
    observer.disconnect();
    viewport.removeEventListener("pointerenter", onEnter);
    viewport.removeEventListener("pointerleave", onLeave);
    viewport.removeEventListener("pointerover", onPointerOver);
    viewport.removeEventListener("focusin", onFocusIn);
    viewport.removeEventListener("focusout", onFocusOut);
    motion.removeEventListener("change", update);
    unlistenVisibility();
    if (frame) cancelAnimationFrame(frame);
    cancelTween();
    animation?.cancel();
  } };
}
