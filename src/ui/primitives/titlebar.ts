import { APP_VERSION } from "../../core/version";
import "./icon";
import "./titlebar.css";

const controls = [
  ["gallery", "Gallery", "components"],
  ["editor", "Guide Editor", "search"],
  ["compact-log", "Copy compact log", "file"],
  ["full-log", "Copy full log", "log"],
  ["minimize", "Minimize", "dash"],
  ["maximize", "Maximize", "maximise"],
  ["close", "Close", "cross"],
] as const;

export class BezdnaTitlebar extends HTMLElement {
  connectedCallback(): void {
    if (this.firstElementChild) return;
    const bar = document.createElement("header");
    bar.className = "bezdna-titlebar";
    bar.setAttribute("data-tauri-drag-region", "");
    const identity = document.createElement("button");
    identity.type = "button";
    identity.className = "bezdna-titlebar__identity";
    identity.addEventListener("click", () =>
      this.dispatchEvent(
        new CustomEvent("titlebar-action", {
          detail: { action: "identity" },
          bubbles: true,
          composed: true,
        }),
      ),
    );
    const logo = document.createElement("img");
    logo.src = "/favicon.png";
    logo.alt = "";
    const identityLabel = document.createElement("span");
    identityLabel.textContent = `Bezdna ${APP_VERSION}`;
    identity.append(logo, identityLabel);
    const group = document.createElement("div");
    group.className = "bezdna-titlebar__controls";
    for (const [action, label, icon] of controls) {
      if (action === "minimize") {
        const separator = document.createElement("span");
        separator.className = "bezdna-titlebar__separator";
        separator.setAttribute("aria-hidden", "true");
        group.append(separator);
      }
      const button = document.createElement("button");
      button.type = "button";
      button.dataset.action = action;
      if (action === "editor") {
        button.setAttribute("aria-pressed", "false");
        button.setAttribute("aria-keyshortcuts", "F1");
      }
      button.className = "bezdna-titlebar__button";
      button.setAttribute("aria-label", label);
      const glyph = document.createElement("bezdna-icon");
      glyph.setAttribute("name", icon);
      button.append(glyph);
      button.addEventListener("click", () =>
        this.dispatchEvent(
          new CustomEvent("titlebar-action", { detail: { action }, bubbles: true, composed: true }),
        ),
      );
      group.append(button);
    }
    bar.append(identity, group);
    this.append(bar);
  }
}
if (!customElements.get("bezdna-titlebar"))
  customElements.define("bezdna-titlebar", BezdnaTitlebar);
