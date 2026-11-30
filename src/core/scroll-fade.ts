export function syncScrollFade(element: HTMLElement, enabled = true): void {
  const scrollable = enabled && element.scrollHeight > element.clientHeight;
  element.classList.toggle("scroll-fade--top", scrollable && element.scrollTop > 1);
  element.classList.toggle("scroll-fade--bottom", scrollable && element.scrollTop + element.clientHeight < element.scrollHeight - 1);
}
