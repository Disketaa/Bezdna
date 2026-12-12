import "../../design/typography.css";
import "./text.css";
import { setValidatedAttribute, validateAttribute } from "./validation";

const variants = [
  "caption",
  "version",
  "track-title",
  "interface-title",
  "display-track",
  "display-artist",
] as const;

export class BezdnaText extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["variant"];
  }

  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    validateAttribute(this, name, previous, value, variants);
  }

  set variant(value: string) {
    setValidatedAttribute(this, "variant", value, variants);
  }

  set value(value: string) {
    this.textContent = value;
  }
}

customElements.define("bezdna-text", BezdnaText);
