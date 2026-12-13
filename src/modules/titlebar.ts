import { APP_VERSION } from "../core/version";
import { BezdnaButton } from "../ui/primitives/button";
import "../ui/primitives/divider";
import { BezdnaIcon } from "../ui/primitives/icon";
import { BezdnaText } from "../ui/primitives/text";
import "./titlebar.css";

const windowButtons = [
  ["minimize", "Minimize", "dash"],
  ["maximize", "Maximize", "maximise"],
  ["close", "Close", "cross"],
] as const;

export type TitlebarAction = "identity" | (typeof windowButtons)[number][0];
type TitlebarLabels = Partial<Record<Exclude<TitlebarAction, "identity"> | "restore", string>>;

export class BezdnaTitlebar extends HTMLElement {
  private readonly development = document.createElement("div");
  private readonly buttons = new Map<TitlebarAction, BezdnaButton>();
  private maximizeIcon: BezdnaIcon | undefined;
  private labels: TitlebarLabels = {};
  private isMaximized = false;

  set windowLabels(value: TitlebarLabels) {
    this.labels = value;
    this.syncWindowControls();
  }

  set maximized(value: boolean) {
    this.isMaximized = value;
    this.syncWindowControls();
  }

  set developmentControls(value: HTMLElement[]) {
    this.development.replaceChildren(...value);
    if (value.length) this.development.append(document.createElement("bezdna-divider"));
  }

  connectedCallback(): void {
    if (this.firstElementChild) return;
    const bar = document.createElement("header");
    bar.className = "bezdna-titlebar";

    const identity = this.makeButton("identity", "icon-text");
    identity.rounded = true;
    const logo = document.createElement("img");
    logo.src = "/favicon.png";
    logo.alt = "";
    const brand = new BezdnaText();
    brand.variant = "interface-title";
    brand.value = "Bezdna";
    const version = new BezdnaText();
    version.variant = "version";
    version.value = APP_VERSION;
    const label = document.createElement("span");
    label.className = "bezdna-titlebar__label";
    label.append(brand, version);
    identity.content = [logo, label];

    const dragRegion = document.createElement("div");
    dragRegion.className = "bezdna-titlebar__drag";
    dragRegion.setAttribute("data-tauri-drag-region", "");
    dragRegion.addEventListener("dblclick", () => this.emitAction("maximize"));

    this.development.className = "bezdna-titlebar__group bezdna-titlebar__development";
    this.development.hidden = true;
    const windows = document.createElement("div");
    windows.className = "bezdna-titlebar__group";
    for (const [action, , icon] of windowButtons) {
      const button = this.makeButton(action, action === "close" ? "close" : "navigation");
      button.rounded = true;
      const glyph = new BezdnaIcon();
      glyph.name = icon;
      glyph.size = 16;
      button.content = [glyph];
      windows.append(button);
      if (action === "maximize") this.maximizeIcon = glyph;
    }
    bar.append(identity, dragRegion, this.development, windows);
    this.append(bar);
    this.syncWindowControls();
  }

  private makeButton(action: TitlebarAction, variant: string): BezdnaButton {
    const button = new BezdnaButton();
    button.setAttribute("variant", variant);
    button.size = "compact";
    button.addEventListener("click", () => this.emitAction(action));
    this.buttons.set(action, button);
    return button;
  }

  private syncWindowControls(): void {
    for (const [action, fallback] of windowButtons) {
      const label =
        action === "maximize" && this.isMaximized
          ? (this.labels.restore ?? "Restore")
          : (this.labels[action] ?? fallback);
      const button = this.buttons.get(action);
      if (button) button.label = label;
    }
    if (this.maximizeIcon) this.maximizeIcon.name = this.isMaximized ? "minimise" : "maximise";
  }

  private emitAction(action: TitlebarAction): void {
    this.dispatchEvent(new CustomEvent("titlebar-action", { detail: { action }, bubbles: true }));
  }
}

customElements.define("bezdna-titlebar", BezdnaTitlebar);
