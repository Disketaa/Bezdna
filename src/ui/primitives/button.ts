import "../../design/tokens.css";
import "./button.css";

export class BezdnaButton extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["size", "variant"];
  }

  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    const supported = name === "size" ? ["compact"] : ["icon", "icon-text", "close"];
    if (value !== null && !supported.includes(value)) {
      if (previous === null) this.removeAttribute(name);
      else this.setAttribute(name, previous);
    }
  }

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
    if (value !== "compact") throw new RangeError(`Unsupported button size: ${value}`);
    this.setAttribute("size", value);
  }

  set variant(value: string) {
    if (!["icon", "icon-text", "close"].includes(value))
      throw new RangeError(`Unsupported button variant: ${value}`);
    this.setAttribute("variant", value);
  }

  set content(nodes: Node[]) {
    this.control.replaceChildren(...nodes);
  }
}

customElements.define("bezdna-button", BezdnaButton);
