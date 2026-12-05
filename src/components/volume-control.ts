import volumeUrl from "../assets/icons/volume.svg?url";
import volumeMuteUrl from "../assets/icons/volume_mute.svg?url";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import { attachRange } from "../core/range";
import { attachRangeTooltip } from "../core/tooltip";
import "./icon-button";
import "../styles/range.css";
import "./volume-control.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="volume">
    <icon-button class="volume__button" ghost shortcut="M" label="${t("mute")}"></icon-button>
    <div class="range">
      <div class="range__track">
        <div class="range__fill"></div>
      </div>
    </div>
  </div>
`;

export class VolumeControl extends Component {
  static observedAttributes = ["volume", "muted"];

  private fill: HTMLDivElement | null = null;
  private button: HTMLElement | null = null;
  private muted = false;
  private lastNonZero = 0.7;

  protected override render(): void {
    if (!this.fill) {
      const fragment = template.content.cloneNode(true) as DocumentFragment;
      this.appendChild(fragment);
      this.fill = this.querySelector<HTMLDivElement>(".range__fill");
      this.button = this.querySelector<HTMLElement>(".volume__button");
      this.button?.setAttribute("icon", volumeUrl);
      this.button?.setAttribute("icon-active", volumeMuteUrl);
      this.button?.addEventListener("click", () => this.toggleMute());
      const range = this.querySelector<HTMLElement>(".range");
      if (range) {
        attachRangeTooltip(
          range,
          (ratio) => `${Math.round(ratio * 100)}%`,
          (ratio) => {
            const backwards = ratio < (this.muted ? 0 : this.readVolume());
            const expanded = !!document.querySelector(
              "dive-block:not([hidden]) .dive__queue--expanded:not([hidden])",
            );
            return backwards ? (expanded ? "↓" : "S | ↓") : expanded ? "↑" : "W | ↑";
          },
        );
        attachRange(range, (ratio) => {
          this.muted = ratio <= 0;
          if (ratio > 0) this.lastNonZero = ratio;
          this.setAttribute("volume", String(ratio));
          this.toggleAttribute("muted", this.muted);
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
    }
    this.muted = this.hasAttribute("muted");
    this.apply();
  }

  protected attributeChangedCallback(name: string): void {
    if (name === "muted") {
      this.muted = this.hasAttribute("muted");
    }
    this.apply();
  }

  toggleMute(): void {
    const nextMuted = !this.muted;
    this.muted = nextMuted;
    let effective = this.readVolume();
    if (!nextMuted && effective <= 0) {
      effective = this.lastNonZero > 0 ? this.lastNonZero : 0.7;
      this.setAttribute("volume", String(effective));
    }
    this.toggleAttribute("muted", nextMuted);
    this.apply();
    this.dispatchEvent(
      new CustomEvent("volume-toggle", {
        detail: { muted: nextMuted, volume: nextMuted ? 0 : effective },
        bubbles: true,
        composed: true,
      }),
    );
  }

  private readVolume(): number {
    const raw = this.getAttribute("volume");
    const value = raw ? Number(raw) : 0;
    return Number.isFinite(value) ? Math.min(Math.max(value, 0), 1) : 0;
  }

  private apply(): void {
    const volume = this.readVolume();
    if (volume > 0) this.lastNonZero = volume;
    if (volume <= 0) this.muted = true;
    const effective = this.muted ? 0 : volume;
    this.fill?.style.setProperty("--progress", String(effective));
    this.button?.setAttribute("label", t(this.muted ? "unmute" : "mute"));
    this.button?.toggleAttribute("toggled", this.muted);
  }
}

if (!customElements.get("volume-control")) {
  customElements.define("volume-control", VolumeControl);
}
