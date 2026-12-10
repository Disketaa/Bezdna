import { Component } from "../core/component";
import { t } from "../core/i18n";
import { scrollDirectionFromKey, stepScroll, syncScrollFade } from "../core/scroll-fade";
import { closeIcon } from "./close-icon";
import "../styles/scroll-fade.css";
import "../styles/surface-button.css";
import "./modal-dialog.css";

export interface ModalButtonOptions {
  label: string;
  variant?: "primary" | "secondary";
  shortcut?: string;
  onClick?: () => void;
}

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

let modalUid = 0;

const template = document.createElement("template");
template.innerHTML = `
  <div class="modal-dialog__backdrop" part="backdrop"></div>
  <section class="modal-dialog__panel" role="dialog" aria-modal="true" tabindex="-1">
    <span class="modal-dialog__reveal reveal-outline" aria-hidden="true"></span>
    <header class="modal-dialog__header">
      <div class="modal-dialog__heading">
        <span class="modal-dialog__icon mask-icon" aria-hidden="true"></span>
        <span class="modal-dialog__subtitle"></span>
        <div class="modal-dialog__titles">
          <h2 class="modal-dialog__title"></h2>
          <div class="modal-dialog__meta">
            <span class="modal-dialog__badge"></span>
            <span class="modal-dialog__badge-meta"></span>
          </div>
        </div>
      </div>
      <button class="modal-dialog__close" type="button">
        ${closeIcon}
      </button>
    </header>
        <div class="modal-dialog__body scroll-container scroll-container--inset"></div>
    <footer class="modal-dialog__footer"></footer>
  </section>
`;

export function createModalButton(options: ModalButtonOptions): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className =
    options.variant === "primary"
      ? "modal-dialog__btn surface-button modal-dialog__btn--primary reveal-outline"
      : "modal-dialog__btn surface-button reveal-outline";
  button.textContent = options.label;
  if (options.shortcut) {
    button.dataset.shortcut = options.shortcut;
  }
  if (options.onClick) {
    button.addEventListener("click", options.onClick);
  }
  return button;
}

export function createModalCloseButton(
  dialog: ModalDialog,
  options: Omit<ModalButtonOptions, "label" | "onClick"> = {},
): HTMLButtonElement {
  return createModalButton({
    label: t("close"),
    shortcut: "Esc",
    ...options,
    onClick: () => dialog.close(),
  });
}

export class ModalDialog extends Component {
  static observedAttributes = [
    "open",
    "heading",
    "subtitle",
    "badge",
    "badge-meta",
    "icon",
    "loading",
  ];

  private iconEl: HTMLSpanElement | null = null;
  private titleEl: HTMLHeadingElement | null = null;
  private subtitleEl: HTMLSpanElement | null = null;
  private metaEl: HTMLDivElement | null = null;
  private badgeEl: HTMLSpanElement | null = null;
  private badgeMetaEl: HTMLSpanElement | null = null;
  private closeBtn: HTMLButtonElement | null = null;
  private panelEl: HTMLElement | null = null;
  private bodyContainer: HTMLDivElement | null = null;
  private footerContainer: HTMLElement | null = null;
  private previousFocus: HTMLElement | null = null;
  private readonly titleId = `modal-title-${++modalUid}`;

