import { Component } from "../core/component";
import { attachRange } from "../core/range";
import "../styles/range.css";
import "./track-progress.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="track-progress">
    <span class="track-progress__time track-progress__time--current">0:00</span>
    <div class="range">
      <div class="range__track">
        <div class="range__fill"></div>
      </div>
    </div>
    <span class="track-progress__time track-progress__time--total">0:00</span>
  </div>
`;

export class TrackProgress extends Component {
  static observedAttributes = ["position", "duration"];

  private fill: HTMLDivElement | null = null;
  private current: HTMLSpanElement | null = null;
  private total: HTMLSpanElement | null = null;
  private range: HTMLElement | null = null;
  private duration = 0;
  private target = 0;
  private shown = 0;
  private raf = 0;
  private last = 0;
  private seeking = false;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.fill = this.querySelector<HTMLDivElement>(".range__fill");
    this.current = this.querySelector<HTMLSpanElement>(".track-progress__time--current");
    this.total = this.querySelector<HTMLSpanElement>(".track-progress__time--total");
    this.range = this.querySelector<HTMLElement>(".range");
    if (this.range) {
      attachRange(
        this.range,
        (ratio) => {
          this.preview(ratio);
        },
        (ratio) => {
          const duration = this.number("duration");
          const position = ratio * duration;
          this.setAttribute("position", String(Math.round(position)));
          this.apply();
          this.dispatchEvent(
            new CustomEvent("track-seek", {
              detail: { positionMs: Math.round(position * 1000) },
              bubbles: true,
              composed: true,
            }),
          );
        },
      );
    }
    this.apply();
  }

  disconnectedCallback(): void {
    if (this.raf) {
      cancelAnimationFrame(this.raf);
      this.raf = 0;
    }
  }

  protected attributeChangedCallback(): void {
    if (this.range?.classList.contains("range--dragging")) {
      return;
    }
    this.apply();
  }

  private preview(ratio: number): void {
    if (this.raf) {
      cancelAnimationFrame(this.raf);
      this.raf = 0;
    }
    this.last = 0;
    const duration = this.number("duration");
    const position = ratio * duration;
    this.duration = duration;
    this.shown = position;
    this.target = position;
    if (this.current) this.current.textContent = formatTime(position);
    this.paint();
  }

  private apply(): void {
    const loading = this.hasAttribute("loading");
    const position = loading ? 0 : this.number("position");
    const duration = this.number("duration");
    this.duration = duration;
    if (this.current) this.current.textContent = formatTime(position);
    if (this.total) this.total.textContent = formatTime(duration);
    if (!this.seeking) {
      this.target = position;
      if (loading || Math.abs(this.target - this.shown) > 2 || this.shown === 0) {
        this.shown = this.target;
        this.paint();
      }
    }
    if (!this.raf) this.raf = requestAnimationFrame(this.tick);
  }

  seekTo(ratio: number): void {
    const clamped = Math.min(Math.max(ratio, 0), 1);
    this.target = clamped * this.duration;
    this.seeking = true;
    this.last = 0;
    if (this.current) this.current.textContent = formatTime(this.target);
    if (!this.raf) this.raf = requestAnimationFrame(this.tick);
  }

  private tick = (now: number): void => {
    if (!this.last) this.last = now;
    const dt = Math.min((now - this.last) / 1000, 0.1);
    this.last = now;
    if (this.seeking) {
      const diff = this.target - this.shown;
      if (Math.abs(diff) < 0.5) {
        this.shown = this.target;
        this.seeking = false;
      } else {
        this.shown += diff * 0.22;
      }
      this.paint();
      if (this.seeking || this.shown !== this.target) {
        this.raf = requestAnimationFrame(this.tick);
      } else {
        this.raf = 0;
        this.last = 0;
      }
      return;
    }
    const diff = this.target - this.shown;
    if (Math.abs(diff) < 0.02 || Math.abs(diff) > 2) {
      this.shown = this.target;
    } else {
      this.shown += Math.sign(diff) * Math.min(Math.abs(diff), dt);
    }
    this.paint();
    if (this.shown !== this.target) {
      this.raf = requestAnimationFrame(this.tick);
    } else {
      this.raf = 0;
      this.last = 0;
    }
  };

  private paint(): void {
    if (!this.fill) return;
    const ratio = this.duration > 0 ? Math.min(Math.max(this.shown / this.duration, 0), 1) : 0;
    this.fill.style.setProperty("--progress", String(ratio));
  }

  private number(name: string): number {
    const raw = this.getAttribute(name);
    const value = raw ? Number(raw) : 0;
    return Number.isFinite(value) && value > 0 ? value : 0;
  }
}

function formatTime(seconds: number): string {
  const total = Math.floor(seconds);
  const minutes = Math.floor(total / 60);
  const rest = total % 60;
  return `${minutes}:${rest.toString().padStart(2, "0")}`;
}

if (!customElements.get("track-progress")) {
  customElements.define("track-progress", TrackProgress);
}