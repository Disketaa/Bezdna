export class Component extends HTMLElement {
  connectedCallback(): void {
    this.render();
  }

  protected render(): void {}
}
