import { BezdnaTitlebar } from "../modules/titlebar";
import { bindWindowTitlebar } from "../modules/window-titlebar";
import { Component } from "./component";
import "./tokens.css";

export class WindowTitlebar extends Component {
  private readonly titlebar = new BezdnaTitlebar();
  private windowCleanup: (() => void) | null = null;
  private inspectorCleanup: (() => void) | null = null;
  private inspectorGeneration = 0;

  protected override render(): void {
    this.classList.add("window-titlebar");
    if (!this.titlebar.parentNode) {
      this.append(this.titlebar);
    }

    const generation = ++this.inspectorGeneration;
    void import("./layout-inspector").then(({ initLayoutInspector }) => {
      if (generation !== this.inspectorGeneration || !this.isConnected || this.inspectorCleanup)
        return;
      this.inspectorCleanup = initLayoutInspector();
    });
    this.windowCleanup ??= bindWindowTitlebar(this.titlebar);
  }

  disconnectedCallback(): void {
    this.inspectorGeneration += 1;
    this.inspectorCleanup?.();
    this.inspectorCleanup = null;
    this.windowCleanup?.();
    this.windowCleanup = null;
  }
}

customElements.define("window-titlebar", WindowTitlebar);
