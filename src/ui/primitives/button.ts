import "../../design/tokens.css";
import "./button.css";

export class BezdnaButton extends HTMLElement {
  private readonly control = document.createElement("button");

  constructor() {
    super();
    this.control.type = "button";
  }

  connectedCallback(): void {
    if (this.control.parentNode !== this) this.append(this.control);
  }

  set label(value: string) {
    this.control.setAttribute("aria-label", value);
  }

  set pressed(value: boolean) {
    this.control.setAttribute("aria-pressed", String(value));
  }

  set shortcut(value: string) {
    this.control.setAttribute("aria-keyshortcuts", value);
  }

  set size(value: string) {
    this.setAttribute("size", value);
  }

  set content(nodes: Node[]) {
    this.control.replaceChildren(...nodes);
  }
}

customElements.define("bezdna-button", BezdnaButton);
