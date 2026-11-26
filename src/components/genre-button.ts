import { Component } from "../core/component";
import "./genre-button.css";

const template = document.createElement("template");
template.innerHTML = `
  <button class="genre" type="button">
    <span class="genre__icon"><span class="genre__glyph"></span></span>
    <span class="genre__text"></span>
  </button>
`;

export class GenreButton extends Component {
  static observedAttributes = ["genre", "icon"];

  private glyphEl: HTMLSpanElement | null = null;
  private textEl: HTMLSpanElement | null = null;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.glyphEl = this.querySelector<HTMLSpanElement>(".genre__glyph");
    this.textEl = this.querySelector<HTMLSpanElement>(".genre__text");
    this.addEventListener("click", () => {
      const active = this.toggleAttribute("toggled");
      this.dispatchEvent(
        new CustomEvent("genre-toggle", {
          detail: { active },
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

  private apply(): void {
    if (this.textEl) this.textEl.textContent = this.getAttribute("genre") ?? "";
    if (this.glyphEl) {
      const src = this.getAttribute("icon");
      this.glyphEl.style.maskImage = src ? `url("${src}")` : "none";
      this.glyphEl.style.webkitMaskImage = src ? `url("${src}")` : "none";
    }
  }
}

if (!customElements.get("genre-button")) {
  customElements.define("genre-button", GenreButton);
}