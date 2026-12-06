import { getCoverAccentHex } from "../core/averagecolor";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import { getCachedAccentHex, getCachedAvatarUrl, getCachedCoverUrl } from "../core/cover";
import type { AudioPeaks, Track } from "../core/ipc";
import { applyAmbientGlow, DEFAULT_GLOW_ENVELOPE, GlowEnvelopeLoop } from "../core/peaks-envelope";
import { renderTrackTitle } from "../core/track-format";
import "../styles/ambient-glow.css";
import "./author-avatar";
import type { AuthorAvatar } from "./author-avatar";
import "./music-card.css";

const MAX_COVERS_PER_FRAME = 5;
const coverQueue: Array<() => boolean> = [];
let coverQueueFrame = 0;

function enqueueCoverLoad(task: () => void): () => boolean {
  let cancelled = false;
  const run = (): boolean => {
    if (cancelled) return false;
    task();
    return true;
  };
  coverQueue.push(run);
  if (!coverQueueFrame) {
    coverQueueFrame = requestAnimationFrame(flushCoverQueue);
  }
  return () => {
    const wasActive = !cancelled;
    cancelled = true;
    return wasActive;
  };
}

function flushCoverQueue(): void {
  coverQueueFrame = 0;
  let started = 0;
  while (coverQueue.length > 0 && started < MAX_COVERS_PER_FRAME) {
    const task = coverQueue.shift();
    if (task && task()) {
      started += 1;
    }
  }
  if (coverQueue.length > 0) {
    coverQueueFrame = requestAnimationFrame(flushCoverQueue);
  }
}

const template = document.createElement("template");
template.innerHTML = `
  <span class="music-card__glow ambient-glow" aria-hidden="true"></span>
  <button class="music-card reveal-outline" type="button">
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
  static observedAttributes = ["track-title", "author", "cover", "avatar", "active"];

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
  private cancelCoverLoad: (() => boolean) | null = null;
  private cancelAvatarLoad: (() => boolean) | null = null;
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
        this.prepend(fragment);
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
    if (this.cancelCoverLoad?.()) this.loadedCoverKey = null;
    this.cancelCoverLoad = null;
    if (this.cancelAvatarLoad?.()) this.loadedAvatarKey = null;
    this.cancelAvatarLoad = null;
  }

  setPlaying(playing: boolean): void {
    const active = playing && this.hasAttribute("active");
    this.buttonEl?.classList.toggle("music-card--playing", active);
    this.glowLoop.setPlaying(active);
  }

  setPeaks(peaks: AudioPeaks): void {
    if (!this.hasAttribute("active")) return;
    this.glowLoop.setPeaks(
      peaks.map(
        (peak) => Math.pow(Math.max(0, Math.min(255, peak)) / 255, 0.7) * 255,
      ) as AudioPeaks,
    );
  }

  setFlashEnabled(enabled: boolean): void {
    this.glowLoop.setEnabled(enabled);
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
    const rawTitle = this.track?.title ?? this.getAttribute("track-title") ?? "";
    const author = this.track?.artist ?? this.getAttribute("author") ?? "";
    const active = this.hasAttribute("active");
    const unavailable = this.track?.playable === false;

    renderTrackTitle(this.titleEl, rawTitle, author);
    if (this.titleEl) this.titleEl.dataset.diveGlintText = rawTitle;
    if (this.authorEl) {
      this.authorEl.textContent = author;
      this.authorEl.dataset.diveGlintText = author;
    }

    if (this.buttonEl) {
      this.buttonEl.classList.toggle("music-card--active", active);
      this.buttonEl.classList.toggle("music-card--unavailable", unavailable);
      this.buttonEl.disabled = unavailable;
      if (unavailable) delete this.buttonEl.dataset.tooltip;
      else this.buttonEl.dataset.tooltip = t("playCard");
      this.buttonEl.setAttribute("aria-disabled", unavailable ? "true" : "false");
      if (active) {
        this.buttonEl.setAttribute("aria-current", "true");
      } else {
        this.buttonEl.removeAttribute("aria-current");
      }
      if (unavailable && this.track?.unavailable_reason) {
        this.dataset.tooltip = this.track.unavailable_reason;
      } else {
        delete this.dataset.tooltip;
      }
    }
    if (!active) {
      this.buttonEl?.classList.remove("music-card--playing");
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
    this.cancelCoverLoad?.();
    this.cancelCoverLoad = enqueueCoverLoad(() => {
      this.cancelCoverLoad = null;
      if (requestId !== this.coverRequestId || this.track?.id !== track.id) return;
      void getCachedCoverUrl(track).then((url) => {
        if (requestId !== this.coverRequestId || this.track?.id !== track.id) return;
        this.bgEl?.classList.remove("cover-loading");
        this.setBackgroundImage(url);
        if (url && this.bgEl && !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) {
          this.bgEl.animate([{ opacity: 0 }, { opacity: 1 }], {
            duration: 220,
            easing: "ease-out",
          });
        }
        if (!url) return;
        void getCachedAccentHex(track).then((hex) => {
          if (requestId !== this.coverRequestId || this.track?.id !== track.id) return;
          this.setCardAccent(hex);
        });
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
    this.cancelAvatarLoad?.();
    this.cancelAvatarLoad = enqueueCoverLoad(() => {
      this.cancelAvatarLoad = null;
      if (requestId !== this.avatarRequestId || this.track?.id !== track.id) return;
      void getCachedAvatarUrl(track).then((url) => {
        if (requestId === this.avatarRequestId && this.track?.id === track.id) {
          this.avatarEl?.setSrc(url);
        }
      });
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
    this.buttonEl?.style.setProperty(
      "--artist-inner-strength",
      `${reduced ? 60 : Math.min(100, 12 + Math.min(1, glow) * 70)}%`,
    );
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
