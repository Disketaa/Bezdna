import downloadUrl from "../assets/icons/download.svg?url";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import { APP_VERSION } from "../core/version";
import { createModalButton, ModalDialog } from "./modal-dialog";
import "./update-modal.css";

export type UpdateState = "available" | "downloading" | "installing" | "error";

export interface UpdateReleaseInfo {
  version: string;
  sizeMb?: number;
  date?: string;
}

export class UpdateModal extends Component {
  static observedAttributes = ["open"];

  private dialog: ModalDialog | null = null;
  private state: UpdateState = "available";
  private release: UpdateReleaseInfo | null = null;
  private progress = 0;
  private errorMessage = "";
  private timerId: number | null = null;
  private rafId: number | null = null;
  private onInstallHandler: (() => void) | null = null;
  private onCancelHandler: (() => void) | null = null;

  protected override render(): void {
    if (!this.dialog) {
      this.dialog = document.createElement("modal-dialog") as ModalDialog;
      this.dialog.setAttribute("size", "sm");
      this.dialog.setAttribute("icon", downloadUrl);
      this.dialog.addEventListener("modal-close", () => {
        if (this.state === "downloading") {
          this.onCancelHandler?.();
        }
        this.clearSimulation();
        this.removeAttribute("open");
        this.dispatchEvent(new CustomEvent("modal-close", { bubbles: true }));
      });
      this.appendChild(this.dialog);
      this.renderContent();
    }

    this.syncOpenState();
  }

  disconnectedCallback(): void {
    this.clearSimulation();
  }

  protected attributeChangedCallback(name: string): void {
    if (name === "open" && this.isConnected) {
      this.syncOpenState();
    }
  }

  open(): void {
    this.setAttribute("open", "");
  }

  close(): void {
    if (this.state === "downloading") {
      this.onCancelHandler?.();
    }
    this.clearSimulation();
    this.removeAttribute("open");
  }

  showAvailable(
    release: UpdateReleaseInfo,
    onInstall?: () => void,
    onCancel?: () => void,
  ): void {
    this.clearSimulation();
    this.progress = 0;
    this.errorMessage = "";
    this.onInstallHandler = onInstall ?? null;
    this.onCancelHandler = onCancel ?? null;
    this.setState("available", { release });
    this.open();
  }

  setDownloadProgress(downloadedBytes: number, totalBytes: number, percent: number): void {
    this.progress = Math.max(0, Math.min(100, percent));
    if (!this.dialog) return;
    const fill = this.dialog.querySelector<HTMLElement>(".update-modal__progress-fill");
    const stats = this.dialog.querySelector<HTMLElement>(".update-modal__progress-stats");
    if (fill) {
      fill.style.width = `${this.progress}%`;
    }
    if (stats) {
      const totalMb = totalBytes > 0 ? totalBytes / (1024 * 1024) : (this.release?.sizeMb ?? 0);
      const downloadedMb = downloadedBytes / (1024 * 1024);
      stats.textContent = t("updateProgressStats", {
        downloaded: downloadedMb.toFixed(1),
        total: totalMb.toFixed(1),
        percent: this.progress,
      });
    }
  }

  setState(
    state: UpdateState,
    options?: { release?: UpdateReleaseInfo; progress?: number; error?: string },
  ): void {
    this.state = state;
    if (options?.release !== undefined) this.release = options.release;
    if (options?.progress !== undefined) this.progress = Math.max(0, Math.min(100, options.progress));
    if (options?.error !== undefined) this.errorMessage = options.error;
    if (this.isConnected) {
      this.renderContent();
    }
  }

  startPreviewInstall(): void {
    this.clearSimulation();
    this.progress = 0;
    this.setState("downloading", { progress: 0 });

    const durationMs = 2200;
    const start = performance.now();

    const step = (now: number): void => {
      const elapsed = now - start;
      const ratio = Math.min(1, elapsed / durationMs);
      const eased = 1 - Math.pow(1 - ratio, 2.2);
      this.progress = Math.round(eased * 100);
      this.updateProgressDom();

      if (ratio < 1) {
        this.rafId = requestAnimationFrame(step);
      } else {
        this.rafId = null;
        this.setState("installing", { progress: 100 });
        this.timerId = window.setTimeout(() => {
          this.timerId = null;
          this.close();
        }, 1200);
      }
    };

    this.rafId = requestAnimationFrame(step);
  }

  private clearSimulation(): void {
    if (this.timerId !== null) {
      clearTimeout(this.timerId);
      this.timerId = null;
    }
    if (this.rafId !== null) {
      cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }
  }

  private updateProgressDom(): void {
    if (!this.dialog) return;
    const fill = this.dialog.querySelector<HTMLElement>(".update-modal__progress-fill");
    const stats = this.dialog.querySelector<HTMLElement>(".update-modal__progress-stats");
    if (fill) {
      fill.style.width = `${this.progress}%`;
    }
    if (stats) {
      const totalMb = this.release?.sizeMb ?? 15.4;
      const downloadedMb = ((totalMb * this.progress) / 100).toFixed(1);
      stats.textContent = t("updateProgressStats", {
        downloaded: downloadedMb,
        total: totalMb.toFixed(1),
        percent: this.progress,
      });
    }
  }

