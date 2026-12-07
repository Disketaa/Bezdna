import { Component } from "../core/component";
import "./icon-button.css";

const template = document.createElement("template");
template.innerHTML = `
  <button class="icon-button" type="button">
    <span class="icon-button__glow">
      <span class="icon-button__icon"></span>
      <span class="icon-button__icon icon-button__icon--active"></span>
    </span>
  </button>
`;

export class IconButton extends Component {
  static observedAttributes = [
    "icon",
    "icon-active",
    "label",
    "label-active",
    "shortcut",
    "toggled",
    "disabled",
  ];

  private button: HTMLButtonElement | null = null;
  private icon: HTMLSpanElement | null = null;
  private iconActive: HTMLSpanElement | null = null;

  protected override render(): void {
    if (this.button) {
      this.apply();
      return;
    }
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.button = this.querySelector<HTMLButtonElement>(".icon-button");
    this.icon = this.querySelector<HTMLSpanElement>(".icon-button__icon");
    this.iconActive = this.querySelector<HTMLSpanElement>(".icon-button__icon--active");
    this.apply();
  }

  protected attributeChangedCallback(): void {
    this.apply();
  }

  private apply(): void {
    if (this.icon) this.setMask(this.icon, this.getAttribute("icon"));
    if (this.iconActive) {
      this.setMask(this.iconActive, this.getAttribute("icon-active"));
    }
    if (this.button) {
      const label =
        (this.hasAttribute("toggled") ? this.getAttribute("label-active") : null) ??
        this.getAttribute("label") ??
        "";
      this.button.setAttribute("aria-label", label);
      this.button.setAttribute("aria-disabled", String(this.hasAttribute("disabled")));
      this.button.dataset.tooltip = label;
      this.button.dataset.shortcut = this.getAttribute("shortcut") ?? "";
    }
  }

  private setMask(el: HTMLSpanElement, src: string | null): void {
    el.style.maskImage = src ? `url("${src}")` : "none";
    el.style.webkitMaskImage = src ? `url("${src}")` : "none";
  }
}

if (!customElements.get("icon-button")) {
  customElements.define("icon-button", IconButton);
}
