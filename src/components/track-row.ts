import { Component } from "../core/component";
import type { Track } from "../core/ipc";
import "./track-row.css";

const template = document.createElement("template");
template.innerHTML = `
  <button class="track-row__button" type="button">
    <span class="track-row__title"></span>
    <span class="track-row__artist"></span>
  </button>
`;

export class TrackRow extends Component {
  static observedAttributes = ["active"];

  track: Track | null = null;

  private buttonEl: HTMLButtonElement | null = null;
  private titleEl: HTMLSpanElement | null = null;
  private artistEl: HTMLSpanElement | null = null;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.buttonEl = this.querySelector<HTMLButtonElement>(".track-row__button");
    this.titleEl = this.querySelector<HTMLSpanElement>(".track-row__title");
    this.artistEl = this.querySelector<HTMLSpanElement>(".track-row__artist");
    this.buttonEl?.addEventListener("click", () => {
      if (this.track) {
        this.dispatchEvent(
          new CustomEvent("track-select", {
            detail: { track: this.track },
            bubbles: true,
            composed: true,
          }),
        );
      }
    });
    this.apply();
  }

  protected attributeChangedCallback(): void {
    this.apply();
  }

  setTrack(track: Track): void {
    this.track = track;
    this.apply();
  }

  private apply(): void {
    if (this.titleEl) this.titleEl.textContent = this.track?.title ?? "";
    if (this.artistEl) this.artistEl.textContent = this.track?.artist ?? "";
    this.buttonEl?.classList.toggle("track-row__button--active", this.hasAttribute("active"));
  }
}

if (!customElements.get("track-row")) {
  customElements.define("track-row", TrackRow);
}