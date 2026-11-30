import { getCoverAccentHex } from "../core/averagecolor";
import { Component } from "../core/component";
import { getCachedAccentHex, getCachedAvatarUrl, getCachedCoverUrl } from "../core/cover";
import type { AudioPeaks, Track } from "../core/ipc";
import { applyAmbientGlow, DEFAULT_GLOW_ENVELOPE, GlowEnvelopeLoop } from "../core/peaks-envelope";
import { renderTrackTitle } from "../core/track-format";
import "../styles/reactive-outline.css";
import "../styles/ambient-glow.css";
import "./author-avatar";
import type { AuthorAvatar } from "./author-avatar";
import "./music-card.css";

const template = document.createElement("template");
template.innerHTML = `
  <span class="music-card__glow ambient-glow" aria-hidden="true"></span>
  <button class="music-card reveal-outline" type="button">
    <span class="reactive-outline" aria-hidden="true"></span>
    <span class="music-card__inner-glow" aria-hidden="true"></span>
    <span class="music-card__bg" aria-hidden="true"></span>
    <span class="music-card__scrim" aria-hidden="true"></span>
    <span class="music-card__title"></span>
    <span class="music-card__author-row">
      <span class="music-card__author"></span>
      <author-avatar class="music-card__avatar" hidden></author-avatar>
    </span>
  </button>
`;

export class MusicCard extends Component {
  static observedAttributes = ["title", "author", "cover", "avatar", "active"];

  track: Track | null = null;

  private buttonEl: HTMLButtonElement | null = null;
  private glowEl: HTMLSpanElement | null = null;
  private bgEl: HTMLSpanElement | null = null;
  private titleEl: HTMLSpanElement | null = null;
  private authorEl: HTMLSpanElement | null = null;
  private avatarEl: AuthorAvatar | null = null;
  private rendered = false;
  private coverRequestId = 0;
  private avatarRequestId = 0;
  private loadedCoverKey: string | null = null;
  private loadedAvatarKey: string | null = null;
  private hasCover = false;
  private glowLoop = new GlowEnvelopeLoop(
    (glow, reduced) => this.updateGlow(glow, reduced),
    DEFAULT_GLOW_ENVELOPE,
  );

  protected override render(): void {
    if (!this.rendered) {
      this.rendered = true;
      if (!this.querySelector(".music-card")) {
        const fragment = template.content.cloneNode(true) as DocumentFragment;
        this.appendChild(fragment);
      }
      this.buttonEl = this.querySelector<HTMLButtonElement>(".music-card");
      this.glowEl = this.querySelector<HTMLSpanElement>(".music-card__glow");
      this.bgEl = this.querySelector<HTMLSpanElement>(".music-card__bg");
      this.titleEl = this.querySelector<HTMLSpanElement>(".music-card__title");
      this.authorEl = this.querySelector<HTMLSpanElement>(".music-card__author");
      this.avatarEl = this.querySelector<AuthorAvatar>(".music-card__avatar");
      this.buttonEl?.addEventListener("click", () => {
        if (this.track?.playable === false) return;
        this.dispatchEvent(
          new CustomEvent("card-select", {
            detail: { track: this.track },
            bubbles: true,
            composed: true,
          }),
        );
      });
    }
    this.apply();
    this.applyCover();
    this.applyAvatar();
  }

  disconnectedCallback(): void {
    this.glowLoop.stop();
  }

  setPlaying(playing: boolean): void {
    const active = playing && this.hasAttribute("active");
    this.buttonEl?.classList.toggle("music-card--playing", active);
    this.buttonEl?.querySelector(".reactive-outline")?.classList.toggle("reactive-outline--playing", active);
    this.glowLoop.setPlaying(active);
  }

  setPeaks(peaks: AudioPeaks): void {
    if (!this.hasAttribute("active")) return;
    this.glowLoop.setPeaks(peaks.map((peak) => Math.pow(Math.max(0, Math.min(255, peak)) / 255, 0.7) * 255) as AudioPeaks);
  }

  protected attributeChangedCallback(name: string): void {
    if (name === "cover") {
      this.applyCover();
    } else if (name === "avatar") {
      this.applyAvatar();
    } else {
      this.apply();
    }
  }

  setTrack(track: Track | null): void {
    this.track = track;
    this.apply();
    this.applyCover();
    this.applyAvatar();
  }

