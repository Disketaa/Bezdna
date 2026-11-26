import { Component } from "../core/component";
import "./author-avatar.css";

export class AuthorAvatar extends Component {
  static observedAttributes = ["src"];

  protected override render(): void {
    this.setAttribute("aria-hidden", "true");
    this.apply();
  }

  protected attributeChangedCallback(): void {
    this.apply();
  }

  setSrc(src: string | null): void {
    if (src) {
      this.setAttribute("src", src);
    } else {
      this.removeAttribute("src");
    }
  }

  private apply(): void {
    const src = this.getAttribute("src");
    this.hidden = !src;
    this.style.backgroundImage = src ? `url("${src}")` : "";
  }
}

if (!customElements.get("author-avatar")) {
  customElements.define("author-avatar", AuthorAvatar);
}
