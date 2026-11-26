import { Component } from "../core/component";
import "./search-input.css";

const template = document.createElement("template");
template.innerHTML = `
  <input class="search-input__field" type="text" placeholder="Search" />
`;

export class SearchInput extends Component {
  private input: HTMLInputElement | null = null;
  private timer = 0;
  private requestId = 0;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.input = this.querySelector<HTMLInputElement>(".search-input__field");
    this.input?.addEventListener("input", () => this.onInput());
  }

  private onInput(): void {
    const query = this.input?.value ?? "";
    const requestId = ++this.requestId;
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => {
      if (requestId !== this.requestId) return;
      this.dispatchEvent(
        new CustomEvent("search", {
          detail: { query },
          bubbles: true,
          composed: true,
        }),
      );
    }, 250);
  }
}

if (!customElements.get("search-input")) {
  customElements.define("search-input", SearchInput);
}