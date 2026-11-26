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

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.fill = this.querySelector<HTMLDivElement>(".range__fill");
    this.current = this.querySelector<HTMLSpanElement>(".track-progress__time--current");
    this.total = this.querySelector<HTMLSpanElement>(".track-progress__time--total");
    const range = this.querySelector<HTMLElement>(".range");
    if (range) {
      attachRange(range, (ratio) => {
        const duration = this.number("duration");
        const position = ratio * duration;
        this.setAttribute("position", String(Math.round(position)));
        this.dispatchEvent(
          new CustomEvent("track-seek", {
            detail: { positionMs: Math.round(position * 1000) },
            bubbles: true,
            composed: true,
          }),
        );
      });
    }
    this.apply();
  }

  protected attributeChangedCallback(): void {
    this.apply();
  }

  private apply(): void {
    const position = this.number("position");
    const duration = this.number("duration");
    if (this.current) this.current.textContent = formatTime(position);
    if (this.total) this.total.textContent = formatTime(duration);
    if (this.fill) {
      const ratio = duration > 0 ? Math.min(position / duration, 1) : 0;
      this.fill.style.setProperty("--progress", String(ratio));
    }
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