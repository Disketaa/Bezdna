import heartUrl from "../assets/heart.svg?url";
import heartFilledUrl from "../assets/heart_filled.svg?url";
import { Component } from "../core/component";
import "./icon-button";
import "./now-playing.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="now-playing">
    <div class="now-playing__cover"></div>
    <div class="now-playing__meta">
      <span class="now-playing__title"></span>
      <div class="now-playing__artist-row">
        <span class="now-playing__artist"></span>
        <span class="now-playing__avatar" aria-hidden="true" hidden></span>
      </div>
    </div>
    <icon-button class="now-playing__like" ghost label="Like"></icon-button>
  </div>
`;

export class NowPlaying extends Component {
  static observedAttributes = ["title", "artist", "cover", "avatar"];

  private coverEl: HTMLDivElement | null = null;
  private titleEl: HTMLSpanElement | null = null;
  private avatarEl: HTMLSpanElement | null = null;
  private artistEl: HTMLSpanElement | null = null;
  private likeEl: HTMLElement | null = null;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.coverEl = this.querySelector<HTMLDivElement>(".now-playing__cover");
    this.titleEl = this.querySelector<HTMLSpanElement>(".now-playing__title");
    this.avatarEl = this.querySelector<HTMLSpanElement>(".now-playing__avatar");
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
    if (this.titleEl) this.titleEl.textContent = this.getAttribute("title") ?? "";
    if (this.artistEl) this.artistEl.textContent = this.getAttribute("artist") ?? "";
    if (this.coverEl) {
      const src = this.getAttribute("cover");
      this.coverEl.hidden = !src;
      this.coverEl.style.backgroundImage = src ? `url("${src}")` : "";
    }
    if (this.avatarEl) {
      const avatar = this.getAttribute("avatar");
      this.avatarEl.hidden = !avatar;
      this.avatarEl.style.backgroundImage = avatar ? `url("${avatar}")` : "";
    }
  }
}

if (!customElements.get("now-playing")) {
  customElements.define("now-playing", NowPlaying);
}