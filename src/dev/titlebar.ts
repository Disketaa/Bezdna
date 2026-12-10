import "../ui/primitives/titlebar";
import { Component } from "./component";
import { devT } from "./translations";
import { windowControls } from "../core/ipc";
import "./titlebar.css";

export class WindowTitlebar extends Component {
  private maximizeBtn: HTMLButtonElement | null = null;
  private resizeRaf = 0;
  private inspectorCleanup: (() => void) | null = null;
  private inspectorGeneration = 0;

  private readonly onResize = (): void => {
    if (this.resizeRaf) return;
    this.resizeRaf = requestAnimationFrame(() => {
      this.resizeRaf = 0;
      void this.syncMaximized();
    });
  };

  protected override render(): void {
    if (!this.querySelector("bezdna-titlebar")) {
      this.appendChild(document.createElement("bezdna-titlebar"));
      const labels = {
        gallery: "gallery",
        editor: "layoutInspector",
        "compact-log": "copyQueueLog",
        "full-log": "copyQueueAudit",
        minimize: "minimize",
        maximize: "maximize",
        close: "close",
      } as const;
      for (const [action, key] of Object.entries(labels)) {
        this.querySelector(`[data-action="${action}"]`)?.setAttribute("aria-label", devT(key));
      }
      this.maximizeBtn = this.querySelector<HTMLButtonElement>('[data-action="maximize"]');

      if (import.meta.env.DEV) {
        this.querySelector<HTMLButtonElement>('[data-action="gallery"]')?.addEventListener(
          "click",
          () => {
            void import("./gallery").then(({ openGallery }) => openGallery());
          },
        );
        const logButton = this.querySelector<HTMLButtonElement>('[data-action="compact-log"]');
        logButton?.addEventListener("click", async () => {
          try {
            const { copyQueueLog } = await import("./queue-diagnostics");
            await copyQueueLog("compact");
            logButton.setAttribute("aria-label", devT("queueLogCopied"));
          } catch (error) {
            console.error("Failed to copy compact queue log", error);
            logButton.setAttribute("aria-label", devT("queueLogCopyFailed"));
          }
          window.setTimeout(() => {
            logButton.setAttribute("aria-label", devT("copyQueueLog"));
          }, 2500);
        });
        const auditButton = this.querySelector<HTMLButtonElement>('[data-action="full-log"]');
        auditButton?.addEventListener("click", async () => {
          try {
            const { copyQueueLog } = await import("./queue-diagnostics");
            await copyQueueLog("full");
            auditButton.setAttribute("aria-label", devT("queueLogCopied"));
          } catch (error) {
            console.error("Failed to copy queue audit", error);
            auditButton.setAttribute("aria-label", devT("queueLogCopyFailed"));
          }
          window.setTimeout(() => {
            auditButton.setAttribute("aria-label", devT("copyQueueAudit"));
          }, 2500);
        });
      }

      this.querySelector<HTMLButtonElement>('[data-action="minimize"]')?.addEventListener(
        "click",
        () => {
          void windowControls.minimize().catch(() => {});
        },
      );

      this.maximizeBtn?.addEventListener("click", () => {
        void windowControls
          .toggleMaximize()
          .then((maximized) => this.applyMaximized(maximized))
          .catch(() => {});
      });

      this.querySelector<HTMLButtonElement>('[data-action="close"]')?.addEventListener(
        "click",
        () => {
          void windowControls.close().catch(() => {});
        },
      );

      this.querySelector<HTMLElement>(".bezdna-titlebar")?.addEventListener("dblclick", (event) => {
        if ((event.target as HTMLElement).closest(".bezdna-titlebar__controls")) return;
        void windowControls
          .toggleMaximize()
          .then((maximized) => this.applyMaximized(maximized))
          .catch(() => {});
      });
    }

    if (import.meta.env.DEV && !this.inspectorCleanup) {
      const inspectorButton = this.querySelector<HTMLElement>('[data-action="editor"]');
      if (inspectorButton) {
        const generation = ++this.inspectorGeneration;
        void import("./layout-inspector").then(({ initLayoutInspector }) => {
          if (generation !== this.inspectorGeneration || !this.isConnected) return;
          this.inspectorCleanup = initLayoutInspector({ trigger: inspectorButton });
        });
      }
    }

    window.addEventListener("resize", this.onResize);
    void this.syncMaximized();
  }

  disconnectedCallback(): void {
    this.inspectorGeneration += 1;
    this.inspectorCleanup?.();
    this.inspectorCleanup = null;
    window.removeEventListener("resize", this.onResize);
    if (this.resizeRaf) {
      cancelAnimationFrame(this.resizeRaf);
      this.resizeRaf = 0;
    }
  }

  private async syncMaximized(): Promise<void> {
    try {
      const maximized = await windowControls.isMaximized();
      this.applyMaximized(maximized);
    } catch {
      // Ignore outside Tauri (e.g. plain browser preview)
    }
  }

  private applyMaximized(maximized: boolean): void {
    document.body.dataset.maximized = maximized ? "true" : "false";
    this.toggleAttribute("maximized", maximized);
    if (!this.maximizeBtn) return;
    this.maximizeBtn
      .querySelector("bezdna-icon")
      ?.setAttribute("name", maximized ? "minimise" : "maximise");
    const label = devT(maximized ? "restore" : "maximize");
    this.maximizeBtn.setAttribute("aria-label", label);
  }
}

if (!customElements.get("window-titlebar")) {
  customElements.define("window-titlebar", WindowTitlebar);
}
