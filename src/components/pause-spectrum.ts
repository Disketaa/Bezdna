import { Component } from "../core/component";
import type { AudioPeaks } from "../core/ipc";
import { prefersReducedMotion } from "../core/peaks-envelope";
import { isVisualVisible, subscribeVisualVisibility } from "../core/visual-visibility";
import "./pause-spectrum.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="pause-spectrum" aria-hidden="true">
    <div class="pause-spectrum__track">
      <span class="pause-spectrum__bar pause-spectrum__bar--bg pause-spectrum__bar--left"></span>
      <span class="pause-spectrum__bar pause-spectrum__bar--bg pause-spectrum__bar--right"></span>
    </div>
    <div class="pause-spectrum__bars">
      <span class="pause-spectrum__bar pause-spectrum__bar--left"></span>
      <span class="pause-spectrum__bar pause-spectrum__bar--right"></span>
    </div>
  </div>
`;

export class PauseSpectrum extends Component {
  static observedAttributes = ["playing"];

  private rafId = 0;
  private lastTick = 0;
  private left = 0.4;
  private right = 0.4;
  private playing = false;
  private peaks: AudioPeaks = [0, 0, 0, 0];
  private leftEl: HTMLSpanElement | null = null;
  private rightEl: HTMLSpanElement | null = null;
  private unlistenVisibility: (() => void) | null = null;
  private settled = false;

  protected override render(): void {
    if (!this.leftEl) {
      this.appendChild(template.content.cloneNode(true) as DocumentFragment);
      this.leftEl = this.querySelector<HTMLSpanElement>(
        ".pause-spectrum__bar--left:not(.pause-spectrum__bar--bg)",
      );
      this.rightEl = this.querySelector<HTMLSpanElement>(
        ".pause-spectrum__bar--right:not(.pause-spectrum__bar--bg)",
      );
    }
    this.playing = this.hasAttribute("playing");
    if (!this.unlistenVisibility) {
      this.unlistenVisibility = subscribeVisualVisibility((visible) => {
        if (!visible && this.rafId) {
          cancelAnimationFrame(this.rafId);
          this.rafId = 0;
        } else if (visible && (this.playing || !this.settled)) {
          this.ensureLoop();
        }
      });
    }
    if (this.playing || !this.settled) {
      this.ensureLoop();
    }
  }

  disconnectedCallback(): void {
    this.unlistenVisibility?.();
    this.unlistenVisibility = null;
    if (this.rafId) {
      cancelAnimationFrame(this.rafId);
      this.rafId = 0;
    }
  }

  protected attributeChangedCallback(): void {
    this.playing = this.hasAttribute("playing");
    this.settled = false;
    this.ensureLoop();
  }

  setPeaks(peaks: AudioPeaks): void {
    this.peaks = peaks;
    if (this.playing) {
      this.settled = false;
      this.ensureLoop();
    }
  }

  private ensureLoop(): void {
    if (!isVisualVisible() || this.rafId) return;
    this.lastTick = performance.now();
    this.rafId = requestAnimationFrame(this.tick);
  }

  private tick = (now: number): void => {
    if (!isVisualVisible()) {
      this.rafId = 0;
      return;
    }
    const dt = Math.min(0.05, Math.max(0.001, (now - this.lastTick) / 1000));
    this.lastTick = now;

    const reduced = prefersReducedMotion();
    const low = Math.max(0, Math.min(1, (this.peaks[0] ?? 0) / 255));
    const high = Math.max(0, Math.min(1, Math.max(this.peaks[2] ?? 0, this.peaks[3] ?? 0) / 255));

    let targetLeft = reduced ? 0.5 : Math.sqrt(low);
    let targetRight = reduced ? 0.5 : Math.sqrt(high);

    if (!this.playing) {
      targetLeft *= 0.4;
      targetRight *= 0.4;
    }

    const follow = (current: number, target: number) =>
      current + (target - current) * (1 - Math.exp(-dt * (target > current ? 28 : 10)));
    const prevLeft = this.left;
    const prevRight = this.right;
    this.left = follow(this.left, targetLeft);
    this.right = follow(this.right, targetRight);

    const scale = (v: number) => Math.max(0.05, Math.min(0.85, v));
    if (this.leftEl) this.leftEl.style.height = `${(scale(this.left) * 100).toFixed(1)}%`;
    if (this.rightEl) this.rightEl.style.height = `${(scale(this.right) * 100).toFixed(1)}%`;

    this.settled =
      !this.playing &&
      Math.abs(this.left - prevLeft) < 0.0005 &&
      Math.abs(this.right - prevRight) < 0.0005;

    if (this.playing || !this.settled) {
      this.rafId = requestAnimationFrame(this.tick);
    } else {
      this.rafId = 0;
    }
  };
}

if (!customElements.get("pause-spectrum")) {
  customElements.define("pause-spectrum", PauseSpectrum);
}
