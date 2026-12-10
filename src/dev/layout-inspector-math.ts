export const LAYOUT_INSPECTOR_MIN_ZOOM = 0.001;
export const LAYOUT_INSPECTOR_MAX_ZOOM = 1000;
const WHEEL_ZOOM_SENSITIVITY = 0.0015;

export interface LayoutViewport {
  scale: number;
  x: number;
  y: number;
}

export function clampInspectorZoom(scale: number): number {
  return Math.min(LAYOUT_INSPECTOR_MAX_ZOOM, Math.max(LAYOUT_INSPECTOR_MIN_ZOOM, scale));
}

export function inspectorWheelZoom(deltaY: number): number {
  return Math.exp(-deltaY * WHEEL_ZOOM_SENSITIVITY);
}

/** Scaling around a fixed screen point keeps the content under the cursor
stable, so the grid and the layout never drift apart during zooming. */
export function zoomTowardsPoint(
  view: LayoutViewport,
  nextScale: number,
  pointX: number,
  pointY: number,
): LayoutViewport {
  const scale = clampInspectorZoom(nextScale);
  if (scale === view.scale) return view;
  const ratio = scale / view.scale;
  return { scale, x: pointX - (pointX - view.x) * ratio, y: pointY - (pointY - view.y) * ratio };
}

export function panInspector(view: LayoutViewport, deltaX: number, deltaY: number): LayoutViewport {
  return { scale: view.scale, x: view.x + deltaX, y: view.y + deltaY };
}
