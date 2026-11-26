import { Component } from "../core/component";
import "./album-metadata.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="album-metadata">
    <div class="album-metadata__row">
      <span class="album-metadata__title"></span>
      <span class="album-metadata__info"></span>
    </div>
  </div>
`;

export class AlbumMetadata extends Component {
  static observedAttributes = ["title", "author", "year", "tracks"];

  private titleEl: HTMLSpanElement | null = null;
  private infoEl: HTMLSpanElement | null = null;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.titleEl = this.querySelector<HTMLSpanElement>(".album-metadata__title");
    this.infoEl = this.querySelector<HTMLSpanElement>(".album-metadata__info");
    this.applyText();
  }

  protected attributeChangedCallback(): void {
    this.applyText();
  }

  private applyText(): void {
    if (this.titleEl) this.titleEl.textContent = this.getAttribute("title") ?? "";
    if (this.infoEl) this.infoEl.textContent = this.composeInfo();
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