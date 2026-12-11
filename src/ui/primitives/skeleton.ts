import "../../design/tokens.css";
import "./skeleton.css";

export class BezdnaSkeleton extends HTMLElement {
  connectedCallback(): void {
    this.setAttribute("aria-hidden", "true");
  }
}

customElements.define("bezdna-skeleton", BezdnaSkeleton);