  private renderContent(): void {
    if (!this.dialog) return;

    this.dialog.setAttribute("icon", downloadUrl);
    this.dialog.setAttribute(
      "heading",
      this.state === "available" ? t("updateAvailable") : t("updateTitle"),
    );

    const bodyNodes: HTMLElement[] = [];

    if (this.release && (this.state === "available" || this.state === "error")) {
      const hero = document.createElement("div");
      hero.className = "update-modal__hero";

      const versions = document.createElement("div");
      versions.className = "update-modal__versions";

      const currentBadge = document.createElement("span");
      currentBadge.className = "update-modal__badge";
      currentBadge.textContent = APP_VERSION;

      const arrow = document.createElement("span");
      arrow.className = "update-modal__arrow";
      arrow.setAttribute("aria-hidden", "true");
      arrow.textContent = "→";

      const nextBadge = document.createElement("span");
      nextBadge.className = "update-modal__badge update-modal__badge--new";
      nextBadge.textContent = this.release.version;

      versions.append(currentBadge, arrow, nextBadge);
      hero.appendChild(versions);

      const metaParts: string[] = [];
      if (this.release.sizeMb !== undefined) {
        metaParts.push(t("updateSizeMb", { size: this.release.sizeMb.toFixed(1) }));
      }
      if (this.release.date) metaParts.push(this.release.date);
      if (metaParts.length > 0) {
        const meta = document.createElement("span");
        meta.className = "update-modal__meta";
        meta.textContent = metaParts.join(" · ");
        hero.appendChild(meta);
      }

      bodyNodes.push(hero);
    }

    if (this.state === "downloading" || this.state === "installing") {
      const box = document.createElement("div");
      box.className = "update-modal__progress";

      const track = document.createElement("div");
      track.className = "update-modal__progress-track";
      const fill = document.createElement("div");
      fill.className =
        this.state === "installing"
          ? "update-modal__progress-fill update-modal__progress-fill--indeterminate"
          : "update-modal__progress-fill";
      if (this.state === "downloading") {
        fill.style.width = `${this.progress}%`;
      }
      track.appendChild(fill);

      const meta = document.createElement("div");
      meta.className = "update-modal__progress-meta";

      const label = document.createElement("span");
      label.textContent =
        this.state === "installing" ? t("updateInstalling") : t("updateDownloading");

      const stats = document.createElement("span");
      stats.className = "update-modal__progress-stats";
      if (this.state === "downloading") {
        const totalMb = this.release?.sizeMb ?? 15.4;
        const downloadedMb = ((totalMb * this.progress) / 100).toFixed(1);
        stats.textContent = t("updateProgressStats", {
          downloaded: downloadedMb,
          total: totalMb.toFixed(1),
          percent: this.progress,
        });
      }

      meta.append(label, stats);
      box.append(track, meta);
      bodyNodes.push(box);
    } else if (this.state === "error") {
      const status = document.createElement("div");
      status.className = "update-modal__status update-modal__status--error";
      const text = document.createElement("span");
      text.textContent = this.errorMessage || t("updateError");
      status.appendChild(text);
      bodyNodes.push(status);
    }

    const footerButtons: HTMLButtonElement[] = [];
    if (this.state === "downloading") {
      footerButtons.push(
        createModalButton({
          label: t("updateCancel"),
          variant: "secondary",
          shortcut: "Esc",
          onClick: () => this.close(),
        }),
      );
    } else if (this.state === "available") {
      footerButtons.push(
        createModalButton({
          label: t("updateLater"),
          variant: "secondary",
          shortcut: "Esc",
          onClick: () => this.close(),
        }),
        createModalButton({
          label: t("updateAction"),
          variant: "primary",
          shortcut: "Enter | Space",
          onClick: () => {
            if (this.onInstallHandler) {
              this.onInstallHandler();
            } else {
              this.startPreviewInstall();
            }
          },
        }),
      );
    } else if (this.state === "installing") {
      const btn = createModalButton({
        label: t("updateRestarting"),
        variant: "primary",
      });
      btn.disabled = true;
      footerButtons.push(btn);
    } else if (this.state === "error") {
      footerButtons.push(
        createModalButton({
          label: t("close"),
          variant: "secondary",
          shortcut: "Esc",
          onClick: () => this.close(),
        }),
        createModalButton({
          label: t("updateRetry"),
          variant: "primary",
          shortcut: "Enter | Space",
          onClick: () => {
            if (this.onInstallHandler) {
              this.onInstallHandler();
            } else {
              this.startPreviewInstall();
            }
          },
        }),
      );
    }

    this.dialog.setBody(...bodyNodes);
    this.dialog.setFooter(...footerButtons);
  }

  private syncOpenState(): void {
    if (!this.dialog) return;
    if (this.hasAttribute("open")) {
      this.dialog.open();
    } else {
      this.dialog.close();
    }
  }
}

if (!customElements.get("update-modal")) {
  customElements.define("update-modal", UpdateModal);
}
