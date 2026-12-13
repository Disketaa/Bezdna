import { windowControls } from "../core/ipc";
import { t } from "../core/i18n";
import { BezdnaTitlebar, type TitlebarAction } from "./titlebar";

export function mountWindowTitlebar(app: HTMLElement): () => void {
  const container = document.createElement("div");
  container.className = "window-titlebar";
  const titlebar = new BezdnaTitlebar();
  container.append(titlebar);
  app.prepend(container);
  const dispose = bindWindowTitlebar(titlebar);
  return () => {
    dispose();
    container.remove();
  };
}

export function bindWindowTitlebar(titlebar: BezdnaTitlebar): () => void {
  titlebar.windowLabels = {
    minimize: t("windowMinimize"),
    maximize: t("windowMaximize"),
    restore: t("windowRestore"),
    close: t("windowClose"),
  };
  let disposed = false;
  let frame = 0;
  let revision = 0;
  let pendingToggles = 0;
  const applyMaximized = (maximized: boolean): void => {
    if (disposed) return;
    document.body.dataset.maximized = String(maximized);
    titlebar.maximized = maximized;
  };
  const onResize = (): void => {
    revision += 1;
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      if (pendingToggles) return;
      const request = revision;
      void windowControls
        .isMaximized()
        .then((value) => {
          if (request === revision) applyMaximized(value);
        })
        .catch(() => {});
    });
  };
  const onAction = (event: Event): void => {
    const { action } = (event as CustomEvent<{ action: TitlebarAction }>).detail;
    if (action === "minimize") void windowControls.minimize().catch(() => {});
    if (action === "maximize") {
      const request = ++revision;
      pendingToggles += 1;
      void windowControls
        .toggleMaximize()
        .then((value) => {
          if (request === revision) applyMaximized(value);
        })
        .catch(() => {})
        .finally(() => {
          pendingToggles -= 1;
          if (!disposed && pendingToggles === 0) onResize();
        });
    }
    if (action === "close") void windowControls.close().catch(() => {});
  };
  titlebar.addEventListener("titlebar-action", onAction);
  window.addEventListener("resize", onResize);
  onResize();
  return () => {
    disposed = true;
    window.removeEventListener("resize", onResize);
    titlebar.removeEventListener("titlebar-action", onAction);
    cancelAnimationFrame(frame);
  };
}
