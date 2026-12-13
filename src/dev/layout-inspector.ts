import { devT } from "./translations";
import { layoutInspectorShortcuts, matchesShortcut } from "../core/shortcuts";
import {
  clampInspectorZoom,
  inspectorWheelZoom,
  panInspector,
  zoomTowardsPoint,
  type LayoutViewport,
} from "./layout-inspector-math";
import "./layout-inspector.css";

interface LayoutInspectorOptions {
  trigger: HTMLElement;
  onActiveChange: (active: boolean) => void;
}

interface SavedLayout {
  transform: string;
  transformOrigin: string;
  titlebarPointerEvents: string;
  triggerPointerEvents: string;
  focusedElement: HTMLElement | null;
}

const DOUBLE_CLICK_DELAY = 220;
const GRID_SIZE = 4;
const STORAGE_KEY = "bezdna.dev.layout-inspector";
type Guide = { axis: "x" | "y"; position: number };
type ElementRect = {
  x: number;
  y: number;
  width: number;
  height: number;
  color: number;
  name: string;
};
type MeasurementSnap = {
  position: number;
  element: HTMLElement | null;
  edge: { rect: ElementRect; axis: "x" | "y" } | null;
};

function loadInspectorState(): {
  view: LayoutViewport;
  gridVisible: boolean;
  guidesVisible: boolean;
  elementsVisible: boolean;
  containersVisible: boolean;
  guides: Guide[];
} {
  const defaults = {
    view: { scale: 1, x: 0, y: 0 },
    gridVisible: true,
    guidesVisible: true,
    elementsVisible: true,
    containersVisible: false,
    guides: [] as Guide[],
  };
  try {
    const data = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    if (!data || typeof data !== "object") return defaults;
    const v = data.view;
    if (
      v &&
      [v.scale, v.x, v.y].every((n: unknown) => typeof n === "number" && Number.isFinite(n)) &&
      v.scale > 0
    ) {
      defaults.view = {
        scale: clampInspectorZoom(v.scale),
        x: Math.max(-1e7, Math.min(1e7, v.x)),
        y: Math.max(-1e7, Math.min(1e7, v.y)),
      };
    }
    if (typeof data.gridVisible === "boolean") defaults.gridVisible = data.gridVisible;
    if (typeof data.guidesVisible === "boolean") defaults.guidesVisible = data.guidesVisible;
    if (typeof data.elementsVisible === "boolean") defaults.elementsVisible = data.elementsVisible;
    if (typeof data.containersVisible === "boolean")
      defaults.containersVisible = data.containersVisible;
    if (Array.isArray(data.guides)) {
      defaults.guides = data.guides
        .filter(
          (g: Guide) =>
            g &&
            (g.axis === "x" || g.axis === "y") &&
            typeof g.position === "number" &&
            Number.isFinite(g.position) &&
            Math.abs(g.position) < 1e7,
        )
        .slice(0, 500);
    }
  } catch {
    /* Storage may be unavailable or contain invalid data. */
  }
  return defaults;
}

