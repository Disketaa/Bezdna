import playUrl from "../assets/play.svg?url";
import pauseUrl from "../assets/pause.svg?url";
import nextUrl from "../assets/skip_next.svg?url";
import prevUrl from "../assets/skip_previous.svg?url";
import shuffleUrl from "../assets/shuffle.svg?url";
import repeatUrl from "../assets/repeat.svg?url";
import { Component } from "../core/component";
import type { AudioPeaks } from "../core/ipc";
import { applyAmbientGlow, DEFAULT_GLOW_ENVELOPE, GlowEnvelopeLoop } from "../core/peaks-envelope";
import { animatePress } from "../core/press";
import "../styles/ambient-glow.css";
import "./icon-button";
import "./transport-controls.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="transport-row">
    <icon-button class="transport-shuffle" ghost label="Shuffle"></icon-button>
    <icon-button class="transport-prev" ghost label="Previous"></icon-button>
    <div class="transport-toggle-wrap">
      <span class="transport-toggle__glow ambient-glow" aria-hidden="true"></span>
      <icon-button class="transport-toggle"></icon-button>
    </div>
    <icon-button class="transport-next" ghost label="Next"></icon-button>
    <icon-button class="transport-repeat" ghost label="Repeat"></icon-button>
    <icon-button class="transport-snapshot" ghost label="Snapshot"></icon-button>
  </div>
`;

const snapshotIcon =
  "data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><circle cx='12' cy='12' r='7' fill='%23e11d48'/></svg>";

export class TransportControls extends Component {
  static observedAttributes = ["playing"];

  private toggle: HTMLElement | null = null;
  private glowEl: HTMLSpanElement | null = null;
  private prev: HTMLElement | null = null;
  private next: HTMLElement | null = null;
  private shuffle: HTMLElement | null = null;
  private repeat: HTMLElement | null = null;
  private snapshot: HTMLElement | null = null;
  private playing = false;
  private glowLoop = new GlowEnvelopeLoop(
    (glow, reduced) => applyAmbientGlow(this.glowEl, glow, this.playing, reduced),
    DEFAULT_GLOW_ENVELOPE,
  );

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.toggle = this.querySelector<HTMLElement>(".transport-toggle");
    this.glowEl = this.querySelector<HTMLSpanElement>(".transport-toggle__glow");
    this.prev = this.querySelector<HTMLElement>(".transport-prev");
    this.next = this.querySelector<HTMLElement>(".transport-next");
    this.shuffle = this.querySelector<HTMLElement>(".transport-shuffle");
    this.repeat = this.querySelector<HTMLElement>(".transport-repeat");
    this.snapshot = this.querySelector<HTMLElement>(".transport-snapshot");
    this.snapshot?.setAttribute("icon", snapshotIcon);
    this.prev?.setAttribute("icon", prevUrl);
    this.next?.setAttribute("icon", nextUrl);
    this.shuffle?.setAttribute("icon", shuffleUrl);
    this.repeat?.setAttribute("icon", repeatUrl);
    this.playing = this.isPlayingAttribute();
    this.toggle?.addEventListener("click", () => this.togglePlayback());
    this.prev?.addEventListener("click", () => this.dispatch("transport-prev"));
    this.next?.addEventListener("click", () => this.dispatch("transport-next"));
    this.shuffle?.addEventListener("click", () => this.toggleFlag(this.shuffle, "transport-shuffle"));
    this.repeat?.addEventListener("click", () => this.toggleFlag(this.repeat, "transport-repeat"));
    this.snapshot?.addEventListener("click", () => this.dispatch("transport-snapshot"));
    this.sync();
  }

  disconnectedCallback(): void {
    this.glowLoop.stop();
  }

  protected attributeChangedCallback(): void {
    this.playing = this.isPlayingAttribute();
    this.sync();
  }

  setPeaks(peaks: AudioPeaks): void {
    if (!this.playing) return;
    this.glowLoop.setPeaks(peaks);
  }

  private isPlayingAttribute(): boolean {
    const value = this.getAttribute("playing");
    return value !== null && value !== "false";
  }

  private togglePlayback(): void {
    this.playing = !this.playing;
    this.sync();
    this.dispatch("transport-toggle", { playing: this.playing });
  }

  private dispatch(name: string, detail?: Record<string, unknown>): void {
    this.dispatchEvent(
      new CustomEvent(name, { detail, bubbles: true, composed: true }),
    );
  }

  private toggleFlag(el: HTMLElement | null, eventName: string): void {
    if (!el) return;
    const active = el.toggleAttribute("toggled");
    this.dispatch(eventName, { active });
  }

  private sync(): void {
    if (!this.toggle) return;
    this.toggle.setAttribute("icon", this.playing ? pauseUrl : playUrl);
    this.toggle.setAttribute("label", this.playing ? "Pause" : "Play");
    this.toggle.toggleAttribute("toggled", this.playing);
    this.glowLoop.setPlaying(this.playing);
  }

  press(which: "toggle" | "prev" | "next"): void {
    const el =
      which === "toggle" ? this.toggle : which === "prev" ? this.prev : this.next;
    animatePress(el);
  }
}

if (!customElements.get("transport-controls")) {
  customElements.define("transport-controls", TransportControls);
}