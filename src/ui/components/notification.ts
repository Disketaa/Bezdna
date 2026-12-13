import "../../design/tokens.css";
import "./notification.css";
import "../primitives/icon";
import "../primitives/text";
import type { BezdnaIcon } from "../primitives/icon";
import type { BezdnaText } from "../primitives/text";
import { setValidatedAttribute, validateAttribute } from "../primitives/validation";
import type { NotificationTone } from "../../core/notifications";

const tones = ["info", "success", "warning", "error"] as const;

export class BezdnaNotification extends HTMLElement {
  static get observedAttributes(): string[] {
    return ["tone", "message", "icon", "visible", "switching"];
  }

  private readonly glyph = document.createElement("bezdna-icon") as BezdnaIcon;
  private readonly appear = document.createElement("span");
  private readonly label = document.createElement("bezdna-text") as BezdnaText;
  private initialized = false;

  connectedCallback(): void {
    if (!this.initialized) {
      this.initialized = true;
      this.glyph.className = "notification-icon";
      this.glyph.size = 16;
      this.appear.className = "notification-appear text-appear";
      this.label.className = "notification-text text-glint";
      this.appear.append(this.label);
      this.append(this.glyph, this.appear);
    }
    this.syncAccessibility();
  }

  attributeChangedCallback(name: string, previous: string | null, value: string | null): void {
    if (name === "tone") {
      validateAttribute(this, name, previous, value, tones);
      this.syncAccessibility();
    } else if (name === "message") {
      this.applyMessage(value ?? "");
    } else if (name === "icon") {
      this.glyph.name = value ?? "";
      this.glyph.hidden = !value;
    } else if (name === "visible") {
      this.toggleAttribute("data-visible", value !== null);
      this.syncAccessibility();
    } else if (name === "switching") {
      this.toggleAttribute("data-switching", value !== null);
    }
  }

  get message(): string {
    return this.getAttribute("message") ?? "";
  }

  set message(value: string) {
    this.setAttribute("message", value);
    this.applyMessage(value);
  }

  get icon(): string {
    return this.getAttribute("icon") ?? "";
  }

  set icon(value: string) {
    this.setAttribute("icon", value);
    this.glyph.name = value;
    this.glyph.hidden = !value;
  }

  get tone(): NotificationTone {
    return (this.getAttribute("tone") as NotificationTone | null) ?? "info";
  }

  set tone(value: NotificationTone) {
    setValidatedAttribute(this, "tone", value, tones);
    this.syncAccessibility();
  }

  get visible(): boolean {
    return this.hasAttribute("visible");
  }

  set visible(value: boolean) {
    this.toggleAttribute("visible", value);
    this.toggleAttribute("data-visible", value);
    this.syncAccessibility();
  }

  get switching(): boolean {
    return this.hasAttribute("switching");
  }

  set switching(value: boolean) {
    this.toggleAttribute("switching", value);
    this.toggleAttribute("data-switching", value);
  }

  private applyMessage(value: string): void {
    if (this.label.textContent === value) return;
    this.label.value = value;
    if (!this.isConnected || !value) return;
    this.appear.classList.remove("text-appear");
    void this.appear.offsetWidth;
    this.appear.classList.add("text-appear");
  }

  private syncAccessibility(): void {
    const isError = this.tone === "error";
    this.setAttribute("role", isError ? "alert" : "status");
    this.setAttribute("aria-live", isError ? "assertive" : "polite");
    this.setAttribute("aria-atomic", "true");
    this.setAttribute("aria-hidden", this.visible ? "false" : "true");
  }
}

if (!customElements.get("bezdna-notification")) {
  customElements.define("bezdna-notification", BezdnaNotification);
}
