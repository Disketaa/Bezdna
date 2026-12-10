import heartUrl from "../assets/icons/heart.svg?url";
import heartFilledUrl from "../assets/icons/heart_filled.svg?url";
import brokenHeartUrl from "../assets/icons/broken_heart.svg?url";
import brokenHeartFilledUrl from "../assets/icons/broken_heart_filled.svg?url";
import { Component } from "../core/component";
import { animatePress } from "../core/press";
import { t } from "../core/i18n";
import { renderTrackTitle } from "../core/track-format";
import { attachMarquee } from "../core/marquee";
import "./author-avatar";
import type { AuthorAvatar } from "./author-avatar";
import "./icon-button";
import "../styles/glint.css";
import "./now-playing.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="now-playing">
    <div class="now-playing__cover reveal-outline"></div>
    <div class="now-playing__meta">
      <span class="now-playing__marquee"><span class="now-playing__title"></span></span>
      <div class="now-playing__artist-row">
        <span class="now-playing__marquee"><span class="now-playing__artist glint-text"></span></span>
        <author-avatar class="now-playing__avatar" hidden></author-avatar>
      </div>
    </div>
    <icon-button class="now-playing__like" ghost shortcut="F | Alt F" label="${t("like")}" label-active="${t("removeLike")}"></icon-button>
  </div>
