import "../../design/tokens.css";
import { iconMarkup } from "../icons";
import "./icon.css";
import { setValidatedAttribute, validateAttribute } from "./validation";

const sizes = ["16", "24", "32"] as const;

export class BezdnaIcon extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["name", "size"];
  }
  connectedCallback(): void {
    this.render();
  }
  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    if (name === "size") validateAttribute(this, name, previous, value, sizes);
    if (name === "name" && previous !== value && this.isConnected) this.render();
  }
  get name(): string {
    return this.getAttribute("name") ?? "";
  }
  set name(value: string) {
    this.setAttribute("name", value);
  }
  set size(value: 16 | 24 | 32) {
    setValidatedAttribute(this, "size", String(value), sizes);
  }

  private render(): void {
    this.innerHTML = iconMarkup(this.name);
    this.setAttribute("aria-hidden", "true");
  }
}
if (!customElements.get("bezdna-icon")) customElements.define("bezdna-icon", BezdnaIcon);
