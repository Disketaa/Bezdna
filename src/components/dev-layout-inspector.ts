import { t } from "../core/i18n";
import {
  clampInspectorZoom,
  inspectorWheelZoom,
  panInspector,
  zoomTowardsPoint,
  type LayoutViewport,
} from "../core/layout-inspector-math";
import "./dev-layout-inspector.css";

interface LayoutInspectorOptions {
  trigger: HTMLElement;
}

interface SavedLayout {
  transform: string;
  transformOrigin: string;
  titlebarPointerEvents: string;
  triggerPointerEvents: string;
}

const DOUBLE_CLICK_DELAY = 220;
const GRID_SIZE = 4;
const STORAGE_KEY = "bezdna.dev.layout-inspector";
type Guide = { axis: "x" | "y"; position: number };

function loadInspectorState(): {
  view: LayoutViewport;
  gridVisible: boolean;
  guidesVisible: boolean;
  guides: Guide[];
} {
  const defaults = {
    view: { scale: 1, x: 0, y: 0 },
    gridVisible: true,
    guidesVisible: true,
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

function isEditingTarget(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    (target.isContentEditable ||
      Boolean(
        target.closest("input, textarea, select, [contenteditable]:not([contenteditable='false'])"),
      ))
  );
}

/** Development-only viewport inspector. It owns every listener, style mutation
and the grid overlay so the application shell stays free of inspector state. */
export function initLayoutInspector({ trigger }: LayoutInspectorOptions): () => void {
  const app = document.querySelector<HTMLElement>("#app");
  if (!app) return () => {};

  const titlebar = app.querySelector<HTMLElement>("window-titlebar");
  const initial = loadInspectorState();
  let active = false;
  let gridVisible = initial.gridVisible;
  let guidesVisible = initial.guidesVisible;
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
  } | null = null;
  let clickTimer = 0;
  let viewRaf = 0;
  let saved: SavedLayout | null = null;

  const save = (): void => {
    window.clearTimeout(saveTimer);
    try {
      localStorage.setItem(
        STORAGE_KEY,
        JSON.stringify({ view, gridVisible, guidesVisible, guides }),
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
  ): { position: number; element: HTMLElement | null } => {
    const offset = axis === "x" ? view.x : view.y;
    const position = (coordinate - offset) / view.scale;
    let nearest = snapToGrid(coordinate, offset);
    let element: HTMLElement | null = null;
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
    return { position: nearest, element };
  };

  const clearMeasurementHighlights = (): void => {
    overlay?.querySelectorAll(".layout-inspector__guide--snapped").forEach((element) => {
      element.classList.remove("layout-inspector__guide--snapped");
    });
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
      .getPropertyValue("--color-interaction")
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
    const x = snapMeasurement(measurement.clientX, "x");
    const y = snapMeasurement(measurement.clientY, "y");
    clearMeasurementHighlights();
    x.element?.classList.add("layout-inspector__guide--snapped");
    y.element?.classList.add("layout-inspector__guide--snapped");
    const dx = x.position - measurement.x;
    const dy = y.position - measurement.y;
    const vertical = Math.abs(dy) > Math.abs(dx);
    const distance = vertical ? dy : dx;
    line.hidden = Math.abs(distance) < 0.001;
    line.classList.toggle("layout-inspector__measurement--vertical", vertical);
    line.style.left = `${view.x + (measurement.x + (vertical ? 0 : Math.min(0, distance))) * view.scale}px`;
    line.style.top = `${view.y + (measurement.y + (vertical ? Math.min(0, distance) : 0)) * view.scale}px`;
    line.style.setProperty("--measurement-length", `${Math.abs(distance) * view.scale}px`);
    label.textContent = String(Math.round(Math.abs(distance) * 100) / 100);
  };

  const applyView = (): void => {
    viewRaf = 0;
    // 2D transform without will-change keeps Chromium rasterizing at the zoomed scale.
    app.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`;
    if (overlay) {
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
    if (!overlay || (event.button !== 0 && event.button !== 2)) return;
    event.preventDefault();
    overlay.setPointerCapture(event.pointerId);
    if (event.button === 2) {
      measurement = {
        pointerId: event.pointerId,
        x: snapMeasurement(event.clientX, "x").position,
        y: snapMeasurement(event.clientY, "y").position,
        clientX: event.clientX,
        clientY: event.clientY,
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
    };

    overlay = document.createElement("div");
    overlay.className = "layout-inspector";
    const grid = document.createElement("canvas");
    grid.className = "layout-inspector__grid";
    overlay.append(grid);
    overlay.tabIndex = 0;
    overlay.contentEditable = "true";
    overlay.spellcheck = false;
    overlay.setAttribute("role", "application");
    overlay.setAttribute("aria-label", t("layoutInspector"));
    overlay.addEventListener("wheel", onWheel, { passive: false });
    overlay.addEventListener("pointerdown", onPointerDown);
    overlay.addEventListener("pointermove", onPointerMove);
    overlay.addEventListener("pointerup", endDrag);
    overlay.addEventListener("pointercancel", endDrag);
    overlay.addEventListener("lostpointercapture", endDrag);
    overlay.addEventListener("beforeinput", blockInput);
    overlay.addEventListener("paste", blockInput);
    overlay.addEventListener("drop", blockInput);
    overlay.addEventListener("dragover", blockInput);
    overlay.addEventListener("contextmenu", blockInput);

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

    const resetBtn = document.createElement("button");
    resetBtn.type = "button";
    resetBtn.className = "layout-inspector__btn";
    resetBtn.textContent = "1:1";
    resetBtn.addEventListener("click", reset);

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "layout-inspector__btn";
    closeBtn.textContent = t("close");
    closeBtn.addEventListener("click", disable);

    const settings = document.createElement("div");
    settings.className = "layout-inspector__settings";
    const gridBtn = document.createElement("button");
    gridBtn.type = "button";
    gridBtn.className = "layout-inspector__setting";
    gridBtn.setAttribute("role", "switch");
    gridBtn.setAttribute("aria-checked", String(gridVisible));
    gridBtn.textContent = t("layoutInspectorGrid");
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
    guidesBtn.textContent = t("layoutInspectorGuides");
    guidesBtn.addEventListener("click", () => {
      guidesVisible = !guidesVisible;
      guidesBtn.setAttribute("aria-checked", String(guidesVisible));
      scheduleView();
    });
    settings.append(gridBtn, guidesBtn);

    const actions = document.createElement("div");
    actions.className = "layout-inspector__actions";
    actions.append(resetBtn, closeBtn);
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
    const measurementLine = document.createElement("div");
    measurementLine.className = "layout-inspector__measurement";
    measurementLine.hidden = true;
    measurementLine.append(document.createElement("span"));
    overlay.append(corner, controls, guideInfo, measurementLine);
    document.body.append(overlay);

    app.style.transformOrigin = "0 0";
    applyView();
    if (titlebar) titlebar.style.pointerEvents = "none";
    trigger.style.pointerEvents = "auto";
    trigger.setAttribute("toggled", "");
    document.documentElement.setAttribute("data-layout-inspector-active", "");
    overlay.focus({ preventScroll: true });
  };

  const disable = (): void => {
    window.clearTimeout(clickTimer);
    if (!active || !saved) return;
    active = false;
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
    if (titlebar) titlebar.style.pointerEvents = saved.titlebarPointerEvents;
    trigger.style.pointerEvents = saved.triggerPointerEvents;
    trigger.removeAttribute("toggled");
    document.documentElement.removeAttribute("data-layout-inspector-active");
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
    if (active) event.preventDefault();
  };

  const onKeyDown = (event: KeyboardEvent): void => {
    const toggleShortcut =
      event.code === "Semicolon" &&
      event.shiftKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey;
    if (toggleShortcut) {
      if (event.repeat) {
        if (active) {
          event.preventDefault();
          event.stopImmediatePropagation();
        }
        return;
      }
      if (!active && isEditingTarget(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      window.clearTimeout(clickTimer);
      toggle();
      return;
    }
    if (!active) return;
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
    window.removeEventListener("resize", onResize);
  };
}
