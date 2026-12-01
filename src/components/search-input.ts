import searchUrl from "../assets/icons/search.svg?url";
import settingsUrl from "../assets/icons/settings.svg?url";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import "./search-input.css";

import { closeIcon } from "./close-icon";

const template = document.createElement("template");
template.innerHTML = `
  <div class="search-input__box reveal-outline" data-tooltip="${t("searchTracks")}" data-shortcut="${t("searchKeys")}">
    <span class="search-input__icon" aria-hidden="true"></span>
    <input class="search-input__field" type="text" placeholder="${t("search")}" aria-label="${t("searchTracks")}" />
    <button class="search-input__clear" type="button" aria-label="${t("clearSearch")}" data-tooltip="${t("clearSearch")}" hidden>
      ${closeIcon}
    </button>
  </div>
`;

export class SearchInput extends Component {
  static observedAttributes = ["open"];
  private boxEl: HTMLDivElement | null = null;
  private iconEl: HTMLSpanElement | null = null;
  private input: HTMLInputElement | null = null;
  private clearBtn: HTMLButtonElement | null = null;
  private timer = 0;
  private requestId = 0;
  private rendered = false;

  protected override render(): void {
    if (this.rendered) return;
    this.rendered = true;
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.boxEl = this.querySelector<HTMLDivElement>(".search-input__box");
    this.iconEl = this.querySelector<HTMLSpanElement>(".search-input__icon");
    this.input = this.querySelector<HTMLInputElement>(".search-input__field");
    this.clearBtn = this.querySelector<HTMLButtonElement>(".search-input__clear");

    if (this.iconEl) {
      const icon = this.hasAttribute("settings") ? settingsUrl : searchUrl;
      this.iconEl.style.maskImage = `url("${icon}")`;
      this.iconEl.style.webkitMaskImage = `url("${icon}")`;
    }
    if (this.input && this.hasAttribute("settings")) {
      this.input.placeholder = t("searchSettings");
      this.input.setAttribute("aria-label", t("searchSettings"));
    }

    this.boxEl?.addEventListener("click", (event) => {
      if (event.target !== this.clearBtn) {
        this.focus();
      }
    });
    this.input?.addEventListener("input", () => this.onInput());
    this.clearBtn?.addEventListener("click", () => {
      this.clear();
      this.focus();
    });
    this.syncActions();
    this.syncTooltip();
  }

  protected attributeChangedCallback(): void {
    this.syncTooltip();
  }

  private syncTooltip(): void {
    if (!this.boxEl) return;
    if (this.hasAttribute("open")) {
      delete this.boxEl.dataset.tooltip;
      delete this.boxEl.dataset.shortcut;
    } else {
      this.boxEl.dataset.tooltip = t(this.hasAttribute("settings") ? "searchSettings" : "searchTracks");
      this.boxEl.dataset.shortcut = t("searchKeys");
    }
  }

  getValue(): string {
    return this.input?.value ?? "";
  }

  setQuery(query: string): void {
    if (!this.input) return;
    window.clearTimeout(this.timer);
    ++this.requestId;
    this.input.value = query;
    this.syncActions();
    this.dispatchEvent(new CustomEvent("search-input-changed", { bubbles: true, composed: true }));
    this.dispatchSearch(query);
    this.input.focus();
  }

  override focus(options?: FocusOptions): void {
    this.input?.focus(options);
  }

  focusAndSelect(): void {
    this.input?.focus();
    this.input?.select();
  }

  override blur(): void {
    this.input?.blur();
  }

  clear(): void {
    if (this.input) {
      this.input.value = "";
    }
    this.syncActions();
    window.clearTimeout(this.timer);
    ++this.requestId;
    this.dispatchSearch("");
  }

  private syncActions(): void {
    const hasValue = (this.input?.value ?? "").length > 0;
    if (this.clearBtn) {
      this.clearBtn.hidden = !hasValue;
    }
  }

  private onInput(): void {
    const query = this.input?.value ?? "";
    this.dispatchEvent(new CustomEvent("search-input-changed", { bubbles: true, composed: true }));
    this.syncActions();
    const requestId = ++this.requestId;
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => {
      if (requestId !== this.requestId) return;
      this.dispatchSearch(query);
    }, 600);
  }

  private dispatchSearch(query: string): void {
    this.dispatchEvent(
      new CustomEvent("search", {
        detail: { query },
        bubbles: true,
        composed: true,
      }),
    );
  }
}

if (!customElements.get("search-input")) {
  customElements.define("search-input", SearchInput);
}
