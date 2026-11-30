import heartUrl from "../assets/icons/heart.svg?url";
import heartFilledUrl from "../assets/icons/heart_filled.svg?url";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import { renderTrackTitle } from "../core/track-format";
import "./author-avatar";
import type { AuthorAvatar } from "./author-avatar";
import "./icon-button";
import "./now-playing.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="now-playing">
    <div class="now-playing__cover reveal-outline"></div>
    <div class="now-playing__meta">
      <span class="now-playing__title"></span>
      <div class="now-playing__artist-row">
        <span class="now-playing__artist"></span>
        <author-avatar class="now-playing__avatar" hidden></author-avatar>
      </div>
    </div>
    <icon-button class="now-playing__like" ghost shortcut="F" label="${t("like")}" label-active="${t("removeLike")}"></icon-button>
  </div>
`;

export class NowPlaying extends Component {
  static observedAttributes = ["track-title", "artist", "cover", "cover-loading", "avatar"];

  private coverEl: HTMLDivElement | null = null;
  private titleEl: HTMLSpanElement | null = null;
  private avatarEl: AuthorAvatar | null = null;
  private artistEl: HTMLSpanElement | null = null;
  private likeEl: HTMLElement | null = null;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.coverEl = this.querySelector<HTMLDivElement>(".now-playing__cover");
    this.titleEl = this.querySelector<HTMLSpanElement>(".now-playing__title");
    this.avatarEl = this.querySelector<AuthorAvatar>(".now-playing__avatar");
    this.artistEl = this.querySelector<HTMLSpanElement>(".now-playing__artist");
    this.likeEl = this.querySelector<HTMLElement>(".now-playing__like");
    this.likeEl?.setAttribute("icon", heartUrl);
    this.likeEl?.setAttribute("icon-active", heartFilledUrl);
    this.likeEl?.addEventListener("click", () => {
      const active = this.likeEl?.toggleAttribute("toggled") ?? false;
      this.dispatchEvent(
        new CustomEvent("like-toggle", {
          detail: { liked: active },
          bubbles: true,
          composed: true,
        }),
      );
    });
    this.apply();
  }

  protected attributeChangedCallback(): void {
    this.apply();
  }

  setLiked(liked: boolean): void {
    this.likeEl?.toggleAttribute("toggled", liked);
  }

  private apply(): void {
    const artist = this.getAttribute("artist") ?? "";
    renderTrackTitle(this.titleEl, this.getAttribute("track-title") ?? "", artist);
    if (this.artistEl) this.artistEl.textContent = artist;
    if (this.coverEl) {
      const src = this.getAttribute("cover");
      const loading = this.hasAttribute("cover-loading") && !src;
      const hasTrack = Boolean(src || this.getAttribute("track-title") || artist);
      this.coverEl.hidden = !hasTrack;
      this.coverEl.classList.toggle("cover-loading", loading);
      this.coverEl.style.backgroundImage = src ? `url("${src}")` : "";
    }
    this.avatarEl?.setSrc(this.getAttribute("avatar"));
  }
}

if (!customElements.get("now-playing")) {
  customElements.define("now-playing", NowPlaying);
}