/** Development-only viewport inspector. It owns every listener, style mutation
and the grid overlay so the application shell stays free of inspector state. */
export function initLayoutInspector({
  trigger,
  onActiveChange,
}: LayoutInspectorOptions): () => void {
  const app = document.querySelector<HTMLElement>("#app");
  if (!app) return () => {};

  const titlebar = app.querySelector<HTMLElement>("window-titlebar");
  const initial = loadInspectorState();
  let active = false;
  let gridVisible = initial.gridVisible;
  let guidesVisible = initial.guidesVisible;
  let elementsVisible = initial.elementsVisible;
  let containersVisible = initial.containersVisible;
  let guides = initial.guides;
  const guideElements = new Map<Guide, HTMLDivElement>();
  let guideDrag: { pointerId: number; guide: Guide; before: Guide[] } | null = null;
  const guideHistory: Guide[][] = [];
  let saveTimer = 0;
  let overlay: HTMLDivElement | null = null;
  let view: LayoutViewport = initial.view;
  let drag: { pointerId: number; x: number; y: number } | null = null;
  let measurement: {
    pointerId: number;
    x: number;
    y: number;
    clientX: number;
    clientY: number;
    startSnaps: MeasurementSnap[];
  } | null = null;
  let clickTimer = 0;
  let viewRaf = 0;
  let saved: SavedLayout | null = null;
  let lastPointer: PointerEvent | null = null;
  let elementRects: ElementRect[] = [];
  let elementsDirty = true;
  let elementObserver: MutationObserver | null = null;
  let elementResizeObserver: ResizeObserver | null = null;
  const externalDialogs = new Map<HTMLElement, { transform: string; transformOrigin: string }>();
  const elementColors = [
    "--dev-color-layout-element",
    "--dev-color-layout-text",
    "--dev-color-layout-icon",
    "--dev-color-layout-container",
  ];
  const isRectVisible = (rect: ElementRect): boolean =>
    rect.color === 3 ? containersVisible : elementsVisible;

  const save = (): void => {
    window.clearTimeout(saveTimer);
    try {
      localStorage.setItem(
        STORAGE_KEY,
        JSON.stringify({
          view,
          gridVisible,
          guidesVisible,
          elementsVisible,
          containersVisible,
          guides,
        }),
      );
    } catch {
      /* The inspector remains usable without local storage. */
    }
  };

  const scheduleSave = (): void => {
    window.clearTimeout(saveTimer);
    saveTimer = window.setTimeout(save, 250);
  };

  const snapshotGuides = (): Guide[] => guides.map((guide) => ({ ...guide }));

  const snapToGrid = (coordinate: number, offset: number): number =>
    Math.round((coordinate - offset) / view.scale / GRID_SIZE) * GRID_SIZE;

  const snapMeasurement = (
    coordinate: number,
    axis: "x" | "y",
    crossCoordinate: number,
  ): MeasurementSnap => {
    const offset = axis === "x" ? view.x : view.y;
    const position = (coordinate - offset) / view.scale;
    let nearest = snapToGrid(coordinate, offset);
    let element: HTMLElement | null = null;
    let snappedEdge: MeasurementSnap["edge"] = null;
    let threshold = 8 / view.scale;
    if (guidesVisible) {
      const extent = axis === "x" ? app.offsetWidth : app.offsetHeight;
      for (const candidate of [
        ...[0, 0.5, 1].map((fraction) => ({
          position: extent * fraction,
          element:
            overlay?.querySelector<HTMLElement>(
              `.layout-inspector__center-guide--${axis}[data-fraction="${fraction}"]`,
            ) ?? null,
        })),
        ...guides
          .filter((guide) => guide.axis === axis)
          .map((guide) => ({
            position: guide.position,
            element: guideElements.get(guide) ?? null,
          })),
      ]) {
        const distance = Math.abs(position - candidate.position);
        if (distance <= threshold) {
          nearest = candidate.position;
          element = candidate.element;
          threshold = distance;
        }
      }
    }
    if (containersVisible || elementsVisible) {
      const crossOffset = axis === "x" ? view.y : view.x;
      const crossPosition = (crossCoordinate - crossOffset) / view.scale;
      const margin = 8 / view.scale;
      for (const rect of elementRects) {
        if (!isRectVisible(rect)) continue;
        const crossStart = axis === "x" ? rect.y : rect.x;
        const crossEnd = crossStart + (axis === "x" ? rect.height : rect.width);
        if (crossPosition < crossStart - margin || crossPosition > crossEnd + margin) continue;
        const start = axis === "x" ? rect.x : rect.y;
        const size = axis === "x" ? rect.width : rect.height;
        for (const edge of [start, start + size]) {
          const distance = Math.abs(position - edge);
          if (distance < threshold) {
            nearest = edge;
            element = null;
            snappedEdge = { rect, axis };
            threshold = distance;
          }
        }
      }
    }
    return { position: nearest, element, edge: snappedEdge };
  };

  const clearMeasurementHighlights = (): void => {
    overlay?.querySelectorAll(".layout-inspector__guide--snapped").forEach((element) => {
      element.classList.remove("layout-inspector__guide--snapped");
    });
    overlay?.querySelector(".layout-inspector__snap-edges")?.replaceChildren();
  };

  const highlightMeasurementSnaps = (snaps: MeasurementSnap[]): void => {
    clearMeasurementHighlights();
    const layer = overlay?.querySelector<HTMLElement>(".layout-inspector__snap-edges");
    for (const snap of snaps) {
      snap.element?.classList.add("layout-inspector__guide--snapped");
      if (!layer || !snap.edge || !isRectVisible(snap.edge.rect)) continue;
      const { rect, axis } = snap.edge;
      const edge = document.createElement("div");
      edge.className = `layout-inspector__snap-edge layout-inspector__snap-edge--${axis}`;
      edge.style.background = `var(${elementColors[rect.color]})`;
      edge.style.left = `${view.x + (axis === "x" ? snap.position : rect.x) * view.scale}px`;
      edge.style.top = `${view.y + (axis === "y" ? snap.position : rect.y) * view.scale}px`;
      if (axis === "x") edge.style.height = `${rect.height * view.scale}px`;
      else edge.style.width = `${rect.width * view.scale}px`;
      layer.append(edge);
    }
  };

  const rememberGuides = (before: Guide[]): void => {
    if (JSON.stringify(before) === JSON.stringify(guides)) return;
    guideHistory.push(before);
    if (guideHistory.length > 100) guideHistory.shift();
  };

  const showGuideInfo = (guide: Guide, x: number, y: number): void => {
    const info = overlay?.querySelector<HTMLElement>(".layout-inspector__guide-info");
    if (!info) return;
    const extent = guide.axis === "x" ? app.offsetWidth : app.offsetHeight;
    const format = (value: number): string => String(Math.round(value * 100) / 100);
    const values = info.querySelectorAll<HTMLElement>(".layout-inspector__guide-value");
    if (values[0]) values[0].textContent = format(guide.position);
    if (values[1]) values[1].textContent = format(extent - guide.position);
    info.classList.toggle("layout-inspector__guide-info--vertical", guide.axis === "y");
    info.hidden = false;
    const rect = info.getBoundingClientRect();
    info.style.left = `${Math.max(0, Math.min(x + 16, window.innerWidth - rect.width))}px`;
    info.style.top = `${Math.max(0, Math.min(y + 16, window.innerHeight - rect.height))}px`;
  };

  const hideGuideInfo = (): void => {
    const info = overlay?.querySelector<HTMLElement>(".layout-inspector__guide-info");
    if (info) info.hidden = true;
  };

  const renderElements = (): void => {
    const canvas = overlay?.querySelector<HTMLCanvasElement>(".layout-inspector__elements");
    if (!canvas) return;
    canvas.hidden = !elementsVisible && !containersVisible;
    if (canvas.hidden) return;
    if (elementsDirty) {
      elementsDirty = false;
      elementRects = [];
      const addRect = (rect: DOMRect, color: number, element: Element): void => {
        if (!rect.width || !rect.height) return;
        elementRects.push({
          x: (rect.left - view.x) / view.scale,
          y: (rect.top - view.y) / view.scale,
          width: rect.width / view.scale,
          height: rect.height / view.scale,
          color,
          name: `${element.localName}${element.id ? `#${element.id}` : ""}${Array.from(element.classList, (name) => `.${name}`).join("")}`,
        });
      };
      const filter: NodeFilter = {
        acceptNode: (node) => {
          if (!(node instanceof Element)) return NodeFilter.FILTER_ACCEPT;
          if (
            node.matches(
              "canvas, script, style, [hidden], .ambient-glow, [class*='-glow'], [class*='__glow'], [class*='__glow-']",
            ) ||
            (node instanceof SVGElement && node.tagName.toLowerCase() !== "svg")
          )
            return NodeFilter.FILTER_REJECT;
          const style = getComputedStyle(node);
          if (style.display === "none" || style.visibility === "hidden")
            return NodeFilter.FILTER_REJECT;
          return NodeFilter.FILTER_ACCEPT;
        },
      };
      const range = document.createRange();
      const visible = (element: HTMLElement): boolean => {
        const style = getComputedStyle(element);
        return (
          style.display !== "none" &&
          style.visibility !== "hidden" &&
          element.getClientRects().length > 0
        );
      };
      const dialogs = Array.from(document.querySelectorAll<HTMLElement>('[role="dialog"]'));
      const dialog = dialogs.reverse().find(visible);
      const root = dialog ?? app;
      for (const currentRoot of [root, ...externalDialogs.keys()].filter(
        (item, index, all) => all.indexOf(item) === index,
      )) {
        const walker = document.createTreeWalker(
          currentRoot,
          NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT,
          filter,
        );
        let current: Node | null = currentRoot === app ? walker.nextNode() : currentRoot;
        while (current) {
          const node = current;
          if (node instanceof Element) {
            if (
              node.matches(
                "button, input, select, textarea, img, svg, .mask-icon, [class$='__icon']",
              )
            ) {
              const color = node.matches("img, svg, .mask-icon, [class$='__icon']") ? 2 : 0;
              for (const rect of node.getClientRects()) addRect(rect, color, node);
            } else if (node.matches("div, nav, main, aside, section, article, header, footer")) {
              for (const rect of node.getClientRects()) addRect(rect, 3, node);
            }
          } else if (node.textContent?.trim()) {
            range.selectNodeContents(node);
            if (node.parentElement) {
              for (const rect of range.getClientRects()) addRect(rect, 1, node.parentElement);
            }
          }
          current = walker.nextNode();
        }
      }
      elementRects.sort((a, b) => Number(b.color === 3) - Number(a.color === 3));
    }
    const ratio = window.devicePixelRatio || 1;
    const width = Math.round(window.innerWidth * ratio);
    const height = Math.round(window.innerHeight * ratio);
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, width, height);
    const styles = getComputedStyle(document.documentElement);
    const colors = elementColors.map((name) => styles.getPropertyValue(name).trim());
    for (const rect of elementRects) {
      if (!isRectVisible(rect)) continue;
      const x = (view.x + rect.x * view.scale) * ratio;
      const y = (view.y + rect.y * view.scale) * ratio;
      const w = rect.width * view.scale * ratio;
      const h = rect.height * view.scale * ratio;
      if (x + w <= 0 || y + h <= 0 || x >= width || y >= height) continue;
      ctx.fillStyle = colors[rect.color] ?? "transparent";
      ctx.globalAlpha = rect.color === 3 ? 0.025 : 0.22;
      ctx.fillRect(x, y, w, h);
      if (rect.color === 3) {
        ctx.globalAlpha = 0.65;
        ctx.strokeStyle = colors[rect.color] ?? "transparent";
        ctx.lineWidth = Math.max(1, ratio);
        ctx.strokeRect(x, y, w, h);
      }
    }
    ctx.globalAlpha = 1;
  };

  const showElementInfo = (event: PointerEvent, alt = event.altKey): void => {
    const info = overlay?.querySelector<HTMLElement>(".layout-inspector__element-info");
    const highlight = overlay?.querySelector<HTMLElement>(".layout-inspector__element-highlight");
    if (!info || !highlight) return;
    info.hidden = true;
    highlight.hidden = true;
    if (!alt || drag || guideDrag || measurement || event.target !== overlay) return;
    const x = (event.clientX - view.x) / view.scale;
    const y = (event.clientY - view.y) / view.scale;
    let hit: (typeof elementRects)[number] | undefined;
    for (const rect of elementRects) {
      if (!isRectVisible(rect)) continue;
      if (x < rect.x || y < rect.y || x > rect.x + rect.width || y > rect.y + rect.height) continue;
      if (!hit || rect.width * rect.height < hit.width * hit.height) hit = rect;
    }
    if (!hit) return;
    highlight.hidden = false;
    highlight.style.left = `${view.x + hit.x * view.scale}px`;
    highlight.style.top = `${view.y + hit.y * view.scale}px`;
    highlight.style.width = `${hit.width * view.scale}px`;
    highlight.style.height = `${hit.height * view.scale}px`;
    info.dataset.elementName = hit.name;
    const formatSize = (value: number): string => String(Math.round(value * 100) / 100);
    info.textContent = `${hit.name}\n${formatSize(hit.width)} × ${formatSize(hit.height)}`;
    info.hidden = false;
    const bounds = info.getBoundingClientRect();
    info.style.left = `${Math.max(0, Math.min(event.clientX + 16, window.innerWidth - bounds.width))}px`;
    info.style.top = `${Math.max(0, Math.min(event.clientY + 16, window.innerHeight - bounds.height))}px`;
  };

  const renderGrid = (): void => {
    const canvas = overlay?.querySelector<HTMLCanvasElement>(".layout-inspector__grid");
    if (!canvas) return;
    const visible = gridVisible && view.scale > 0.25 && view.scale <= 64;
    canvas.hidden = !visible;
    if (!visible) return;
    const ratio = window.devicePixelRatio || 1;
    const width = Math.round(window.innerWidth * ratio);
    const height = Math.round(window.innerHeight * ratio);
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, width, height);
    const color = getComputedStyle(document.documentElement)
      .getPropertyValue("--dev-color-interaction")
      .trim();
    ctx.fillStyle = color;
    const step = GRID_SIZE * view.scale;
    const thickness = Math.max(1, Math.round(ratio));
    for (const axis of ["x", "y"] as const) {
      const offset = axis === "x" ? view.x : view.y;
      const extent = axis === "x" ? window.innerWidth : window.innerHeight;
      const start = Math.ceil(-offset / step);
      const end = Math.floor((extent - offset) / step);
      for (let i = start; i <= end; i++) {
        ctx.globalAlpha = i % 2 === 0 ? 0.16 : 0.06;
        const pixel = Math.round((offset + i * step) * ratio);
        if (axis === "x") ctx.fillRect(pixel, 0, thickness, height);
        else ctx.fillRect(0, pixel, width, thickness);
      }
    }
    ctx.globalAlpha = 1;
  };

  const renderRulers = (): void => {
    if (!overlay) return;
    for (const axis of ["x", "y"] as const) {
      const ruler = overlay.querySelector<HTMLElement>(`.layout-inspector__ruler--${axis}`);
      if (!ruler) continue;
      ruler.replaceChildren();
      const offset = axis === "x" ? view.x : view.y;
      const extent = axis === "x" ? window.innerWidth : window.innerHeight;
      const step = GRID_SIZE * 2 ** Math.max(0, Math.ceil(Math.log2(4 / (GRID_SIZE * view.scale))));
      const labelEvery = 2 ** Math.max(0, Math.ceil(Math.log2(64 / (step * view.scale))));
      const start = Math.ceil(-offset / view.scale / step);
      const end = Math.floor((extent - offset) / view.scale / step);
      for (let i = start; i <= end; i++) {
        const tick = document.createElement("span");
        tick.className = "layout-inspector__tick";
        tick.style.setProperty("--tick-position", `${offset + i * step * view.scale}px`);
        if (i % labelEvery === 0) {
          tick.classList.add("layout-inspector__tick--major");
          tick.textContent = String(i * step);
        }
        ruler.append(tick);
      }
    }
  };

  const renderGuides = (): void => {
    const layer = overlay?.querySelector<HTMLElement>(".layout-inspector__guides");
    if (!layer) return;
    layer.hidden = !guidesVisible;
    for (const [guide, element] of guideElements) {
      if (!guides.includes(guide)) {
        element.remove();
        guideElements.delete(guide);
      }
    }
    for (const axis of ["x", "y"] as const) {
      const extent = axis === "x" ? app.offsetWidth : app.offsetHeight;
      const offset = axis === "x" ? view.x : view.y;
      for (const fixed of layer.querySelectorAll<HTMLElement>(
        `.layout-inspector__center-guide--${axis}`,
      )) {
        fixed.style.setProperty(
          "--guide-position",
          `${offset + extent * Number(fixed.dataset.fraction) * view.scale}px`,
        );
      }
    }
    if (!guidesVisible) return;
    for (const guide of guides) {
      let line = guideElements.get(guide);
      if (line) {
        line.classList.toggle("layout-inspector__guide--active", guideDrag?.guide === guide);
        line.style.setProperty(
          "--guide-position",
          `${(guide.axis === "x" ? view.x : view.y) + guide.position * view.scale}px`,
        );
        continue;
      }
      line = document.createElement("div");
      guideElements.set(guide, line);
      line.className = `layout-inspector__guide layout-inspector__guide--${guide.axis}`;
      line.classList.toggle("layout-inspector__guide--active", guideDrag?.guide === guide);
      line.style.setProperty(
        "--guide-position",
        `${(guide.axis === "x" ? view.x : view.y) + guide.position * view.scale}px`,
      );
      line.addEventListener("pointermove", (event) => {
        if (!guideDrag) showGuideInfo(guide, event.clientX, event.clientY);
      });
      line.addEventListener("pointerleave", () => {
        if (!guideDrag) hideGuideInfo();
      });
      line.addEventListener("pointerdown", (event) => {
        if (event.detail >= 2 && event.button === 0) {
          event.preventDefault();
          event.stopPropagation();
          removeGuide(guide);
        } else {
          startGuideDrag(event, guide);
        }
      });
      line.addEventListener("dblclick", () => removeGuide(guide));
      layer.append(line);
    }
  };

  const removeGuide = (guide: Guide, record = true): void => {
    const before = snapshotGuides();
    guides = guides.filter((item) => item !== guide);
    if (record) rememberGuides(before);
    hideGuideInfo();
    renderGuides();
    scheduleSave();
  };

  const startGuideDrag = (event: PointerEvent, guide: Guide, before = snapshotGuides()): void => {
    if (event.button !== 0 || !overlay) return;
    event.preventDefault();
    event.stopPropagation();
    guideDrag = { pointerId: event.pointerId, guide, before };
    showGuideInfo(guide, event.clientX, event.clientY);
    overlay.setPointerCapture(event.pointerId);
    renderGuides();
  };

  const renderMeasurement = (): void => {
    if (!measurement) return;
    const line = overlay?.querySelector<HTMLElement>(".layout-inspector__measurement");
    const label = line?.querySelector<HTMLElement>("span");
    if (!line || !label) return;
    const x = snapMeasurement(measurement.clientX, "x", measurement.clientY);
    const y = snapMeasurement(measurement.clientY, "y", measurement.clientX);
    highlightMeasurementSnaps([...measurement.startSnaps, x, y]);
    const dx = x.position - measurement.x;
    const dy = y.position - measurement.y;
    const vertical = Math.abs(dy) > Math.abs(dx);
    const distance = vertical ? dy : dx;
    const start = vertical ? measurement.y : measurement.x;
    const end = vertical ? y.position : x.position;
    const offGrid = (value: number): boolean =>
      Math.abs(value - Math.round(value / GRID_SIZE) * GRID_SIZE) > 0.001;
    line.hidden = Math.abs(distance) < 0.001;
    line.classList.toggle("layout-inspector__measurement--vertical", vertical);
    line.classList.toggle(
      "layout-inspector__measurement--off-grid",
      offGrid(start) || offGrid(end),
    );
    line.style.left = `${view.x + (measurement.x + (vertical ? 0 : Math.min(0, distance))) * view.scale}px`;
    line.style.top = `${view.y + (measurement.y + (vertical ? Math.min(0, distance) : 0)) * view.scale}px`;
    line.style.setProperty("--measurement-length", `${Math.abs(distance) * view.scale}px`);
    label.textContent = String(Math.round(Math.abs(distance) * 100) / 100);
  };

  const applyView = (): void => {
    viewRaf = 0;
    // 2D transform without will-change keeps Chromium rasterizing at the zoomed scale.
    app.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`;
    for (const dialog of externalDialogs.keys()) {
      dialog.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`;
    }
    if (overlay) {
      renderElements();
      overlay.style.setProperty(
        "--layout-inspector-opacity",
        String(Math.min(1, Math.max(0, (view.scale - 0.25) / 0.5))),
      );
      renderGrid();
      renderRulers();
      renderGuides();
      renderMeasurement();
    }
  };

  const scheduleView = (): void => {
    if (!viewRaf) viewRaf = requestAnimationFrame(applyView);
    scheduleSave();
  };

  const onWheel = (event: WheelEvent): void => {
    event.preventDefault();
    view = zoomTowardsPoint(
      view,
      view.scale * inspectorWheelZoom(event.deltaY),
      event.clientX,
      event.clientY,
    );
    scheduleView();
  };

  const onPointerDown = (event: PointerEvent): void => {
    event.stopPropagation();
    if (!overlay || (event.button !== 0 && event.button !== 1 && event.button !== 2)) return;
    const elementInfo = overlay.querySelector<HTMLElement>(".layout-inspector__element-info");
    if (elementInfo) elementInfo.hidden = true;
    event.preventDefault();
    overlay.setPointerCapture(event.pointerId);
    if (event.button === 2) {
      const x = snapMeasurement(event.clientX, "x", event.clientY);
      const y = snapMeasurement(event.clientY, "y", event.clientX);
      measurement = {
        pointerId: event.pointerId,
        x: x.position,
        y: y.position,
        clientX: event.clientX,
        clientY: event.clientY,
        startSnaps: [x, y],
      };
      hideGuideInfo();
      renderMeasurement();
      return;
    }
    drag = { pointerId: event.pointerId, x: event.clientX, y: event.clientY };
    overlay.classList.add("layout-inspector--dragging");
  };

  const isOverGuideRuler = (event: PointerEvent, guide: Guide): boolean => {
    const ruler = overlay?.querySelector<HTMLElement>(
      `.layout-inspector__ruler--${guide.axis === "x" ? "y" : "x"}`,
    );
    if (!ruler) return false;
    const rect = ruler.getBoundingClientRect();
    return (
      event.clientX >= rect.left &&
      event.clientX <= rect.right &&
      event.clientY >= rect.top &&
      event.clientY <= rect.bottom
    );
  };

  const onPointerMove = (event: PointerEvent): void => {
    lastPointer = event;
    showElementInfo(event);
    if (measurement?.pointerId === event.pointerId) {
      measurement.clientX = event.clientX;
      measurement.clientY = event.clientY;
      renderMeasurement();
      return;
    }
    if (guideDrag?.pointerId === event.pointerId) {
      const axis = guideDrag.guide.axis;
      overlay?.classList.toggle(
        "layout-inspector--deleting-guide",
        isOverGuideRuler(event, guideDrag.guide),
      );
      guideDrag.guide.position =
        Math.round(
          (axis === "x" ? event.clientX - view.x : event.clientY - view.y) / view.scale / GRID_SIZE,
        ) * GRID_SIZE;
      showGuideInfo(guideDrag.guide, event.clientX, event.clientY);
      scheduleView();
      return;
    }
    if (!drag || drag.pointerId !== event.pointerId) return;
    view = panInspector(view, event.clientX - drag.x, event.clientY - drag.y);
    drag.x = event.clientX;
    drag.y = event.clientY;
    scheduleView();
  };

  const endDrag = (event: PointerEvent): void => {
    if (measurement?.pointerId === event.pointerId) {
      measurement = null;
      clearMeasurementHighlights();
      const line = overlay?.querySelector<HTMLElement>(".layout-inspector__measurement");
      if (line) line.hidden = true;
      if (overlay?.hasPointerCapture(event.pointerId))
        overlay.releasePointerCapture(event.pointerId);
      return;
    }
    if (guideDrag?.pointerId === event.pointerId) {
      const { guide, before } = guideDrag;
      guideDrag = null;
      renderGuides();
      overlay?.classList.remove("layout-inspector--deleting-guide");
      if (event.type === "pointerup" && isOverGuideRuler(event, guide)) removeGuide(guide, false);
      else scheduleSave();
      rememberGuides(before);
      hideGuideInfo();
      if (overlay?.hasPointerCapture(event.pointerId))
        overlay.releasePointerCapture(event.pointerId);
      return;
    }
    if (!drag || drag.pointerId !== event.pointerId) return;
    drag = null;
    overlay?.classList.remove("layout-inspector--dragging");
    if (overlay?.hasPointerCapture(event.pointerId)) overlay.releasePointerCapture(event.pointerId);
  };

  const blockInput = (event: Event): void => {
    event.preventDefault();
  };

  const enable = (): void => {
    if (active) return;
    active = true;
    saved = {
      transform: app.style.transform,
      transformOrigin: app.style.transformOrigin,
      titlebarPointerEvents: titlebar?.style.pointerEvents ?? "",
      triggerPointerEvents: trigger.style.pointerEvents,
      focusedElement: document.activeElement instanceof HTMLElement ? document.activeElement : null,
    };

    overlay = document.createElement("div");
    overlay.className = "layout-inspector";
    const elements = document.createElement("canvas");
    elements.className = "layout-inspector__elements";
    overlay.append(elements);
    const grid = document.createElement("canvas");
    grid.className = "layout-inspector__grid";
    overlay.append(grid);
    overlay.tabIndex = 0;
    overlay.contentEditable = "true";
    overlay.spellcheck = false;
    overlay.setAttribute("role", "application");
    overlay.setAttribute("aria-label", devT("layoutInspector"));
    overlay.addEventListener("wheel", onWheel, { passive: false });
    overlay.addEventListener("pointerdown", onPointerDown);
    overlay.addEventListener("pointermove", onPointerMove);
    overlay.addEventListener("pointerleave", () => {
      lastPointer = null;
      const info = overlay?.querySelector<HTMLElement>(".layout-inspector__element-info");
      if (info) info.hidden = true;
      const highlight = overlay?.querySelector<HTMLElement>(".layout-inspector__element-highlight");
      if (highlight) highlight.hidden = true;
    });
    overlay.addEventListener(
      "pointerdown",
      (event) => {
        if (!event.altKey) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        if (event.button === 2) {
          showElementInfo(event);
          const info = overlay?.querySelector<HTMLElement>(".layout-inspector__element-info");
          if (info && !info.hidden && info.dataset.elementName) {
            void navigator.clipboard
              .writeText(info.dataset.elementName)
              .then(() => {
                const highlight = overlay?.querySelector<HTMLElement>(
                  ".layout-inspector__element-highlight",
                );
                if (
                  !highlight ||
                  highlight.hidden ||
                  window.matchMedia("(prefers-reduced-motion: reduce)").matches
                )
                  return;
                highlight.animate(
                  [
                    {
                      backgroundColor:
                        "color-mix(in srgb, var(--dev-color-layout-text) 45%, transparent)",
                    },
                    {
                      backgroundColor:
                        "color-mix(in srgb, var(--dev-color-layout-text) 9%, transparent)",
                    },
                  ],
                  { duration: 450, easing: "ease-out" },
                );
              })
              .catch((error: unknown) => {
                console.warn("Could not copy the inspected element", error);
              });
          }
        }
      },
      true,
    );
    overlay.addEventListener(
      "click",
      (event) => {
        if (!event.altKey) return;
        event.preventDefault();
        event.stopImmediatePropagation();
      },
      true,
    );
    overlay.addEventListener("pointerup", endDrag);
    overlay.addEventListener("pointercancel", endDrag);
    overlay.addEventListener("lostpointercapture", endDrag);
    overlay.addEventListener("beforeinput", blockInput);
    overlay.addEventListener("paste", blockInput);
    overlay.addEventListener("drop", blockInput);
    overlay.addEventListener("dragover", blockInput);
    overlay.addEventListener("contextmenu", blockInput);
    overlay.addEventListener("click", (event) => event.stopPropagation());

    const controls = document.createElement("div");
    controls.className = "layout-inspector__controls";
    controls.contentEditable = "false";
    controls.addEventListener("pointerdown", (event) => event.stopPropagation());
    controls.addEventListener(
      "wheel",
      (event) => {
        event.preventDefault();
        event.stopPropagation();
      },
      { passive: false },
    );

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "layout-inspector__btn";
    closeBtn.textContent = devT("close");
    closeBtn.addEventListener("click", disable);

    const settings = document.createElement("div");
    settings.className = "layout-inspector__settings";
    const gridBtn = document.createElement("button");
    gridBtn.type = "button";
    gridBtn.className = "layout-inspector__setting";
    gridBtn.setAttribute("role", "switch");
    gridBtn.setAttribute("aria-checked", String(gridVisible));
    gridBtn.textContent = devT("layoutInspectorGrid");
    gridBtn.addEventListener("click", () => {
      gridVisible = !gridVisible;
      gridBtn.setAttribute("aria-checked", String(gridVisible));
      scheduleView();
    });
    const guidesBtn = document.createElement("button");
    guidesBtn.type = "button";
    guidesBtn.className = "layout-inspector__setting";
    guidesBtn.setAttribute("role", "switch");
    guidesBtn.setAttribute("aria-checked", String(guidesVisible));
    guidesBtn.textContent = devT("layoutInspectorGuides");
    guidesBtn.addEventListener("click", () => {
      guidesVisible = !guidesVisible;
      guidesBtn.setAttribute("aria-checked", String(guidesVisible));
      scheduleView();
    });
    settings.append(gridBtn, guidesBtn);

    const actions = document.createElement("div");
    actions.className = "layout-inspector__actions";
    const elementsBtn = document.createElement("button");
    elementsBtn.type = "button";
    elementsBtn.className = "layout-inspector__setting";
    elementsBtn.setAttribute("role", "switch");
    elementsBtn.setAttribute("aria-checked", String(elementsVisible));
    elementsBtn.textContent = devT("layoutInspectorElements");
    elementsBtn.addEventListener("click", () => {
      elementsVisible = !elementsVisible;
      elementsBtn.setAttribute("aria-checked", String(elementsVisible));
      scheduleView();
    });
    const containersBtn = document.createElement("button");
    containersBtn.type = "button";
    containersBtn.className = "layout-inspector__setting";
    containersBtn.setAttribute("role", "switch");
    containersBtn.setAttribute("aria-checked", String(containersVisible));
    containersBtn.textContent = devT("layoutInspectorContainers");
    containersBtn.addEventListener("click", () => {
      containersVisible = !containersVisible;
      containersBtn.setAttribute("aria-checked", String(containersVisible));
      scheduleView();
    });
    actions.append(elementsBtn, containersBtn, closeBtn);
    controls.append(settings, actions);
    let shortcutIndex = 0;
    controls.querySelectorAll<HTMLButtonElement>("button").forEach((button) => {
      const isClose = button === closeBtn;
      if (!isClose && shortcutIndex >= 9) return;
      const shortcut = isClose ? "Esc" : String(++shortcutIndex);
      const key = document.createElement("span");
      key.className = "layout-inspector__shortcut";
      key.textContent = shortcut;
      key.setAttribute("aria-hidden", "true");
      button.setAttribute("aria-keyshortcuts", isClose ? "Escape" : shortcut);
      if (!isClose) button.dataset.shortcut = shortcut;
      button.prepend(key);
    });
    const guideLayer = document.createElement("div");
    guideLayer.className = "layout-inspector__guides";
    const snapEdges = document.createElement("div");
    snapEdges.className = "layout-inspector__snap-edges";
    overlay.append(snapEdges);
    for (const axis of ["x", "y"] as const) {
      for (const fraction of [0, 0.5, 1]) {
        const fixed = document.createElement("div");
        fixed.className = `layout-inspector__center-guide layout-inspector__center-guide--${axis}`;
        fixed.dataset.fraction = String(fraction);
        guideLayer.append(fixed);
      }
    }
    overlay.append(guideLayer);
    for (const axis of ["x", "y"] as const) {
      const ruler = document.createElement("div");
      ruler.className = `layout-inspector__ruler layout-inspector__ruler--${axis}`;
      ruler.addEventListener("pointerdown", (event) => {
        if (event.button !== 0) return;
        if (!guidesVisible) {
          guidesVisible = true;
          guidesBtn.setAttribute("aria-checked", "true");
        }
        const guideAxis = axis === "x" ? "y" : "x";
        const guide: Guide = {
          axis: guideAxis,
          position:
            Math.round(
              (guideAxis === "x" ? event.clientX - view.x : event.clientY - view.y) /
                view.scale /
                GRID_SIZE,
            ) * GRID_SIZE,
        };
        const before = snapshotGuides();
        guides.push(guide);
        startGuideDrag(event, guide, before);
        renderGuides();
      });
      overlay.append(ruler);
    }
    const corner = document.createElement("div");
    corner.className = "layout-inspector__ruler-corner";
    const guideInfo = document.createElement("div");
    guideInfo.className = "layout-inspector__guide-info";
    const arrow = `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8h10M9 4l4 4-4 4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>`;
    guideInfo.innerHTML = `<span class="layout-inspector__guide-symbol layout-inspector__guide-symbol--start">${arrow}</span> <span class="layout-inspector__guide-value"></span>  <span class="layout-inspector__guide-symbol layout-inspector__guide-symbol--end">${arrow}</span> <span class="layout-inspector__guide-value"></span>`;
    guideInfo.hidden = true;
    const elementInfo = document.createElement("div");
    elementInfo.className = "layout-inspector__element-info";
    elementInfo.hidden = true;
    const elementHighlight = document.createElement("div");
    elementHighlight.className = "layout-inspector__element-highlight";
    elementHighlight.innerHTML = `<svg width="100%" height="100%" aria-hidden="true"><rect x="0.5" y="0.5" width="calc(100% - 1px)" height="calc(100% - 1px)" fill="none" stroke="currentColor" stroke-dasharray="4 3" vector-effect="non-scaling-stroke" /></svg>`;
    elementHighlight.hidden = true;
    const measurementLine = document.createElement("div");
    measurementLine.className = "layout-inspector__measurement";
    measurementLine.hidden = true;
    measurementLine.append(document.createElement("span"));
    overlay.append(corner, controls, guideInfo, elementHighlight, elementInfo, measurementLine);
    document.body.append(overlay);

    app.style.transformOrigin = "0 0";
    for (const dialog of document.querySelectorAll<HTMLElement>(
      '[role="dialog"], bezdna-context-menu[data-floating]',
    )) {
      if (app.contains(dialog)) continue;
      const rect = dialog.getBoundingClientRect();
      externalDialogs.set(dialog, {
        transform: dialog.style.transform,
        transformOrigin: dialog.style.transformOrigin,
      });
      dialog.style.transformOrigin = `${-rect.left}px ${-rect.top}px`;
    }
    elementsDirty = true;
    const invalidateElements = (): void => {
      elementsDirty = true;
      if (!viewRaf) viewRaf = requestAnimationFrame(applyView);
    };
    elementObserver = new MutationObserver(invalidateElements);
    elementObserver.observe(app, {
      subtree: true,
      childList: true,
      characterData: true,
      attributes: true,
      attributeFilter: ["class", "hidden", "open"],
    });
    for (const dialog of externalDialogs.keys()) {
      elementObserver.observe(dialog, {
        subtree: true,
        childList: true,
        characterData: true,
        attributes: true,
        attributeFilter: ["class", "hidden", "open"],
      });
    }
    elementResizeObserver = new ResizeObserver(invalidateElements);
    elementResizeObserver.observe(app);
    applyView();
    if (titlebar) titlebar.style.pointerEvents = "none";
    trigger.style.pointerEvents = "auto";
    onActiveChange(true);
    document.documentElement.setAttribute("data-layout-inspector-active", "");
    overlay.focus({ preventScroll: true });
  };

  const disable = (): void => {
    window.clearTimeout(clickTimer);
    if (!active || !saved) return;
    active = false;
    lastPointer = null;
    elementObserver?.disconnect();
    elementObserver = null;
    elementResizeObserver?.disconnect();
    elementResizeObserver = null;
    elementRects = [];
    save();
    guideDrag = null;
    if (viewRaf) cancelAnimationFrame(viewRaf);
    viewRaf = 0;
    drag = null;
    measurement = null;
    overlay?.remove();
    overlay = null;
    guideElements.clear();
    app.style.transform = saved.transform;
    app.style.transformOrigin = saved.transformOrigin;
    for (const [dialog, styles] of externalDialogs) {
      dialog.style.transform = styles.transform;
      dialog.style.transformOrigin = styles.transformOrigin;
    }
    externalDialogs.clear();
    if (titlebar) titlebar.style.pointerEvents = saved.titlebarPointerEvents;
    trigger.style.pointerEvents = saved.triggerPointerEvents;
    onActiveChange(false);
    document.documentElement.removeAttribute("data-layout-inspector-active");
    if (saved.focusedElement?.isConnected) saved.focusedElement.focus({ preventScroll: true });
    saved = null;
  };

  const reset = (): void => {
    view = { scale: 1, x: 0, y: 0 };
    if (active) scheduleView();
  };

  const toggle = (): void => {
    if (active) disable();
    else enable();
  };

  const toggleLater = (): void => {
    window.clearTimeout(clickTimer);
    clickTimer = window.setTimeout(toggle, DOUBLE_CLICK_DELAY);
  };

  const onTriggerClick = (event: MouseEvent): void => {
    if (event.detail > 1) return;
    toggleLater();
  };

  const onTriggerDoubleClick = (event: MouseEvent): void => {
    event.preventDefault();
    window.clearTimeout(clickTimer);
    if (active) reset();
    else enable();
  };

  const onTriggerPointerDown = (event: PointerEvent): void => {
    event.stopPropagation();
    if (active) event.preventDefault();
  };

  const onKeyDown = (event: KeyboardEvent): void => {
    const toggleShortcut = matchesShortcut(event, layoutInspectorShortcuts);
    if (toggleShortcut) {
      if (event.repeat) {
        if (active) {
          event.preventDefault();
          event.stopImmediatePropagation();
        }
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      window.clearTimeout(clickTimer);
      toggle();
      return;
    }
    if (!active) return;
    if (event.key === "Alt" && lastPointer) showElementInfo(lastPointer, true);
    const shortcut = /^(?:Digit|Numpad)([1-9])$/.exec(event.code)?.[1];
    if (shortcut && !event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) {
      event.preventDefault();
      event.stopImmediatePropagation();
      if (!event.repeat) {
        overlay?.querySelector<HTMLButtonElement>(`[data-shortcut="${shortcut}"]`)?.click();
      }
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      !event.shiftKey &&
      !event.altKey &&
      event.code === "KeyZ"
    ) {
      event.preventDefault();
      const previous = guideDrag ? guideDrag.before : guideHistory.pop();
      if (guideDrag && overlay?.hasPointerCapture(guideDrag.pointerId)) {
        const pointerId = guideDrag.pointerId;
        guideDrag = null;
        overlay.releasePointerCapture(pointerId);
      }
      if (previous) {
        guides = previous.map((guide) => ({ ...guide }));
        hideGuideInfo();
        overlay?.classList.remove("layout-inspector--deleting-guide");
        renderGuides();
        scheduleSave();
      }
    } else if (event.key === "Escape") {
      event.preventDefault();
      disable();
    } else if (event.key === "Tab") {
      event.preventDefault();
      const buttons = Array.from(overlay?.querySelectorAll<HTMLButtonElement>("button") ?? []);
      if (buttons.length) {
        const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
        const next =
          index < 0
            ? event.shiftKey
              ? buttons.length - 1
              : 0
            : (index + (event.shiftKey ? -1 : 1) + buttons.length) % buttons.length;
        buttons[next]?.focus();
      }
    } else if (
      event.target instanceof HTMLButtonElement &&
      overlay?.contains(event.target) &&
      (event.key === "Enter" || event.key === " ")
    ) {
      return;
    } else {
      event.preventDefault();
    }
    event.stopImmediatePropagation();
  };

  trigger.addEventListener("click", onTriggerClick);
  trigger.addEventListener("dblclick", onTriggerDoubleClick);
  trigger.addEventListener("pointerdown", onTriggerPointerDown);
  window.addEventListener("keydown", onKeyDown, true);
  const hideElementInfo = (): void => {
    const info = overlay?.querySelector<HTMLElement>(".layout-inspector__element-info");
    if (info) info.hidden = true;
    const highlight = overlay?.querySelector<HTMLElement>(".layout-inspector__element-highlight");
    if (highlight) highlight.hidden = true;
  };
  const onKeyUp = (event: KeyboardEvent): void => {
    if (event.key === "Alt") hideElementInfo();
  };
  window.addEventListener("keyup", onKeyUp, true);
  window.addEventListener("blur", hideElementInfo);
  const onResize = (): void => {
    if (active) scheduleView();
  };
  window.addEventListener("resize", onResize);

  return () => {
    window.clearTimeout(clickTimer);
    disable();
    trigger.removeEventListener("click", onTriggerClick);
    trigger.removeEventListener("dblclick", onTriggerDoubleClick);
    trigger.removeEventListener("pointerdown", onTriggerPointerDown);
    window.removeEventListener("keydown", onKeyDown, true);
    window.removeEventListener("keyup", onKeyUp, true);
    window.removeEventListener("blur", hideElementInfo);
    window.removeEventListener("resize", onResize);
  };
}
