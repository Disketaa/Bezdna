export function attachMarquee(viewport: HTMLElement, content: HTMLElement): { update: () => void; stop: () => void } {
  let animation: Animation | null = null;
  let frame = 0;
  let previous = "";
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const measure = (): void => {
    frame = 0;
    const style = getComputedStyle(content);
    const padding = (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0);
    const clientWidth = viewport.clientWidth;
    const overflow = content.scrollWidth - padding - clientWidth >= 1 && clientWidth > 0;
    const distance = Math.max(0, content.offsetWidth - clientWidth);
    viewport.classList.toggle("marquee--overflow", overflow);
    const key = `${distance}:${content.textContent}:${motion.matches}`;
    if (key === previous) return;
    previous = key;
    animation?.cancel();
    animation = null;
    if (distance < 1 || motion.matches || clientWidth === 0) return;
    const travel = Math.max(2000, distance * 35);
    const pause = 1200;
    const duration = 2 * (travel + pause);
    animation = content.animate([
      { transform: "translateX(0)", offset: 0 },
      { transform: "translateX(0)", offset: pause / duration },
      { transform: `translateX(${-distance}px)`, offset: (pause + travel) / duration },
      { transform: `translateX(${-distance}px)`, offset: (2 * pause + travel) / duration },
      { transform: "translateX(0)", offset: 1 },
    ], { duration, iterations: Infinity, easing: "linear" });
  };
  const update = (): void => {
    if (!frame) frame = requestAnimationFrame(measure);
  };
  const observer = new ResizeObserver(update);
  observer.observe(viewport);
  observer.observe(content);
  motion.addEventListener("change", update);
  update();
  return { update, stop: () => {
    observer.disconnect();
    motion.removeEventListener("change", update);
    if (frame) cancelAnimationFrame(frame);
    animation?.cancel();
  } };
}
