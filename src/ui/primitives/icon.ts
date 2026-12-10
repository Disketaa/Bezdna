import "../../design/tokens.css";
import { iconMarkup } from "../icons";
import "./icon.css";

export class BezdnaIcon extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["name"];
  }
  connectedCallback(): void {
    this.render();
  }
  attributeChangedCallback(): void {
    if (this.isConnected) this.render();
  }
  get name(): string {
    return this.getAttribute("name") ?? "";
  }
  set name(value: string) {
    this.setAttribute("name", value);
  }
  set size(value: 16 | 24) {
    this.setAttribute("size", value === 16 ? "16" : "24");
  }

  private render(): void {
    this.innerHTML = iconMarkup(this.name);
    this.setAttribute("aria-hidden", "true");
  }
}
if (!customElements.get("bezdna-icon")) customElements.define("bezdna-icon", BezdnaIcon);
