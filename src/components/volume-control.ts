import volumeUrl from "../assets/volume.svg?url";
import volumeMuteUrl from "../assets/volume_mute.svg?url";
import { Component } from "../core/component";
import { attachRange } from "../core/range";
import "./icon-button";
import "../styles/range.css";
import "./volume-control.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="volume">
    <icon-button class="volume__button" ghost label="Mute"></icon-button>
    <div class="range">
      <div class="range__track">
        <div class="range__fill"></div>
      </div>
    </div>
  </div>
`;

export class VolumeControl extends Component {
  static observedAttributes = ["volume"];

  private fill: HTMLDivElement | null = null;
  private button: HTMLElement | null = null;
  private muted = false;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.fill = this.querySelector<HTMLDivElement>(".range__fill");
    this.button = this.querySelector<HTMLElement>(".volume__button");
    this.button?.setAttribute("icon", volumeUrl);
    this.button?.setAttribute("icon-active", volumeMuteUrl);
    this.button?.addEventListener("click", () => this.toggleMute());
    const range = this.querySelector<HTMLElement>(".range");
    if (range) {
      attachRange(range, (ratio) => {
        this.muted = false;
        this.setAttribute("volume", String(ratio));
        this.apply();
        this.dispatchEvent(
          new CustomEvent("volume-change", {
            detail: { volume: ratio },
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

  private toggleMute(): void {
    this.muted = !this.muted;
    this.apply();
    this.dispatchEvent(
      new CustomEvent("volume-toggle", {
        detail: { muted: this.muted },
        bubbles: true,
        composed: true,
      }),
    );
  }

  private apply(): void {
    const raw = this.getAttribute("volume");
    const value = raw ? Number(raw) : 0;
    const volume = Number.isFinite(value) ? Math.min(Math.max(value, 0), 1) : 0;
    if (volume <= 0) this.muted = true;
    const effective = this.muted ? 0 : volume;
    this.fill?.style.setProperty("--progress", String(effective));
    this.button?.setAttribute("label", this.muted ? "Unmute" : "Mute");
    this.button?.toggleAttribute("toggled", this.muted);
  }
}

if (!customElements.get("volume-control")) {
  customElements.define("volume-control", VolumeControl);
}