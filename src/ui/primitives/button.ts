import "../../design/tokens.css";
import "./button.css";
import { TooltipController, type BezdnaTooltip } from "./tooltip";
import { setValidatedAttribute, validateAttribute } from "./validation";

const sizes = ["compact"] as const;
const variants = ["icon", "icon-text", "close"] as const;

export class BezdnaButton extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["size", "variant"];
  }

  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    validateAttribute(this, name, previous, value, name === "size" ? sizes : variants);
  }

  private readonly control = document.createElement("button");
  private tooltip: TooltipController | null = null;

  constructor() {
    super();
    this.control.type = "button";
  }

  connectedCallback(): void {
    if (this.control.parentNode !== this) this.append(this.control);
    this.tooltip = new TooltipController(
      this.control,
      () => this.ownerDocument.createElement("bezdna-tooltip") as BezdnaTooltip,
    );
  }

  disconnectedCallback(): void {
    this.tooltip?.disconnect();
    this.tooltip = null;
  }

  set label(value: string) {
    this.control.setAttribute("aria-label", value);
    this.tooltip?.update();
  }

  set pressed(value: boolean) {
    this.control.setAttribute("aria-pressed", String(value));
  }

  set shortcut(value: string) {
    this.control.setAttribute("aria-keyshortcuts", value);
    this.tooltip?.update();
  }

  set size(value: string) {
    setValidatedAttribute(this, "size", value, sizes);
  }

  set variant(value: string) {
    setValidatedAttribute(this, "variant", value, variants);
  }

  set content(nodes: Node[]) {
    this.control.replaceChildren(...nodes);
  }
}

customElements.define("bezdna-button", BezdnaButton);
