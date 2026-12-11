import "../../design/typography.css";
import "./text.css";

export class BezdnaText extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["variant"];
  }

  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    if (value !== null && value !== "caption") {
      if (previous === null) this.removeAttribute(name);
      else this.setAttribute(name, previous);
    }
  }

  set variant(value: string) {
    if (value !== "caption") throw new RangeError(`Unsupported text variant: ${value}`);
    this.setAttribute("variant", value);
  }

  set value(value: string) {
    this.textContent = value;
  }
}

customElements.define("bezdna-text", BezdnaText);
