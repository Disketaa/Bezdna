import { Component } from "../core/component";
import type { AudioPeaks } from "../core/ipc";
import {
  AdaptivePeakEnvelope,
  computeBreathGlow,
  type BandEnvelopeConfig,
} from "../core/peaks-envelope";
import "./album-metadata.css";

const META_ENVELOPE: readonly [
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
] = [
  { attackTau: 0.022, fastDecayTau: 0.09, slowDecayTau: 0.4, minInterval: 0.1, maxInterval: 0.55 },
  { attackTau: 0.022, fastDecayTau: 0.09, slowDecayTau: 0.38, minInterval: 0.1, maxInterval: 0.55 },
  { attackTau: 0.016, fastDecayTau: 0.08, slowDecayTau: 0.34, minInterval: 0.09, maxInterval: 0.5 },
  { attackTau: 0.016, fastDecayTau: 0.075, slowDecayTau: 0.32, minInterval: 0.09, maxInterval: 0.5 },
];

const template = document.createElement("template");
template.innerHTML = `
  <div class="album-metadata">
    <div class="album-metadata__row">
      <div class="album-metadata__line">
        <span class="album-metadata__glow-text album-metadata__title-glow" aria-hidden="true"></span>
        <span class="album-metadata__title"></span>
      </div>
      <div class="album-metadata__author-row">
        <span class="album-metadata__info"></span>
        <span class="album-metadata__avatar" aria-hidden="true" hidden></span>
      </div>
    </div>
  </div>
`;

export class AlbumMetadata extends Component {
  static observedAttributes = ["title", "author", "year", "tracks", "avatar"];

  private titleEl: HTMLSpanElement | null = null;
  private titleGlowEl: HTMLSpanElement | null = null;
  private avatarEl: HTMLSpanElement | null = null;
  private infoEl: HTMLSpanElement | null = null;

  private envelope = new AdaptivePeakEnvelope();
  private rafId = 0;
  private lastTick = 0;
  private breathPhase = 0.6;
  private playing = false;

  protected override render(): void {
    if (!this.titleEl) {
      const fragment = template.content.cloneNode(true) as DocumentFragment;
      this.appendChild(fragment);
      this.titleEl = this.querySelector<HTMLSpanElement>(".album-metadata__title");
      this.titleGlowEl = this.querySelector<HTMLSpanElement>(".album-metadata__title-glow");
      this.avatarEl = this.querySelector<HTMLSpanElement>(".album-metadata__avatar");
      this.infoEl = this.querySelector<HTMLSpanElement>(".album-metadata__info");
    }
    this.applyText();
    this.updateGlow();
  }

  disconnectedCallback(): void {
    if (this.rafId) {
      cancelAnimationFrame(this.rafId);
      this.rafId = 0;
    }
  }

  protected attributeChangedCallback(): void {
    this.applyText();
  }

  setPlaying(playing: boolean): void {
    this.playing = playing;
    if (!playing) {
      this.envelope.clearTargets();
    } else if (!this.prefersReducedMotion() && !this.rafId) {
      this.lastTick = performance.now();
      this.rafId = requestAnimationFrame(this.tick);
    }
    this.updateGlow();
  }

  setPeaks(peaks: AudioPeaks): void {
    if (this.prefersReducedMotion()) {
      this.envelope.clearTargets();
      return;
    }
    if ((this.envelope.setTargets(peaks) || this.playing) && !this.rafId) {
      this.lastTick = performance.now();
      this.rafId = requestAnimationFrame(this.tick);
    }
  }

  private prefersReducedMotion(): boolean {
    return (
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    );
  }

  private tick = (now: number): void => {
    const dt = Math.min(0.05, Math.max(0.001, (now - this.lastTick) / 1000));
    this.lastTick = now;

    if (this.playing) {
      this.breathPhase += dt * 1.8;
    }

    const active = this.envelope.step(dt, META_ENVELOPE);
    this.updateGlow();

    if (active || this.playing) {
      this.rafId = requestAnimationFrame(this.tick);
    } else {
      this.rafId = 0;
    }
  };

  private updateGlow(): void {
    const reduced = this.prefersReducedMotion();
    if (reduced) {
      if (this.titleGlowEl) this.titleGlowEl.style.opacity = "0.22";
      return;
    }
    const glow = computeBreathGlow(this.envelope, this.breathPhase, this.playing);
    if (this.titleGlowEl) {
      this.titleGlowEl.style.opacity = (0.16 + glow * 0.68).toFixed(3);
    }
  }

  private applyText(): void {
    const title = this.getAttribute("title") ?? "";
    const info = this.composeInfo();
    const avatar = this.getAttribute("avatar");
    if (this.titleEl) this.titleEl.textContent = title;
    if (this.titleGlowEl) this.titleGlowEl.textContent = title;
    if (this.infoEl) this.infoEl.textContent = info;
    if (this.avatarEl) {
      this.avatarEl.hidden = !avatar;
      this.avatarEl.style.backgroundImage = avatar ? `url("${avatar}")` : "";
    }
  }

  private composeInfo(): string {
    const author = this.getAttribute("author")?.trim() ?? "";
    const year = this.getAttribute("year")?.trim() ?? "";
    const tracks = this.getAttribute("tracks")?.trim() ?? "";
    const parts: string[] = [];
    if (author) parts.push(author);
    if (year) parts.push(year);
    if (tracks) parts.push(`${tracks} tracks`);
    return parts.join(" · ");
  }
}

if (!customElements.get("album-metadata")) {
  customElements.define("album-metadata", AlbumMetadata);
}
