import { renderAuthorList } from "../core/author-list";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import { getCachedAvatarUrl, getCachedCoverUrl } from "../core/cover";
import type { StreamFailureKind, Track } from "../core/ipc";
import { attachMarquee } from "../core/marquee";
import { renderTrackTitle } from "../core/track-format";
import sendUrl from "../assets/icons/send.svg?url";
import "../styles/author-list.css";
import "./author-avatar";
import type { AuthorAvatar } from "./author-avatar";
import "./track-row.css";

const BADGE_LABELS: Record<StreamFailureKind, string> = {
  unsupported_format: t("unsupported"),
  preview_only: t("previewOnly"),
  drm_protected: t("drm"),
  private_track: t("privateTrack"),
  region_restricted: t("regionBlocked"),
  third_party_playback_disabled: t("playbackDisabled"),
  network_failure: t("unavailable"),
};

const template = document.createElement("template");
template.innerHTML = `
  <div class="track-row__button" role="button" tabindex="0">
    <span class="track-row__cover" aria-hidden="true"></span>
    <span class="track-row__title"></span>
    <span class="track-row__badge" hidden></span>
    <span class="track-row__author">
      <span class="track-row__artist marquee-viewport">
        <span class="track-row__artist-content author-list"></span>
      </span>
      <author-avatar class="track-row__avatar" hidden></author-avatar>
    </span>
  </div>
  <button class="track-row__enqueue" type="button" aria-label="${t("addQueue")}" data-tooltip="${t("addQueue")}">
    <span class="track-row__enqueue-icon" aria-hidden="true"></span>
  </button>
`;

export class TrackRow extends Component {
  static observedAttributes = ["active"];

  track: Track | null = null;

  private buttonEl: HTMLElement | null = null;
  private coverEl: HTMLSpanElement | null = null;
  private titleEl: HTMLSpanElement | null = null;
  private badgeEl: HTMLSpanElement | null = null;
  private artistEl: HTMLSpanElement | null = null;
  private artistContentEl: HTMLSpanElement | null = null;
  private avatarEl: AuthorAvatar | null = null;
  private enqueueEl: HTMLButtonElement | null = null;
  private marquee: ReturnType<typeof attachMarquee> | null = null;
  private rendered = false;
  private coverRequestId = 0;
  private avatarRequestId = 0;
  private loadedCoverKey: string | null = null;
  private loadedAvatarKey: string | null = null;
  private lastArtistKey: string | null = null;

