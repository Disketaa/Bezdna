import gridIconUrl from "../assets/icons/grid.svg?url";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import { windowControls } from "../core/ipc";
import { APP_VERSION } from "../core/version";
import { openChangelogModal } from "./changelog-modal";
import "./icon-button";
import "./window-titlebar.css";

const MAXIMIZE_ICON = `
  <svg class="titlebar__icon" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.25">
    <rect x="2" y="2" width="8" height="8" rx="1.25" />
  </svg>
`;

const RESTORE_ICON = `
  <svg class="titlebar__icon" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.25">
    <rect x="1.75" y="3.5" width="6.75" height="6.75" rx="1" />
    <path d="M3.75 3.5V2.75a1 1 0 0 1 1-1h4.5a1 1 0 0 1 1 1v4.5a1 1 0 0 1-1 1H8.5" />
  </svg>
`;

const template = document.createElement("template");
template.innerHTML = `
  <header class="titlebar" data-tauri-drag-region>
    <button class="titlebar__brand" type="button" aria-label="${t("changelogTitle")}" data-tooltip="${t("changelogTitle")}">
      <img class="titlebar__logo" src="/favicon.png" alt="" aria-hidden="true" />
      <span class="titlebar__title">Bezdna <span class="titlebar__version">${APP_VERSION}</span></span>
    </button>
    <div class="titlebar__controls">
      ${
        import.meta.env.DEV
          ? `
        <icon-button class="titlebar__inspector" ghost icon="${gridIconUrl}" label="${t("layoutInspector")}" label-active="${t("layoutInspectorActive")}" shortcut="Shift + ;"></icon-button>
        <button class="titlebar__btn titlebar__btn--queue-log" type="button" aria-label="${t("copyQueueLog")}" data-tooltip="${t("copyQueueLog")}">
          <svg class="titlebar__icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="5" y="4" width="8" height="10" rx="1" />
            <path d="M10 4V3a1 1 0 0 0-1-1H4a1 1 0 0 0-1 1v8a1 1 0 0 0 1 1h1" />
          </svg>
        </button>
        <button class="titlebar__btn titlebar__btn--queue-audit" type="button" aria-label="${t("copyQueueAudit")}" data-tooltip="${t("copyQueueAudit")}">
          <svg class="titlebar__icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M3 2h7l3 3v9H3z M10 2v3h3 M5 8h6 M5 10h6 M5 12h4" />
          </svg>
        </button>
        <span class="titlebar__separator" aria-hidden="true"></span>
      `
          : ""
      }
      <button class="titlebar__btn titlebar__btn--minimize" type="button" aria-label="${t("minimize")}" data-tooltip="${t("minimize")}">
        <svg class="titlebar__icon" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round">
          <path d="M2 6h8" />
        </svg>
      </button>
      <button class="titlebar__btn titlebar__btn--maximize" type="button" aria-label="${t("maximize")}" data-tooltip="${t("maximize")}">
        ${MAXIMIZE_ICON}
      </button>
      <button class="titlebar__btn titlebar__btn--close" type="button" aria-label="${t("close")}" data-tooltip="${t("close")}">
        <svg class="titlebar__icon" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round">
          <path d="M2.5 2.5l7 7M9.5 2.5l-7 7" />
        </svg>
      </button>
    </div>
  </header>
`;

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
    if (!this.querySelector(".titlebar")) {
      this.appendChild(template.content.cloneNode(true));
      this.maximizeBtn = this.querySelector<HTMLButtonElement>(".titlebar__btn--maximize");

      if (import.meta.env.DEV) {
        const logButton = this.querySelector<HTMLButtonElement>(".titlebar__btn--queue-log");
        logButton?.addEventListener("click", async () => {
          try {
            const { copyQueueLog } = await import("./dev-queue-log");
            await copyQueueLog("compact");
            logButton.dataset.tooltip = t("queueLogCopied");
          } catch (error) {
            console.error("Failed to copy compact queue log", error);
            logButton.dataset.tooltip = t("queueLogCopyFailed");
          }
          window.setTimeout(() => {
            logButton.dataset.tooltip = t("copyQueueLog");
          }, 2500);
        });
        const auditButton = this.querySelector<HTMLButtonElement>(".titlebar__btn--queue-audit");
        auditButton?.addEventListener("click", async () => {
          try {
            const { copyQueueLog } = await import("./dev-queue-log");
            await copyQueueLog("full");
            auditButton.dataset.tooltip = t("queueLogCopied");
          } catch (error) {
            console.error("Failed to copy queue audit", error);
            auditButton.dataset.tooltip = t("queueLogCopyFailed");
          }
          window.setTimeout(() => {
            auditButton.dataset.tooltip = t("copyQueueAudit");
          }, 2500);
        });
      }

      this.querySelector<HTMLButtonElement>(".titlebar__brand")?.addEventListener("click", () => {
        this.openChangelog();
      });

      this.querySelector<HTMLButtonElement>(".titlebar__btn--minimize")?.addEventListener(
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

      this.querySelector<HTMLButtonElement>(".titlebar__btn--close")?.addEventListener(
        "click",
        () => {
          void windowControls.close().catch(() => {});
        },
      );

      this.querySelector<HTMLElement>(".titlebar")?.addEventListener("dblclick", (event) => {
        if ((event.target as HTMLElement).closest(".titlebar__controls, .titlebar__brand")) return;
        void windowControls
          .toggleMaximize()
          .then((maximized) => this.applyMaximized(maximized))
          .catch(() => {});
      });
    }

    if (import.meta.env.DEV && !this.inspectorCleanup) {
      const inspectorButton = this.querySelector<HTMLElement>(".titlebar__inspector");
      if (inspectorButton) {
        const generation = ++this.inspectorGeneration;
        void import("./dev-layout-inspector").then(({ initLayoutInspector }) => {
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

  private openChangelog(): void {
    openChangelogModal();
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
    this.maximizeBtn.innerHTML = maximized ? RESTORE_ICON : MAXIMIZE_ICON;
    const label = t(maximized ? "restore" : "maximize");
    this.maximizeBtn.setAttribute("aria-label", label);
    this.maximizeBtn.dataset.tooltip = label;
  }
}

if (!customElements.get("window-titlebar")) {
  customElements.define("window-titlebar", WindowTitlebar);
}
