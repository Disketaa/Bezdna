import { t } from "../core/i18n";
import {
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
  tooltipsDisabled: boolean;
}

const DOUBLE_CLICK_DELAY = 220;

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
  let active = false;
  let overlay: HTMLDivElement | null = null;
  let view: LayoutViewport = { scale: 1, x: 0, y: 0 };
  let drag: { pointerId: number; x: number; y: number } | null = null;
  let clickTimer = 0;
  let saved: SavedLayout | null = null;

  const applyView = (): void => {
    // 2D transform without will-change keeps Chromium rasterizing at the zoomed scale.
    app.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`;
  };

  const onWheel = (event: WheelEvent): void => {
    event.preventDefault();
    view = zoomTowardsPoint(
      view,
      view.scale * inspectorWheelZoom(event.deltaY),
      event.clientX,
      event.clientY,
    );
    applyView();
  };

  const onPointerDown = (event: PointerEvent): void => {
    if (event.button !== 0 || !overlay) return;
    event.preventDefault();
    overlay.setPointerCapture(event.pointerId);
    drag = { pointerId: event.pointerId, x: event.clientX, y: event.clientY };
    overlay.classList.add("layout-inspector--dragging");
  };

  const onPointerMove = (event: PointerEvent): void => {
    if (!drag || drag.pointerId !== event.pointerId) return;
    view = panInspector(view, event.clientX - drag.x, event.clientY - drag.y);
    drag.x = event.clientX;
    drag.y = event.clientY;
    applyView();
  };

  const endDrag = (event: PointerEvent): void => {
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
    view = { scale: 1, x: 0, y: 0 };

    saved = {
      transform: app.style.transform,
      transformOrigin: app.style.transformOrigin,
      titlebarPointerEvents: titlebar?.style.pointerEvents ?? "",
      triggerPointerEvents: trigger.style.pointerEvents,
      tooltipsDisabled: document.documentElement.hasAttribute("data-no-tooltips"),
    };

    overlay = document.createElement("div");
    overlay.className = "layout-inspector";
    overlay.tabIndex = -1;
    overlay.contentEditable = "true";
    overlay.spellcheck = false;
    overlay.setAttribute("role", "application");
    overlay.setAttribute("aria-label", t("layoutInspector"));
    overlay.addEventListener("wheel", onWheel, { passive: false });
    overlay.addEventListener("pointerdown", onPointerDown);
    overlay.addEventListener("pointermove", onPointerMove);
    overlay.addEventListener("pointerup", endDrag);
    overlay.addEventListener("pointercancel", endDrag);
    overlay.addEventListener("beforeinput", blockInput);
    overlay.addEventListener("paste", blockInput);
    overlay.addEventListener("drop", blockInput);
    overlay.addEventListener("dragover", blockInput);
    app.append(overlay);

    app.style.transformOrigin = "0 0";
    applyView();
    if (titlebar) titlebar.style.pointerEvents = "none";
    trigger.style.pointerEvents = "auto";
    trigger.setAttribute("toggled", "");
    document.documentElement.setAttribute("data-no-tooltips", "");
    overlay.focus({ preventScroll: true });
  };

  const disable = (): void => {
    if (!active || !saved) return;
    active = false;
    drag = null;
    overlay?.remove();
    overlay = null;
    app.style.transform = saved.transform;
    app.style.transformOrigin = saved.transformOrigin;
    if (titlebar) titlebar.style.pointerEvents = saved.titlebarPointerEvents;
    trigger.style.pointerEvents = saved.triggerPointerEvents;
    trigger.removeAttribute("toggled");
    if (!saved.tooltipsDisabled) document.documentElement.removeAttribute("data-no-tooltips");
    saved = null;
  };

  const reset = (): void => {
    view = { scale: 1, x: 0, y: 0 };
    if (active) applyView();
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
      if (!active && isEditingTarget(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      toggle();
      return;
    }
    if (!active) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape") disable();
  };

  trigger.addEventListener("click", onTriggerClick);
  trigger.addEventListener("dblclick", onTriggerDoubleClick);
  trigger.addEventListener("pointerdown", onTriggerPointerDown);
  window.addEventListener("keydown", onKeyDown, true);

  return () => {
    window.clearTimeout(clickTimer);
    disable();
    trigger.removeEventListener("click", onTriggerClick);
    trigger.removeEventListener("dblclick", onTriggerDoubleClick);
    trigger.removeEventListener("pointerdown", onTriggerPointerDown);
    window.removeEventListener("keydown", onKeyDown, true);
  };
}