  protected override render(): void {
    if (!this.rendered) {
      this.rendered = true;
      const fragment = template.content.cloneNode(true) as DocumentFragment;
      this.appendChild(fragment);
      this.buttonEl = this.querySelector<HTMLElement>(".track-row__button");
      this.coverEl = this.querySelector<HTMLSpanElement>(".track-row__cover");
      this.titleEl = this.querySelector<HTMLSpanElement>(".track-row__title");
      this.badgeEl = this.querySelector<HTMLSpanElement>(".track-row__badge");
      this.artistEl = this.querySelector<HTMLSpanElement>(".track-row__artist");
      this.artistContentEl = this.querySelector<HTMLSpanElement>(".track-row__artist-content");
      this.avatarEl = this.querySelector<AuthorAvatar>(".track-row__avatar");
      this.enqueueEl = this.querySelector<HTMLButtonElement>(".track-row__enqueue");
      if (this.artistEl && this.artistContentEl) {
        this.marquee = attachMarquee(this.artistEl, this.artistContentEl);
      }
      const enqueueIcon = this.querySelector<HTMLElement>(".track-row__enqueue-icon");
      if (enqueueIcon) enqueueIcon.style.maskImage = `url("${sendUrl}")`;
      this.enqueueEl?.addEventListener("click", () => this.enqueue());
      this.buttonEl?.addEventListener("keydown", (event) => {
        if (event.target === this.buttonEl && (event.key === "Enter" || event.key === " ")) {
          event.preventDefault();
          this.buttonEl?.click();
        }
      });
      this.buttonEl?.addEventListener("click", (event) => {
        if (event.altKey && this.closest("search-view")) {
          event.preventDefault();
          this.enqueue();
          return;
        }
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
    }
    this.apply();
    this.applyCover();
    this.applyAvatar();
  }

  disconnectedCallback(): void {
    this.marquee?.stop();
    this.marquee = null;
  }

  protected attributeChangedCallback(): void {
    this.buttonEl?.classList.toggle("track-row__button--active", this.hasAttribute("active"));
  }

  setTrack(track: Track): void {
    this.track = track;
    this.apply();
    this.applyCover();
    this.applyAvatar();
  }

  private enqueue(): void {
    if (!this.track || this.track.playable === false) return;
    const added = this.dispatchEvent(
      new CustomEvent("track-enqueue", {
        detail: { track: this.track },
        bubbles: true,
        composed: true,
        cancelable: true,
      }),
    );
    if (this.enqueueEl) {
      const message = t(added ? "addedQueue" : "radioUnavailable");
      this.enqueueEl.dataset.tooltip = message;
      this.enqueueEl.setAttribute("aria-label", message);
    }
  }

  private applyCover(): void {
    if (!this.coverEl) return;
    const track = this.track;
    this.coverEl.hidden = !track;
    if (!track?.thumbnail_url) {
      this.loadedCoverKey = null;
      ++this.coverRequestId;
      this.coverEl.classList.remove("cover-loading");
      this.coverEl.style.backgroundImage = "";
      return;
    }

    const key = `${track.id}:${track.thumbnail_url}`;
    if (this.loadedCoverKey === key) return;
    this.loadedCoverKey = key;

    const requestId = ++this.coverRequestId;
    this.coverEl.style.backgroundImage = "";
    this.coverEl.classList.add("cover-loading");
    void getCachedCoverUrl(track).then((url) => {
      if (requestId !== this.coverRequestId || this.track?.id !== track.id || !this.coverEl) {
        return;
      }
      this.coverEl.classList.remove("cover-loading");
      this.coverEl.style.backgroundImage = url ? `url("${url}")` : "";
    });
  }

  private applyAvatar(): void {
    if (!this.avatarEl) return;
    const track = this.track;
    if (!track?.avatar_url && !track?.artist_id) {
      this.loadedAvatarKey = null;
      ++this.avatarRequestId;
      this.avatarEl.setSrc(null);
      return;
    }

    const key = track.avatar_url ? `${track.id}:${track.avatar_url}` : `yandex:${track.artist_id}`;
    if (this.loadedAvatarKey === key) return;
    this.loadedAvatarKey = key;

    const requestId = ++this.avatarRequestId;
    this.avatarEl.setSrc(null);
    void getCachedAvatarUrl(track).then((url) => {
      if (requestId !== this.avatarRequestId || this.track?.id !== track.id) return;
      this.avatarEl?.setSrc(url);
    });
  }

  private apply(): void {
    const unavailable = this.track?.playable === false;
    if (this.enqueueEl) {
      this.enqueueEl.disabled = unavailable;
      this.enqueueEl.dataset.tooltip = t("addQueue");
      this.enqueueEl.setAttribute("aria-label", t("addQueue"));
    }
    if (this.titleEl) {
      if (this.track) {
        renderTrackTitle(this.titleEl, this.track.title, this.track.artist);
        if (this.track.release_year) {
          const year = document.createElement("span");
          year.className = "track-row__year";
          year.textContent = ` \u2022 ${this.track.release_year}`;
          this.titleEl.appendChild(year);
        }
      } else {
        this.titleEl.textContent = "";
      }
    }
    const artist = this.track?.artist ?? "";
    if (this.artistContentEl && this.lastArtistKey !== artist) {
      this.lastArtistKey = artist;
      renderAuthorList(this.artistContentEl, artist);
      this.marquee?.update();
    }
    if (this.badgeEl) {
      if (unavailable) {
        const kind = this.track?.unavailable_kind;
        this.badgeEl.textContent = kind ? BADGE_LABELS[kind] : t("unavailable");
        this.badgeEl.hidden = false;
      } else {
        this.badgeEl.textContent = "";
        this.badgeEl.hidden = true;
      }
    }
    if (this.buttonEl) {
      this.buttonEl.classList.toggle("track-row__button--active", this.hasAttribute("active"));
      this.buttonEl.classList.toggle("track-row__button--unavailable", unavailable);
      this.buttonEl.tabIndex = unavailable ? -1 : 0;
      this.buttonEl.setAttribute("aria-disabled", unavailable ? "true" : "false");
      if (unavailable && this.track?.unavailable_reason) {
        this.dataset.tooltip = this.track.unavailable_reason;
      } else {
        delete this.dataset.tooltip;
      }
    }
  }
}

if (!customElements.get("track-row")) {
  customElements.define("track-row", TrackRow);
}
