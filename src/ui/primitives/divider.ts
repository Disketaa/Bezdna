import "../../design/tokens.css";
import "./divider.css";

export class BezdnaDivider extends HTMLElement {
  connectedCallback(): void {
    this.setAttribute("aria-hidden", "true");
  }
}

customElements.define("bezdna-divider", BezdnaDivider);
