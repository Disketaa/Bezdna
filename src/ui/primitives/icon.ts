import "../../design/tokens.css";
import { iconMarkup } from "../icons";
import "./icon.css";
import { setValidatedAttribute, validateAttribute } from "./validation";

const sizes = ["16", "24", "32"] as const;

export class BezdnaIcon extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["name", "size", "tone"];
  }
  connectedCallback(): void {
    this.render();
  }
  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    if (name === "size") validateAttribute(this, name, previous, value, sizes);
    if (name === "tone") validateAttribute(this, name, previous, value, ["danger"]);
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

  set animateChanges(value: boolean) {
    this.toggleAttribute("data-animate-changes", value);
  }

  set tone(value: "danger" | "") {
    if (value) setValidatedAttribute(this, "tone", value, ["danger"]);
    else this.removeAttribute("tone");
  }

  private render(): void {
    this.innerHTML = iconMarkup(this.name);
    this.setAttribute("aria-hidden", "true");
  }
}
if (!customElements.get("bezdna-icon")) customElements.define("bezdna-icon", BezdnaIcon);