  private apply(): void {
    const rawTitle = this.track?.title ?? this.getAttribute("title") ?? "";
    const author = this.track?.artist ?? this.getAttribute("author") ?? "";
    const active = this.hasAttribute("active");
    const unavailable = this.track?.playable === false;

    renderTrackTitle(this.titleEl, rawTitle, author);
    if (this.authorEl) this.authorEl.textContent = author;

    if (this.buttonEl) {
      this.buttonEl.classList.toggle("music-card--active", active);
      this.buttonEl.classList.toggle("music-card--unavailable", unavailable);
      this.buttonEl.disabled = unavailable;
      this.buttonEl.setAttribute("aria-disabled", unavailable ? "true" : "false");
      if (active) {
        this.buttonEl.setAttribute("aria-current", "true");
      } else {
        this.buttonEl.removeAttribute("aria-current");
      }
      if (unavailable && this.track?.unavailable_reason) {
        this.buttonEl.title = this.track.unavailable_reason;
      } else {
        this.buttonEl.removeAttribute("title");
      }
    }
    if (!active) {
      this.buttonEl?.classList.remove("music-card--playing");
      this.buttonEl?.querySelector(".reactive-outline")?.classList.remove("reactive-outline--playing");
      this.glowLoop.setPlaying(false);
    } else {
      this.glowLoop.emit();
    }
  }

  private applyCover(): void {
    if (!this.bgEl) return;
    const attrCover = this.getAttribute("cover");
    if (attrCover) {
      if (this.loadedCoverKey === `attr:${attrCover}`) return;
      this.loadedCoverKey = `attr:${attrCover}`;
      const requestId = ++this.coverRequestId;
      this.setBackgroundImage(attrCover);
      this.setCardAccent(null);
      void getCoverAccentHex(attrCover)
        .then((hex) => {
          if (requestId === this.coverRequestId) {
            this.setCardAccent(hex);
          }
        })
        .catch(() => {});
      return;
    }

    const track = this.track;
    if (!track?.thumbnail_url) {
      this.loadedCoverKey = null;
      ++this.coverRequestId;
      this.bgEl.classList.remove("cover-loading");
      this.setBackgroundImage(null);
      this.setCardAccent(null);
      return;
    }

    const key = `track:${track.id}:${track.thumbnail_url}`;
    if (this.loadedCoverKey === key) return;
    this.loadedCoverKey = key;

    const requestId = ++this.coverRequestId;
    this.setBackgroundImage(null);
    this.setCardAccent(null);
    this.bgEl.classList.add("cover-loading");
    void getCachedCoverUrl(track).then((url) => {
      if (requestId !== this.coverRequestId || this.track?.id !== track.id) return;
      this.bgEl?.classList.remove("cover-loading");
      this.setBackgroundImage(url);
      if (!url) return;
      void getCachedAccentHex(track).then((hex) => {
        if (requestId !== this.coverRequestId || this.track?.id !== track.id) return;
        this.setCardAccent(hex);
      });
    });
  }

  private applyAvatar(): void {
    if (!this.avatarEl) return;
    const attrAvatar = this.getAttribute("avatar");
    if (attrAvatar) {
      if (this.loadedAvatarKey === `attr:${attrAvatar}`) return;
      this.loadedAvatarKey = `attr:${attrAvatar}`;
      ++this.avatarRequestId;
      this.avatarEl.setSrc(attrAvatar);
      return;
    }

    const track = this.track;
    if (!track?.avatar_url) {
      this.loadedAvatarKey = null;
      ++this.avatarRequestId;
      this.avatarEl.setSrc(null);
      return;
    }

    const key = `track:${track.id}:${track.avatar_url}`;
    if (this.loadedAvatarKey === key) return;
    this.loadedAvatarKey = key;

    const requestId = ++this.avatarRequestId;
    this.avatarEl.setSrc(null);
    void getCachedAvatarUrl(track).then((url) => {
      if (requestId !== this.avatarRequestId || this.track?.id !== track.id) return;
      this.avatarEl?.setSrc(url);
    });
  }

  private setBackgroundImage(url: string | null): void {
    this.hasCover = Boolean(url);
    if (this.bgEl) {
      this.bgEl.style.backgroundImage = url ? `url("${url}")` : "";
      this.bgEl.classList.toggle("music-card__bg--visible", this.hasCover);
    }
    if (this.glowEl) this.glowEl.style.backgroundImage = url ? `url("${url}")` : "";
    this.glowLoop.emit();
  }

  private updateGlow(glow: number, reduced: boolean): void {
    applyAmbientGlow(this.glowEl, glow, this.hasAttribute("active"), reduced);
    const strength = reduced ? 30 : 8 + Math.min(1, glow) * 80;
    this.buttonEl?.style.setProperty("--artist-glow-strength", `${strength}%`);
    this.buttonEl?.style.setProperty("--artist-inner-strength", `${reduced ? 60 : Math.min(100, 12 + Math.min(1, glow) * 70)}%`);
  }

  private setCardAccent(accentHex: string | null): void {
    if (accentHex) {
      this.style.setProperty("--card-accent", accentHex);
    } else {
      this.style.removeProperty("--card-accent");
    }
  }
}

if (!customElements.get("music-card")) {
  customElements.define("music-card", MusicCard);
}
