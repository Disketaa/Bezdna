import "../primitives/button";
import "../primitives/icon";
import "./context-menu.css";
import { t } from "../../core/i18n";
import { formatShortcut } from "../primitives/shortcut-format";
import type { BezdnaButton } from "../primitives/button";
import type { BezdnaIcon } from "../primitives/icon";

export type ContextMenuItem =
  | {
      id: string;
      label: string;
      icon?: string;
      shortcut?: string;
      disabled?: boolean;
      destructive?: boolean;
      checked?: boolean;
    }
  | { separator: true };

export class BezdnaContextMenu extends HTMLElement {
  private entries: ContextMenuItem[] = [];
  set items(value: ContextMenuItem[]) {
    this.entries = value;
    this.render();
  }
  connectedCallback(): void {
    this.setAttribute("role", "menu");
    this.tabIndex = -1;
    this.classList.add("translucent-blur");
    if (!this.entries.length && this.dataset.state) {
      const state = this.dataset.state;
      this.entries = [
        {
          id: "like",
          label: t("like"),
          icon: "heart",
          disabled: state === "disabled",
          destructive: state === "destructive",
        },
      ];
    }
    this.render();
  }
  private render(): void {
    const focused = Array.from(this.querySelectorAll("button")).indexOf(
      this.ownerDocument.activeElement as HTMLButtonElement,
    );
    const nodes = this.entries.map((entry) => {
      if ("separator" in entry) {
        const separator = this.ownerDocument.createElement("hr");
        separator.setAttribute("role", "separator");
        return separator;
      }
      const row = this.ownerDocument.createElement("div");
      row.className = "context-menu-row";
      const button = this.ownerDocument.createElement("bezdna-button") as BezdnaButton;
      button.variant = "icon-text";
      button.rounded = true;
      button.disabled = Boolean(entry.disabled);
      button.danger = Boolean(entry.destructive);
      if (this.dataset.state && ["hover", "pressed", "focus"].includes(this.dataset.state))
        button.dataset.preview = this.dataset.state;
      const icon = this.ownerDocument.createElement("bezdna-icon") as BezdnaIcon;
      icon.name = entry.icon ?? "";
      icon.size = 16;
      const iconSlot = this.ownerDocument.createElement("span");
      iconSlot.className = "context-menu-icon";
      iconSlot.append(icon);
      const label = this.ownerDocument.createElement("span");
      label.textContent = entry.label;
      const contents: Node[] = [iconSlot, label];
      for (const value of entry.shortcut?.trim().split(/\s+/).filter(Boolean) ?? []) {
        const shortcut = this.ownerDocument.createElement("kbd");
        shortcut.textContent = formatShortcut(value);
        contents.push(shortcut);
      }
      button.content = contents;
      button.addEventListener("click", () => {
        button.animatePress();
        this.dispatchEvent(new CustomEvent("menu-select", { bubbles: true, detail: entry.id }));
      });
      row.append(button);
      return row;
    });
    this.replaceChildren(...nodes);
    const entries = this.entries.filter((entry) => !("separator" in entry));
    const buttons = Array.from(this.querySelectorAll("button"));
    for (const [index, button] of buttons.entries()) {
      const entry = entries[index];
      if (entry && "checked" in entry && entry.checked !== undefined) {
        button.setAttribute("role", "menuitemcheckbox");
        button.setAttribute("aria-checked", String(entry.checked));
      } else button.setAttribute("role", "menuitem");
    }
    if (focused >= 0) buttons[focused]?.focus();
  }
}
if (!customElements.get("bezdna-context-menu"))
  customElements.define("bezdna-context-menu", BezdnaContextMenu);
