import "../../design/typography.css";
import "./text.css";

export class BezdnaText extends HTMLElement {
  set value(value: string) {
    this.textContent = value;
  }
}

customElements.define("bezdna-text", BezdnaText);