`;

export class NowPlaying extends Component {
  static observedAttributes = [
    "track-title",
    "artist",
    "cover",
    "cover-loading",
    "avatar",
    "dive-active",
  ];

  private coverEl: HTMLDivElement | null = null;
  private titleEl: HTMLSpanElement | null = null;
  private avatarEl: AuthorAvatar | null = null;
  private artistEl: HTMLSpanElement | null = null;
  private likeEl: HTMLElement | null = null;
  private altHeld = false;
  private marquees: ReturnType<typeof attachMarquee>[] = [];

  private onKeyDown = (event: KeyboardEvent): void => {
    if (document.documentElement.hasAttribute("data-layout-inspector-active")) {
      this.setAltMode(false);
      return;
    }
    if (event.key === "Alt") event.preventDefault();
    this.setAltMode(event.altKey || event.key === "Alt");
  };

  private onKeyUp = (event: KeyboardEvent): void => {
    if (event.key === "Alt") event.preventDefault();
    this.setAltMode(event.key === "Alt" ? false : event.altKey);
  };

  private onWindowBlur = (): void => {
    this.setAltMode(false);
  };

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.coverEl = this.querySelector<HTMLDivElement>(".now-playing__cover");
    this.titleEl = this.querySelector<HTMLSpanElement>(".now-playing__title");
    this.avatarEl = this.querySelector<AuthorAvatar>(".now-playing__avatar");
    this.artistEl = this.querySelector<HTMLSpanElement>(".now-playing__artist");
    for (const content of [this.titleEl, this.artistEl]) {
      if (content?.parentElement) this.marquees.push(attachMarquee(content.parentElement, content));
    }
    this.likeEl = this.querySelector<HTMLElement>(".now-playing__like");
    this.syncLikeButton();
    window.addEventListener("keydown", this.onKeyDown, true);
    window.addEventListener("keyup", this.onKeyUp, true);
    window.addEventListener("blur", this.onWindowBlur);
    this.likeEl?.addEventListener("click", (event) => {
      if (this.altHeld || (event instanceof MouseEvent && event.altKey)) {
        this.toggleDislike();
        return;
      }
      if (this.hasAttribute("disliked")) {
        this.setDisliked(false);
        this.dispatchEvent(
          new CustomEvent("dislike-toggle", {
            detail: { disliked: false },
            bubbles: true,
            composed: true,
          }),
        );
        return;
      }
      const active = this.likeEl?.toggleAttribute("toggled") ?? false;
      this.toggleAttribute("liked", active);
      if (active) this.setDisliked(false);
      this.dispatchEvent(
        new CustomEvent("like-toggle", {
          detail: { liked: active },
          bubbles: true,
          composed: true,
        }),
      );
    });
    this.querySelector(".now-playing")?.addEventListener("click", (event) => {
      if (this.hasAttribute("dive-active") || !this.hasAttribute("has-track")) return;
      if (event.target instanceof Element && event.target.closest(".now-playing__like")) return;
      this.dispatchEvent(new CustomEvent("open-dive", { bubbles: true, composed: true }));
    });
    this.apply();
  }

  protected attributeChangedCallback(): void {
    this.apply();
  }

  disconnectedCallback(): void {
    window.removeEventListener("keydown", this.onKeyDown, true);
    window.removeEventListener("keyup", this.onKeyUp, true);
    window.removeEventListener("blur", this.onWindowBlur);
    this.marquees.forEach((marquee) => marquee.stop());
    this.marquees = [];
  }

  setLiked(liked: boolean): void {
    this.toggleAttribute("liked", liked);
    this.likeEl?.toggleAttribute("toggled", liked);
    if (liked) this.setDisliked(false);
  }

  setDisliked(disliked: boolean): void {
    this.toggleAttribute("disliked", disliked);
    if (disliked) {
      this.removeAttribute("liked");
      this.likeEl?.toggleAttribute("toggled", false);
    }
    this.syncLikeButton();
  }

  toggleDislike(): void {
    const disliked = !this.hasAttribute("disliked");
    this.setDisliked(disliked);
    this.dispatchEvent(
      new CustomEvent("dislike-toggle", { detail: { disliked }, bubbles: true, composed: true }),
    );
  }

  private setAltMode(active: boolean): void {
    if (this.altHeld === active) return;
    this.altHeld = active;
    this.syncLikeButton();
    if (active && this.hasAttribute("has-track")) animatePress(this.likeEl);
  }

  private syncLikeButton(): void {
    this.toggleAttribute("dislike-mode", this.altHeld);
    if (!this.likeEl) return;
    const disliked = this.hasAttribute("disliked");
    if (this.altHeld) {
      const label = t(disliked ? "removeDislike" : "dislike");
      this.likeEl.setAttribute("icon", disliked ? brokenHeartFilledUrl : brokenHeartUrl);
      this.likeEl.setAttribute("icon-active", brokenHeartFilledUrl);
      this.likeEl.setAttribute("shortcut", "Alt F");
      this.likeEl.setAttribute("label", label);
      this.likeEl.setAttribute("label-active", label);
    } else if (disliked) {
      const label = t("removeDislike");
      this.likeEl.setAttribute("icon", brokenHeartFilledUrl);
      this.likeEl.setAttribute("icon-active", brokenHeartFilledUrl);
      this.likeEl.setAttribute("shortcut", "F");
      this.likeEl.setAttribute("label", label);
      this.likeEl.setAttribute("label-active", label);
    } else {
      this.likeEl.setAttribute("icon", heartUrl);
      this.likeEl.setAttribute("icon-active", heartFilledUrl);
      this.likeEl.setAttribute("shortcut", "F | Alt F");
      this.likeEl.setAttribute("label", t("like"));
      this.likeEl.setAttribute("label-active", t("removeLike"));
    }
  }

  private apply(): void {
    const artist = this.getAttribute("artist") ?? "";
    renderTrackTitle(this.titleEl, this.getAttribute("track-title") ?? "", artist);
    if (this.artistEl) {
      this.artistEl.textContent = artist;
      this.artistEl.dataset.text = artist;
    }
    this.marquees.forEach((marquee) => marquee.update());
    const src = this.getAttribute("cover");
    const hasTrack = Boolean(src || this.getAttribute("track-title") || artist);
    this.toggleAttribute("has-track", hasTrack);
    const root = this.querySelector<HTMLElement>(".now-playing");
    if (root) {
      if (hasTrack && !this.hasAttribute("dive-active")) {
        root.dataset.tooltip = t("openDive");
      } else {
        root.removeAttribute("data-tooltip");
      }
    }
    if (this.coverEl) {
      const loading = this.hasAttribute("cover-loading") && !src;
      this.coverEl.hidden = !hasTrack;
      this.coverEl.classList.toggle("cover-loading", loading);
      this.coverEl.style.backgroundImage = src ? `url("${src}")` : "";
    }
    if (this.likeEl) this.likeEl.hidden = !hasTrack;
    this.avatarEl?.setSrc(this.getAttribute("avatar"));
  }
}

if (!customElements.get("now-playing")) {
  customElements.define("now-playing", NowPlaying);
}