  private readonly onKeyDown = (event: KeyboardEvent): void => {
    if (!this.hasAttribute("open") || document.documentElement.hasAttribute("data-layout-inspector-active")) return;
    if (
      event.key === "MediaPlayPause" ||
      event.key === "MediaTrackNext" ||
      event.key === "MediaTrackPrevious"
    ) {
      return;
    }

    event.stopPropagation();

    if (event.key === "Escape") {
      event.preventDefault();
      this.close();
      return;
    }
    if (event.key === "Tab") {
      this.trapFocus(event);
      return;
    }

    const target = event.target instanceof HTMLElement ? event.target : null;
    const isEditable =
      target !== null &&
      (target.isContentEditable ||
        target instanceof HTMLInputElement ||
        target instanceof HTMLTextAreaElement ||
        target instanceof HTMLSelectElement);
    if (isEditable || event.metaKey || event.ctrlKey || event.altKey) return;

    if (event.key === "Enter" || event.code === "Space") {
      event.preventDefault();
      const primary = this.panelEl?.querySelector<HTMLButtonElement>(".modal-dialog__btn--primary");
      if (target instanceof HTMLButtonElement && this.panelEl?.contains(target)) {
        target.click();
      } else if (target instanceof HTMLAnchorElement && this.panelEl?.contains(target)) {
        target.click();
      } else if (primary) {
        if (!primary.disabled) primary.click();
      } else {
        this.close();
      }
      return;
    }

    const direction = scrollDirectionFromKey(event);
    if (stepScroll(this.bodyContainer, direction)) {
      event.preventDefault();
    }
  };

  private readonly onFocusIn = (event: FocusEvent): void => {
    if (!this.hasAttribute("open") || !this.panelEl || document.documentElement.hasAttribute("data-layout-inspector-active")) return;
    if (event.target instanceof Node && !this.panelEl.contains(event.target)) {
      this.panelEl.focus();
    }
  };

  get bodyEl(): HTMLDivElement | null {
    return this.bodyContainer;
  }

  get footerEl(): HTMLElement | null {
    return this.footerContainer;
  }

  protected override render(): void {
    if (!this.querySelector(".modal-dialog__panel")) {
      const initialChildren = Array.from(this.childNodes);
      this.appendChild(template.content.cloneNode(true));

      this.panelEl = this.querySelector<HTMLElement>(".modal-dialog__panel");
      this.iconEl = this.querySelector<HTMLSpanElement>(".modal-dialog__icon");
      this.titleEl = this.querySelector<HTMLHeadingElement>(".modal-dialog__title");
      this.subtitleEl = this.querySelector<HTMLSpanElement>(".modal-dialog__subtitle");
      this.metaEl = this.querySelector<HTMLDivElement>(".modal-dialog__meta");
      this.badgeEl = this.querySelector<HTMLSpanElement>(".modal-dialog__badge");
      this.badgeMetaEl = this.querySelector<HTMLSpanElement>(".modal-dialog__badge-meta");
      this.closeBtn = this.querySelector<HTMLButtonElement>(".modal-dialog__close");
      this.bodyContainer = this.querySelector<HTMLDivElement>(".modal-dialog__body");
      this.footerContainer = this.querySelector<HTMLElement>(".modal-dialog__footer");

      if (this.titleEl && this.panelEl) {
        this.titleEl.id = this.titleId;
        this.panelEl.setAttribute("aria-labelledby", this.titleId);
      }

      if (initialChildren.length && this.bodyContainer) {
        this.bodyContainer.append(...initialChildren);
      }

      this.querySelector(".modal-dialog__backdrop")?.addEventListener("click", () => {
        this.close();
      });

      this.closeBtn?.addEventListener("click", () => {
        this.close();
      });

      this.bodyContainer?.addEventListener(
        "scroll",
        () => {
          if (this.bodyContainer) syncScrollFade(this.bodyContainer);
        },
        { passive: true },
      );
    }

    this.syncHeader();
    this.syncLoadingState();
    this.syncOpenState();
  }

  protected attributeChangedCallback(name: string): void {
    if (!this.isConnected) return;
    if (
      name === "heading" ||
      name === "subtitle" ||
      name === "badge" ||
      name === "badge-meta" ||
      name === "icon"
    ) {
      this.syncHeader();
    } else if (name === "loading") {
      this.syncLoadingState();
    } else if (name === "open") {
      this.syncOpenState();
    }
  }

  disconnectedCallback(): void {
    window.removeEventListener("keydown", this.onKeyDown, true);
    window.removeEventListener("focusin", this.onFocusIn);
  }

