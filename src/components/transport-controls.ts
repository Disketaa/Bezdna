import playUrl from "../assets/icons/play.svg?url";
import pauseUrl from "../assets/icons/pause.svg?url";
import nextUrl from "../assets/icons/skip_next.svg?url";
import prevUrl from "../assets/icons/skip_previous.svg?url";
import shuffleUrl from "../assets/icons/shuffle.svg?url";
import repeatUrl from "../assets/icons/repeat.svg?url";
import signalUrl from "../assets/icons/signal.svg?url";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import type { AudioPeaks } from "../core/ipc";
import { applyAmbientGlow, DEFAULT_GLOW_ENVELOPE, GlowEnvelopeLoop } from "../core/peaks-envelope";
import type { PauseSpectrum } from "./pause-spectrum";
import { animatePress } from "../core/press";
import "../styles/ambient-glow.css";
import "../styles/glint.css";
import "./icon-button";
import "./pause-spectrum";
import "./transport-controls.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="transport-row">
    <icon-button class="transport-shuffle" ghost shortcut="R" label="${t("shuffleQueue")}"></icon-button>
    <icon-button class="transport-prev" ghost shortcut="←" label="${t("previous")}"></icon-button>
    <div class="transport-toggle-wrap">
      <span class="transport-toggle__glow ambient-glow" aria-hidden="true"></span>
      <icon-button class="transport-toggle" shortcut="Space | K"></icon-button>
    </div>
    <icon-button class="transport-next" ghost shortcut="→" label="${t("next")}"></icon-button>
    <icon-button class="transport-repeat" ghost label="${t("repeat")}" label-active="${t("disableRepeat")}"></icon-button>
    <div class="transport-wave-wrap">
      <span class="transport-wave__glow ambient-glow glint-rainbow-glow" aria-hidden="true"></span>
      <icon-button class="transport-wave glint-rainbow" ghost shortcut="T" label="${t("enableWave")}" label-active="${t("disableWave")}"></icon-button>
    </div>
  </div>
`;

export class TransportControls extends Component {
  static observedAttributes = ["playing"];

  private toggle: HTMLElement | null = null;
  private spectrum: PauseSpectrum | null = null;
  private glowEl: HTMLElement | null = null;
  private waveGlowEl: HTMLElement | null = null;
  private waveEnabled = false;
  private prev: HTMLElement | null = null;
  private next: HTMLElement | null = null;
  private shuffle: HTMLElement | null = null;
  private repeat: HTMLElement | null = null;
  private playing = false;
  private spectrumEnabled = true;
  private glowLoop = new GlowEnvelopeLoop(
    (glow, reduced) => {
      applyAmbientGlow(this.glowEl, glow, this.playing, reduced);
      applyAmbientGlow(this.waveGlowEl, glow, this.waveEnabled, reduced);
    },
    DEFAULT_GLOW_ENVELOPE,
  );

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.toggle = this.querySelector<HTMLElement>(".transport-toggle");
    this.glowEl = this.querySelector<HTMLElement>(".transport-toggle__glow");
    this.waveGlowEl = this.querySelector<HTMLElement>(".transport-wave__glow");
    this.prev = this.querySelector<HTMLElement>(".transport-prev");
    this.next = this.querySelector<HTMLElement>(".transport-next");
    this.shuffle = this.querySelector<HTMLElement>(".transport-shuffle");
    this.repeat = this.querySelector<HTMLElement>(".transport-repeat");
    this.prev?.setAttribute("icon", prevUrl);
    this.next?.setAttribute("icon", nextUrl);
    this.shuffle?.setAttribute("icon", shuffleUrl);
    this.repeat?.setAttribute("icon", repeatUrl);
    const wave = this.querySelector<HTMLElement>(".transport-wave");
    wave?.setAttribute("icon", signalUrl);
    this.playing = this.isPlayingAttribute();
    this.toggle?.addEventListener("click", () => this.togglePlayback());
    this.prev?.addEventListener("click", () => { if (!this.prev?.hasAttribute("disabled")) this.dispatch("transport-prev"); });
    this.next?.addEventListener("click", () => { if (!this.next?.hasAttribute("disabled")) this.dispatch("transport-next"); });
    this.shuffle?.addEventListener("click", () => {
      if (this.shuffle) animatePress(this.shuffle);
      this.dispatch("transport-shuffle");
    });
    this.repeat?.addEventListener("click", () => this.toggleFlag(this.repeat, "transport-repeat"));
    wave?.addEventListener("click", () => {
      if (!wave.hasAttribute("disabled")) this.dispatch("transport-wave");
    });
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
    this.spectrum?.setPeaks(peaks);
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
    this.glowLoop.setPlaying(this.playing);
    this.toggle.setAttribute("label", t(this.playing ? "pause" : "play"));
    this.toggle.setAttribute("icon", this.playing && !this.spectrumEnabled ? pauseUrl : playUrl);
    this.toggle.toggleAttribute("data-static-pause", !this.spectrumEnabled);
    this.toggle.toggleAttribute("toggled", this.playing);
    if (this.playing && this.spectrumEnabled) {
      if (!this.spectrum) {
        const button = this.toggle.querySelector<HTMLButtonElement>(".icon-button");
        if (!button) return;
        this.spectrum = document.createElement("pause-spectrum") as PauseSpectrum;
        this.spectrum.setAttribute("playing", "");
        button.appendChild(this.spectrum);
      }
    } else {
      this.spectrum?.remove();
      this.spectrum = null;
    }
  }

  press(which: "toggle" | "prev" | "next"): void {
    const el =
      which === "toggle" ? this.toggle : which === "prev" ? this.prev : this.next;
    if (!el?.hasAttribute("disabled")) animatePress(el);
  }

  setSpectrumEnabled(enabled: boolean): void {
    this.spectrumEnabled = enabled;
    this.sync();
  }

  setFlashEnabled(enabled: boolean): void {
    this.glowLoop.setEnabled(enabled);
  }

  setWaveEnabled(enabled: boolean): void {
    this.waveEnabled = enabled;
    this.waveGlowEl?.toggleAttribute("toggled", enabled);
    this.glowLoop.emit();
  }

  setNavigationAvailable(previous: boolean, next: boolean): void {
    this.prev?.toggleAttribute("disabled", !previous);
    this.next?.toggleAttribute("disabled", !next);
  }
}

if (!customElements.get("transport-controls")) {
  customElements.define("transport-controls", TransportControls);
}
