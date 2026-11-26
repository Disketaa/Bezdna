import { Component } from "../core/component";
import type { StreamFailureKind, Track } from "../core/ipc";
import { formatTrackTitle } from "../core/track-format";
import "./track-row.css";

const BADGE_LABELS: Record<StreamFailureKind, string> = {
  unsupported_format: "Unsupported",
  preview_only: "Preview only",
  drm_protected: "DRM protected",
  private_track: "Private",
  region_restricted: "Region blocked",
  third_party_playback_disabled: "Playback disabled",
  network_failure: "Unavailable",
};

const template = document.createElement("template");
template.innerHTML = `
  <button class="track-row__button reveal-outline" type="button">
    <span class="track-row__title"></span>
    <span class="track-row__badge" hidden></span>
    <span class="track-row__artist"></span>
  </button>
`;

export class TrackRow extends Component {
  static observedAttributes = ["active"];

  track: Track | null = null;

  private buttonEl: HTMLButtonElement | null = null;
  private titleEl: HTMLSpanElement | null = null;
  private badgeEl: HTMLSpanElement | null = null;
  private artistEl: HTMLSpanElement | null = null;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.buttonEl = this.querySelector<HTMLButtonElement>(".track-row__button");
    this.titleEl = this.querySelector<HTMLSpanElement>(".track-row__title");
    this.badgeEl = this.querySelector<HTMLSpanElement>(".track-row__badge");
    this.artistEl = this.querySelector<HTMLSpanElement>(".track-row__artist");
    this.buttonEl?.addEventListener("click", () => {
      if (this.track && this.track.playable !== false) {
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
    const unavailable = this.track?.playable === false;
    if (this.titleEl) {
      this.titleEl.textContent = this.track
        ? formatTrackTitle(this.track.title, this.track.artist)
        : "";
    }
    if (this.artistEl) this.artistEl.textContent = this.track?.artist ?? "";
    if (this.badgeEl) {
      if (unavailable) {
        const kind = this.track?.unavailable_kind;
        this.badgeEl.textContent = kind ? BADGE_LABELS[kind] : "Unavailable";
        this.badgeEl.hidden = false;
      } else {
        this.badgeEl.textContent = "";
        this.badgeEl.hidden = true;
      }
    }
    if (this.buttonEl) {
      this.buttonEl.classList.toggle("track-row__button--active", this.hasAttribute("active"));
      this.buttonEl.classList.toggle("track-row__button--unavailable", unavailable);
      this.buttonEl.disabled = unavailable;
      this.buttonEl.setAttribute("aria-disabled", unavailable ? "true" : "false");
      if (unavailable && this.track?.unavailable_reason) {
        this.buttonEl.title = this.track.unavailable_reason;
      } else {
        this.buttonEl.removeAttribute("title");
      }
    }
  }
}

if (!customElements.get("track-row")) {
  customElements.define("track-row", TrackRow);
}
