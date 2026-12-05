import { renderAuthorList } from "../core/author-list";
import { Component } from "../core/component";
import { attachMarquee } from "../core/marquee";
import { formatTrackTitle, renderTrackTitle } from "../core/track-format";
import "../styles/author-list.css";
import "./album-metadata.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="album-metadata">
    <div class="album-metadata__row">
      <div class="album-metadata__line marquee-viewport">
        <span class="album-metadata__title-content">
          <span class="album-metadata__glow-text album-metadata__title-glow" aria-hidden="true"></span>
          <span class="album-metadata__title"></span>
        </span>
      </div>
      <span class="album-metadata__info-viewport marquee-viewport"><span class="album-metadata__info author-list"></span></span>
    </div>
  </div>
`;

export class AlbumMetadata extends Component {
  static observedAttributes = ["track-title", "author", "year", "tracks"];

  private titleEl: HTMLSpanElement | null = null;
  private titleGlowEl: HTMLSpanElement | null = null;
  private infoEl: HTMLSpanElement | null = null;
  private marquees: ReturnType<typeof attachMarquee>[] = [];
  private lastTitleKey = "";
  private lastInfoKey = "";

  protected override render(): void {
    if (!this.titleEl) {
      const fragment = template.content.cloneNode(true) as DocumentFragment;
      this.appendChild(fragment);
      this.titleEl = this.querySelector<HTMLSpanElement>(".album-metadata__title");
      this.titleGlowEl = this.querySelector<HTMLSpanElement>(".album-metadata__title-glow");
      this.infoEl = this.querySelector<HTMLSpanElement>(".album-metadata__info");
    }
    if (!this.marquees.length) {
      const titleContent = this.querySelector<HTMLElement>(".album-metadata__title-content");
      for (const content of [titleContent, this.infoEl]) {
        if (content?.parentElement)
          this.marquees.push(attachMarquee(content.parentElement, content));
      }
    }
    this.applyText();
  }

  disconnectedCallback(): void {
    this.marquees.forEach((marquee) => marquee.stop());
    this.marquees = [];
  }

  protected attributeChangedCallback(): void {
    this.applyText();
  }

  private applyText(): void {
    const rawTitle = this.getAttribute("track-title") ?? "";
    const author = this.getAttribute("author") ?? "";
    const titleKey = `${rawTitle}\0${author}`;
    if (titleKey !== this.lastTitleKey) {
      this.lastTitleKey = titleKey;
      renderTrackTitle(this.titleEl, rawTitle, author);
      if (this.titleGlowEl) this.titleGlowEl.textContent = formatTrackTitle(rawTitle, author);
    }
    if (this.infoEl) {
      const year = this.getAttribute("year")?.trim() ?? "";
      const tracks = this.getAttribute("tracks")?.trim() ?? "";
      const infoKey = `${author}\0${year}\0${tracks}`;
      if (infoKey !== this.lastInfoKey) {
        this.lastInfoKey = infoKey;
        const extra = [year, tracks ? `${tracks} tracks` : ""].filter(Boolean).join(" \u2022 ");
        renderAuthorList(this.infoEl, author, extra);
      }
    }
    this.marquees.forEach((marquee) => marquee.update());
  }
}

if (!customElements.get("album-metadata")) {
  customElements.define("album-metadata", AlbumMetadata);
}
