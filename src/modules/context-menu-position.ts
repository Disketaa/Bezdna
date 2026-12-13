export function menuPosition(
  x: number,
  y: number,
  width: number,
  height: number,
  viewportWidth: number,
  viewportHeight: number,
  margin = 0,
): { x: number; y: number } {
  const horizontal = Math.min(margin, Math.max(0, (viewportWidth - width) / 2));
  const vertical = Math.min(margin, Math.max(0, (viewportHeight - height) / 2));
  return {
    x: Math.max(horizontal, Math.min(x, viewportWidth - width - horizontal)),
    y: Math.max(vertical, Math.min(y, viewportHeight - height - vertical)),
  };
}
