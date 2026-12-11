import "../../design/tokens.css";
import { iconMarkup } from "../icons";
import "./icon.css";

export class BezdnaIcon extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["name", "size"];
  }
  connectedCallback(): void {
    this.render();
  }
  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    if (name === "size" && value !== null && value !== "16" && value !== "24") {
      if (previous === null) this.removeAttribute(name);
      else this.setAttribute(name, previous);
      return;
    }
    if (name === "name" && this.isConnected) this.render();
  }
  get name(): string {
    return this.getAttribute("name") ?? "";
  }
  set name(value: string) {
    this.setAttribute("name", value);
  }
  set size(value: 16 | 24) {
    if (value !== 16 && value !== 24) throw new RangeError(`Unsupported icon size: ${value}`);
    this.setAttribute("size", String(value));
  }

  private render(): void {
    this.innerHTML = iconMarkup(this.name);
    this.setAttribute("aria-hidden", "true");
  }
}
if (!customElements.get("bezdna-icon")) customElements.define("bezdna-icon", BezdnaIcon);
