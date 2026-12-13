import { playbackBehavior } from "./seek-bar-playback";
import "../../design/tokens.css";
import { TooltipController, type BezdnaTooltip } from "./tooltip";
import "./seek-bar.css";
import { cssTimeToMilliseconds } from "./css-time";
import { wheelDirection } from "./wheel";

export interface SliderBehavior {
  wheelStep?: number;
  continuous: boolean;
  followPosition?: boolean;
  preview: (
    target: number,
    position: number,
    hoverTarget: number,
  ) => { text: string; shortcuts: string; detail?: string };
}

export class BezdnaSeekBar extends HTMLElement {
  private readonly range = document.createElement("input");
  private readonly progress = document.createElement("div");
  private dragging = false;
  private isLoading = false;
  private positionMs = 0;
  private hoverTimer = 0;
  private tooltip: TooltipController | null = null;
  private pointerX: number | null = null;
  behavior: SliderBehavior = playbackBehavior;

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
    this.range.addEventListener("pointerleave", () => {
      this.pointerX = null;
    });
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
    this.range.addEventListener(
      "wheel",
      (event) => {
        const step = this.behavior.wheelStep;
        const direction = wheelDirection(event);
        if (step === undefined || this.range.disabled || direction === 0) return;
        event.preventDefault();
        const next = Math.max(
          0,
          Math.min(Number(this.range.max), this.range.valueAsNumber - direction * step),
        );
        this.range.value = String(next);
        this.positionMs = next;
        this.updateProgress();
        this.dispatchEvent(new CustomEvent("seek", { detail: next, bubbles: true }));
        this.updatePreview(event, this.behavior.followPosition);
      },
      { passive: false },
    );
    this.range.addEventListener("input", () => {
      if (this.range.disabled) return;
      this.updateProgress();
      if (this.behavior.continuous)
        this.dispatchEvent(
          new CustomEvent("seek", { detail: this.range.valueAsNumber, bubbles: true }),
        );
    });
    this.range.addEventListener("change", () => {
      if (this.range.disabled || this.behavior.continuous) return;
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
    this.ownerDocument.defaultView?.clearTimeout(this.hoverTimer);
    this.removeAttribute("data-preview");
    this.tooltip?.disconnect();
    this.tooltip = null;
  }

  animateHover(): void {
    const view = this.ownerDocument.defaultView;
    if (!view || this.range.disabled) return;
    view.clearTimeout(this.hoverTimer);
    this.setAttribute("data-preview", "hover");
    const timing = view.getComputedStyle(this).getPropertyValue("--motion-interaction");
    this.hoverTimer = view.setTimeout(
      () => this.removeAttribute("data-preview"),
      cssTimeToMilliseconds(timing),
    );
  }

  private updatePreview(event: PointerEvent | WheelEvent, followPosition = false): void {
    const duration = Number(this.range.max);
    if (
      this.range.disabled ||
      ("pointerType" in event && event.pointerType === "touch") ||
      duration <= 0
    )
      return;
    const bounds = this.range.getBoundingClientRect();
    if (!bounds.width) return;
    this.pointerX = event.clientX;
    const fraction = Math.max(0, Math.min(1, (event.clientX - bounds.left) / bounds.width));
    const hoverTarget = Math.round(fraction * duration);
    const target = followPosition ? this.positionMs : hoverTarget;
    const preview = this.behavior.preview(target, this.positionMs, hoverTarget);
    this.tooltip?.setPreview(preview.text, preview.shortcuts, event.clientX, preview.detail);
  }

  private updateProgress(): void {
    const duration = Number(this.range.max);
    // The fill follows the native range value so dragging and playback share the same geometry.
    this.progress.style.width = `${duration > 0 ? (this.range.valueAsNumber / duration) * 100 : 0}%`;
  }

  set label(value: string) {
    this.range.setAttribute("aria-label", value);
  }
  set rounded(value: boolean) {
    this.toggleAttribute("rounded", value);
  }
  set showDisabledTrack(value: boolean) {
    this.toggleAttribute("show-disabled-track", value);
  }
  set duration(value: number) {
    const duration = Math.max(0, value);
    this.range.max = String(duration);
    this.syncDisabled();
    this.updateProgress();
  }
  set loading(value: boolean) {
    this.isLoading = value;
    this.toggleAttribute("loading", value);
    this.syncDisabled();
  }
  private syncDisabled(): void {
    this.range.disabled = this.isLoading || Number(this.range.max) <= 0;
    if (this.range.disabled) {
      this.dragging = false;
      this.pointerX = null;
      this.tooltip?.dismiss();
    }
  }
  set position(value: number) {
    this.positionMs = Math.max(0, value);
    if (this.pointerX !== null && this.behavior.followPosition) {
      this.updatePreview({ clientX: this.pointerX } as WheelEvent, true);
    }
    if (this.dragging) return;
    this.range.value = String(Math.max(0, value));
    this.updateProgress();
  }
}

customElements.define("bezdna-seek-bar", BezdnaSeekBar);
