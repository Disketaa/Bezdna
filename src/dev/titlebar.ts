import { BezdnaTitlebar, type TitlebarAction } from "../modules/titlebar";
import { windowControls } from "../core/ipc";
import { Component } from "./component";
import { createDevelopmentControls } from "./titlebar-controls";
import { devT } from "./translations";
import "./titlebar.css";

export class WindowTitlebar extends Component {
  private readonly titlebar = new BezdnaTitlebar();
  private readonly tools = createDevelopmentControls(document);
  private resizeRaf = 0;
  private inspectorCleanup: (() => void) | null = null;
  private inspectorGeneration = 0;

  private readonly onResize = (): void => {
    if (this.resizeRaf) return;
    this.resizeRaf = requestAnimationFrame(() => {
      this.resizeRaf = 0;
      void windowControls
        .isMaximized()
        .then(this.applyMaximized)
        .catch(() => {});
    });
  };

  protected override render(): void {
    if (!this.titlebar.parentNode) {
      this.titlebar.windowLabels = {
        minimize: devT("minimize"),
        maximize: devT("maximize"),
        restore: devT("restore"),
        close: devT("close"),
      };
      this.titlebar.developmentControls = this.tools.buttons;
      this.titlebar.addEventListener("titlebar-action", this.onAction);
      this.tools.gallery.addEventListener("click", () => {
        void import("./gallery").then(({ openGallery }) => openGallery());
      });
      this.tools.compact.addEventListener("click", () => void this.copyLog("compact"));
      this.tools.full.addEventListener("click", () => void this.copyLog("full"));
      this.append(this.titlebar);
    }

    const generation = ++this.inspectorGeneration;
    void import("./layout-inspector").then(({ initLayoutInspector }) => {
      if (generation !== this.inspectorGeneration || !this.isConnected || this.inspectorCleanup)
        return;
      this.inspectorCleanup = initLayoutInspector({
        trigger: this.tools.editor,
        onActiveChange: (active) => {
          this.tools.editor.pressed = active;
          this.tools.editor.label = devT(active ? "layoutInspectorActive" : "layoutInspector");
        },
      });
    });
    window.addEventListener("resize", this.onResize);
    this.onResize();
  }

  disconnectedCallback(): void {
    this.inspectorGeneration += 1;
    this.inspectorCleanup?.();
    this.inspectorCleanup = null;
    window.removeEventListener("resize", this.onResize);
    cancelAnimationFrame(this.resizeRaf);
    this.resizeRaf = 0;
  }

  private readonly onAction = (event: Event): void => {
    const { action } = (event as CustomEvent<{ action: TitlebarAction }>).detail;
    if (action === "minimize") void windowControls.minimize().catch(() => {});
    if (action === "maximize")
      void windowControls
        .toggleMaximize()
        .then(this.applyMaximized)
        .catch(() => {});
    if (action === "close") void windowControls.close().catch(() => {});
  };

  private readonly applyMaximized = (maximized: boolean): void => {
    if (!this.isConnected) return;
    document.body.dataset.maximized = String(maximized);
    this.toggleAttribute("maximized", maximized);
    this.titlebar.maximized = maximized;
  };

  private async copyLog(mode: "compact" | "full"): Promise<void> {
    const button = mode === "compact" ? this.tools.compact : this.tools.full;
    try {
      const { copyQueueLog } = await import("./queue-diagnostics");
      await copyQueueLog(mode);
      button.label = devT("queueLogCopied");
    } catch (error) {
      console.error("Failed to copy queue log", error);
      button.label = devT("queueLogCopyFailed");
    }
    window.setTimeout(() => {
      button.label = devT(mode === "compact" ? "copyQueueLog" : "copyQueueAudit");
    }, 2500);
  }
}

customElements.define("window-titlebar", WindowTitlebar);
