import "../../design/tokens.css";
import { seekBackwardShortcuts, seekForwardShortcuts } from "../../core/shortcuts";
import { TooltipController, type BezdnaTooltip } from "./tooltip";
import "./seek-bar.css";

export class BezdnaSeekBar extends HTMLElement {
  private readonly range = document.createElement("input");
  private readonly progress = document.createElement("div");
  private dragging = false;
  private isLoading = false;
  private positionMs = 0;
  private tooltip: TooltipController | null = null;

  constructor() {
    super();
    this.range.type = "range";
    this.range.min = "0";
    this.range.step = "1";
    this.range.tabIndex = -1;
    this.range.setAttribute("role", "slider");
    this.progress.setAttribute("aria-hidden", "true");
    this.range.addEventListener("pointerenter", (event) => this.updatePreview(event));
    this.range.addEventListener("pointermove", (event) => this.updatePreview(event));
    this.range.addEventListener("pointerdown", (event) => {
      this.updatePreview(event);
      this.dragging = true;
    });
    this.range.addEventListener("pointerup", () => {
      this.dragging = false;
    });
    this.range.addEventListener("pointercancel", () => {
      this.dragging = false;
    });
    this.range.addEventListener("input", () => {
      if (this.range.disabled) return;
      this.updateProgress();
    });
    this.range.addEventListener("change", () => {
      if (this.range.disabled) return;
      this.dispatchEvent(
        new CustomEvent("seek", { detail: this.range.valueAsNumber, bubbles: true }),
      );
    });
  }

  connectedCallback(): void {
    if (!this.range.parentNode) this.append(this.progress, this.range);
    this.tooltip = new TooltipController(
      this.range,
      () => this.ownerDocument.createElement("bezdna-tooltip") as BezdnaTooltip,
      true,
    );
  }

  disconnectedCallback(): void {
    this.tooltip?.disconnect();
    this.tooltip = null;
  }

  private updatePreview(event: PointerEvent): void {
    const duration = Number(this.range.max);
    if (event.pointerType === "touch" || duration <= 0) return;
    const bounds = this.range.getBoundingClientRect();
    if (!bounds.width) return;
    const fraction = Math.max(0, Math.min(1, (event.clientX - bounds.left) / bounds.width));
    const target = Math.round(fraction * duration);
    const difference = target - this.positionMs;
    const time = (ms: number): string => {
      const seconds = Math.floor(Math.abs(ms) / 1000);
      const hours = Math.floor(seconds / 3600);
      const minutes = Math.floor((seconds % 3600) / 60);
      const rest = String(seconds % 60).padStart(2, "0");
      return hours ? `${hours}:${String(minutes).padStart(2, "0")}:${rest}` : `${minutes}:${rest}`;
    };
    const sign = difference < 0 ? "−" : "+";
    const shortcuts = difference < 0 ? seekBackwardShortcuts : seekForwardShortcuts;
    this.tooltip?.setPreview(
      time(target),
      shortcuts.join(" "),
      event.clientX,
      ` (${sign}${time(difference)})`,
    );
  }

  private updateProgress(): void {
    const duration = Number(this.range.max);
    // The fill follows the native range value so dragging and playback share the same geometry.
    this.progress.style.width = `${duration > 0 ? (this.range.valueAsNumber / duration) * 100 : 0}%`;
  }

  set label(value: string) {
    this.range.setAttribute("aria-label", value);
  }
  set duration(value: number) {
    const duration = Math.max(0, value);
    this.range.max = String(duration);
    this.syncDisabled();
    this.updateProgress();
  }
  set loading(value: boolean) {
    this.isLoading = value;
    this.syncDisabled();
  }
  private syncDisabled(): void {
    this.range.disabled = this.isLoading || Number(this.range.max) <= 0;
    if (this.range.disabled) {
      this.dragging = false;
      this.tooltip?.dismiss();
    }
  }
  set position(value: number) {
    this.positionMs = Math.max(0, value);
    if (this.dragging) return;
    this.range.value = String(Math.max(0, value));
    this.updateProgress();
  }
}

customElements.define("bezdna-seek-bar", BezdnaSeekBar);