  open(): void {
    if (this.hasAttribute("open")) return;
    void this.offsetWidth;
    this.setAttribute("open", "");
  }

  setLoading(loading: boolean): void {
    this.toggleAttribute("loading", loading);
  }

  private syncLoadingState(): void {
    this.panelEl?.classList.toggle("cover-loading", this.hasAttribute("loading"));
  }

  close(): void {
    if (!this.hasAttribute("open")) return;
    this.removeAttribute("open");
    this.dispatchEvent(new CustomEvent("modal-close", { bubbles: true }));
  }

  setBody(...nodes: (Node | string)[]): void {
    this.bodyContainer?.replaceChildren(...nodes);
  }

  setFooter(...buttons: HTMLElement[]): void {
    this.footerContainer?.replaceChildren(...buttons);
  }

  private syncHeader(): void {
    if (this.iconEl) {
      const icon = this.getAttribute("icon");
      this.iconEl.hidden = !icon;
      const mask = icon ? `url("${icon}")` : "none";
      this.iconEl.style.maskImage = mask;
      this.iconEl.style.webkitMaskImage = mask;
    }
    if (this.titleEl) {
      this.titleEl.textContent = this.getAttribute("heading") ?? "";
    }
    if (this.subtitleEl) {
      const subtitle = this.getAttribute("subtitle") ?? "";
      this.subtitleEl.textContent = subtitle;
      this.subtitleEl.hidden = !subtitle;
    }
    if (this.badgeEl) {
      const badge = this.getAttribute("badge") ?? "";
      this.badgeEl.textContent = badge;
      this.badgeEl.hidden = !badge;
    }
    if (this.badgeMetaEl) {
      const badgeMeta = this.getAttribute("badge-meta") ?? "";
      this.badgeMetaEl.textContent = badgeMeta;
      this.badgeMetaEl.hidden = !badgeMeta;
    }
    if (this.metaEl) {
      this.metaEl.hidden = !this.getAttribute("badge") && !this.getAttribute("badge-meta");
    }
    if (this.closeBtn) {
      const label = t("close");
      this.closeBtn.setAttribute("aria-label", label);
      this.closeBtn.dataset.tooltip = label;
      this.closeBtn.dataset.shortcut = "Esc";
    }
  }

  private getFocusableElements(): HTMLElement[] {
    if (!this.panelEl) return [];
    return Array.from(this.panelEl.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
      (el) => !el.hidden && el.offsetParent !== null,
    );
  }

  private trapFocus(event: KeyboardEvent): void {
    const focusables = this.getFocusableElements();
    if (!focusables.length) {
      event.preventDefault();
      this.panelEl?.focus();
      return;
    }

    const first = focusables[0]!;
    const last = focusables[focusables.length - 1]!;
    const active = document.activeElement;

    if (event.shiftKey) {
      if (active === first || active === this.panelEl || !this.panelEl?.contains(active)) {
        event.preventDefault();
        last.focus();
      }
      return;
    }

    if (active === last || !this.panelEl?.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  }

  private syncOpenState(): void {
    const isOpen = this.hasAttribute("open");
    if (isOpen) {
      this.previousFocus =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      window.addEventListener("keydown", this.onKeyDown, true);
      window.addEventListener("focusin", this.onFocusIn);
      requestAnimationFrame(() => {
        this.panelEl?.focus();
        if (this.bodyContainer) syncScrollFade(this.bodyContainer);
      });
    } else {
      window.removeEventListener("keydown", this.onKeyDown, true);
      window.removeEventListener("focusin", this.onFocusIn);
      if (this.previousFocus?.isConnected) {
        this.previousFocus.focus();
      }
      this.previousFocus = null;
    }
  }
}

if (!customElements.get("modal-dialog")) {
  customElements.define("modal-dialog", ModalDialog);
}
