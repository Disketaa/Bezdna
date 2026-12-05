export function animatePress(el: HTMLElement | null): void {
  if (!el) return;
  el.classList.add("is-hover");
  window.setTimeout(() => el.classList.remove("is-hover"), 260);
  el.animate(
    [
      { transform: "scale(1)" },
      { transform: "scale(0.96)", offset: 0.5 },
      { transform: "scale(1)" },
    ],
    { duration: 240, easing: "cubic-bezier(0.2, 0, 0, 1)" },
  );
}
