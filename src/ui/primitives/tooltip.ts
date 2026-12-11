import "../../design/typography.css";
import "./tooltip.css";

const activeTooltips = new WeakMap<Document, () => void>();

export function claimTooltip(doc: Document, hide: () => void): void {
  activeTooltips.get(doc)?.();
  activeTooltips.set(doc, hide);
}

export function releaseTooltip(doc: Document, hide: () => void): void {
  if (activeTooltips.get(doc) === hide) activeTooltips.delete(doc);
}

export class BezdnaTooltip extends HTMLElement {
  private label = "";
  private keys = "";

  connectedCallback(): void {
    this.setAttribute("role", "tooltip");
  }

  set value(value: string) {
    this.label = value;
    this.render();
  }

  set shortcuts(value: string) {
    this.keys = value;
    this.render();
  }

  private render(): void {
    const content = this.ownerDocument.createElement("span");
    const label = this.ownerDocument.createElement("span");
    label.textContent = this.label;
    content.append(label);
    for (const shortcut of this.keys.trim().split(/\s+/).filter(Boolean)) {
      const key = this.ownerDocument.createElement("kbd");
      key.textContent = shortcut
        .split("+")
        .map((part) => (part === "Control" ? "Ctrl" : part))
        .join(" + ");
      content.append(key);
    }
    this.replaceChildren(content);
  }
}

customElements.define("bezdna-tooltip", BezdnaTooltip);
