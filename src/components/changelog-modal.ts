import { updateChangelog } from "../../update/changelog";
import bellUrl from "../assets/icons/bell.svg?url";
import pencilUrl from "../assets/icons/pencil.svg?url";
import tagUrl from "../assets/icons/tag.svg?url";
import trashUrl from "../assets/icons/trash.svg?url";
import xUrl from "../assets/icons/x.svg?url";
import { Component } from "../core/component";
import { getLanguage, t } from "../core/i18n";
import { createModalButton, ModalDialog } from "./modal-dialog";
import "./changelog-modal.css";

export interface ChangelogSection {
  title: string;
  items: string[];
  icon?: string;
  iconRotate?: boolean;
  danger?: boolean;
}

export interface ChangelogContent {
  screenshotUrl?: string;
  screenshotTitle?: string;
  sections?: ChangelogSection[];
}

const HIGHLIGHT_RE = /<hl>([\s\S]*?)<\/hl>/g;

export function renderHighlightedText(target: HTMLElement, text: string): void {
  target.replaceChildren();
  HIGHLIGHT_RE.lastIndex = 0;
  let lastIndex = 0;
  for (const match of text.matchAll(HIGHLIGHT_RE)) {
    const start = match.index ?? 0;
    if (start > lastIndex) {
      target.appendChild(document.createTextNode(text.slice(lastIndex, start)));
    }
    const hl = document.createElement("hl");
    hl.textContent = match[1] ?? "";
    target.appendChild(hl);
    lastIndex = start + match[0].length;
  }
  if (lastIndex < text.length) {
    target.appendChild(document.createTextNode(text.slice(lastIndex)));
  }
}

const titleImages = import.meta.glob<string>("../../update/*.{png,jpg,jpeg,webp}", {
  eager: true,
  import: "default",
});
const DEFAULT_SCREENSHOT_URL = Object.values(titleImages)[0];

function getDefaultSections(): ChangelogSection[] {
  const entry = updateChangelog[getLanguage()];
  return [
    { title: t("changelogAdded"), icon: xUrl, iconRotate: true, items: entry.added ?? [] },
    { title: t("changelogChanged"), icon: pencilUrl, items: entry.changed ?? [] },
    { title: t("changelogFixed"), icon: tagUrl, items: entry.fixed ?? [] },
    { title: t("changelogRemoved"), icon: trashUrl, danger: true, items: entry.removed ?? [] },
  ];
}

export class ChangelogModal extends Component {
  static observedAttributes = ["open"];

  private dialog: ModalDialog | null = null;
  private content: ChangelogContent = {};

  set data(value: ChangelogContent) {
    this.content = value;
    if (this.isConnected) {
      this.renderContent();
    }
  }

  protected override render(): void {
    if (!this.dialog) {
      this.dialog = document.createElement("modal-dialog") as ModalDialog;
      this.dialog.addEventListener("modal-close", () => {
        this.removeAttribute("open");
        this.dispatchEvent(new CustomEvent("modal-close", { bubbles: true }));
      });
      this.appendChild(this.dialog);
      this.renderContent();
    }

    this.syncOpenState();
  }

  protected attributeChangedCallback(name: string): void {
    if (name === "open" && this.isConnected) {
      this.syncOpenState();
    }
  }

  open(): void {
    this.setAttribute("open", "");
  }

  close(): void {
    this.removeAttribute("open");
  }

  private renderContent(): void {
    if (!this.dialog) return;

    const entry = updateChangelog[getLanguage()];
    this.dialog.setAttribute("icon", bellUrl);
    this.dialog.setAttribute("heading", entry.title || t("changelogTitle"));

    const hero = document.createElement("div");
    hero.className = "changelog-modal__hero";

    const screenshotUrl = this.content.screenshotUrl ?? DEFAULT_SCREENSHOT_URL;
    if (screenshotUrl) {
      const img = document.createElement("img");
      img.className = "changelog-modal__hero-img";
      img.src = screenshotUrl;
      img.alt = this.content.screenshotTitle ?? t("changelogTitle");
      if (!img.complete) {
        hero.classList.add("cover-loading");
        const done = (): void => hero.classList.remove("cover-loading");
        img.addEventListener("load", done, { once: true });
        img.addEventListener("error", done, { once: true });
      }
      hero.appendChild(img);
    }

    const sectionsContainer = document.createElement("div");
    sectionsContainer.className = "changelog-modal__sections";

    for (const section of this.content.sections ?? getDefaultSections()) {
      if (!section.items.length) continue;

      const sectionEl = document.createElement("section");
      sectionEl.className = "changelog-modal__section";

      const divider = document.createElement("div");
      divider.className = section.danger
        ? "section-divider section-divider--left section-divider--danger"
        : "section-divider section-divider--left";
      if (section.icon) {
        const iconEl = document.createElement("span");
        iconEl.className = section.iconRotate
          ? "changelog-modal__section-icon mask-icon changelog-modal__section-icon--plus"
          : "changelog-modal__section-icon mask-icon";
        iconEl.setAttribute("aria-hidden", "true");
        const mask = `url("${section.icon}")`;
        iconEl.style.maskImage = mask;
        iconEl.style.webkitMaskImage = mask;
        divider.appendChild(iconEl);
      }
      divider.appendChild(document.createTextNode(section.title));

      const list = document.createElement("ol");
      list.className = "changelog-modal__list";
      for (const itemText of section.items) {
        const li = document.createElement("li");
        li.className = "changelog-modal__item";
        const textEl = document.createElement("span");
        renderHighlightedText(textEl, itemText);
        li.appendChild(textEl);
        list.appendChild(li);
      }

      sectionEl.append(divider, list);
      sectionsContainer.appendChild(sectionEl);
    }

    const closeBtn = createModalButton({
      label: t("close"),
      variant: "primary",
      shortcut: "Esc | Enter | Space",
      onClick: () => this.close(),
    });

    this.dialog.setBody(hero, sectionsContainer);
    this.dialog.setFooter(closeBtn);
  }

  private syncOpenState(): void {
    if (!this.dialog) return;
    if (this.hasAttribute("open")) {
      this.dialog.open();
    } else {
      this.dialog.close();
    }
  }
}

if (!customElements.get("changelog-modal")) {
  customElements.define("changelog-modal", ChangelogModal);
}

export function openChangelogModal(): ChangelogModal {
  let modal = document.querySelector<ChangelogModal>("changelog-modal");
  if (!modal) {
    modal = document.createElement("changelog-modal") as ChangelogModal;
    document.body.appendChild(modal);
  }
  modal.open();
  return modal;
}
