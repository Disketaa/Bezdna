import { Component } from "../core/component";
import type { AudioPeaks } from "../core/ipc";
import { DEFAULT_GLOW_ENVELOPE, GlowEnvelopeLoop } from "../core/peaks-envelope";
import { formatTrackTitle, renderTrackTitle } from "../core/track-format";
import "./album-metadata.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="album-metadata">
    <div class="album-metadata__row">
      <div class="album-metadata__line">
        <span class="album-metadata__glow-text album-metadata__title-glow" aria-hidden="true"></span>
        <span class="album-metadata__title"></span>
      </div>
      <span class="album-metadata__info"></span>
    </div>
  </div>
`;

export class AlbumMetadata extends Component {
  static observedAttributes = ["track-title", "author", "year", "tracks"];

  private titleEl: HTMLSpanElement | null = null;
  private titleGlowEl: HTMLSpanElement | null = null;
  private infoEl: HTMLSpanElement | null = null;

  private glowLoop = new GlowEnvelopeLoop(
    (glow, reduced) => this.updateGlow(glow, reduced),
    DEFAULT_GLOW_ENVELOPE,
    0.6,
  );

  protected override render(): void {
    if (!this.titleEl) {
      const fragment = template.content.cloneNode(true) as DocumentFragment;
      this.appendChild(fragment);
      this.titleEl = this.querySelector<HTMLSpanElement>(".album-metadata__title");
      this.titleGlowEl = this.querySelector<HTMLSpanElement>(".album-metadata__title-glow");
      this.infoEl = this.querySelector<HTMLSpanElement>(".album-metadata__info");
    }
    this.applyText();
    this.glowLoop.emit();
  }

  disconnectedCallback(): void {
    this.glowLoop.stop();
  }

  protected attributeChangedCallback(): void {
    this.applyText();
  }

  setPlaying(playing: boolean): void {
    this.glowLoop.setPlaying(playing);
  }

  setPeaks(peaks: AudioPeaks): void {
    this.glowLoop.setPeaks(peaks);
  }

  private updateGlow(glow: number, reduced: boolean): void {
    if (!this.titleGlowEl) return;
    this.titleGlowEl.style.opacity = reduced ? "0.22" : (0.16 + glow * 0.68).toFixed(3);
  }

  private applyText(): void {
    const rawTitle = this.getAttribute("track-title") ?? "";
    const author = this.getAttribute("author") ?? "";
    const title = formatTrackTitle(rawTitle, author);
    const info = this.composeInfo();
    renderTrackTitle(this.titleEl, rawTitle, author);
    if (this.titleGlowEl) this.titleGlowEl.textContent = title;
    if (this.infoEl) this.infoEl.textContent = info;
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
