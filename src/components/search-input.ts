import searchUrl from "../assets/search.svg?url";
import { Component } from "../core/component";
import "./search-input.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="search-input__box reveal-outline">
    <span class="search-input__icon" aria-hidden="true"></span>
    <input class="search-input__field" type="text" placeholder="Search" aria-label="Search tracks" />
    <kbd class="search-input__shortcut" title="Press Ctrl+K to open search">Ctrl K</kbd>
    <button class="search-input__clear" type="button" aria-label="Clear search" hidden>
      <svg class="search-input__clear-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <path d="M4 4L12 12M12 4L4 12" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
      </svg>
    </button>
  </div>
`;

export class SearchInput extends Component {
  private boxEl: HTMLDivElement | null = null;
  private iconEl: HTMLSpanElement | null = null;
  private input: HTMLInputElement | null = null;
  private shortcutEl: HTMLElement | null = null;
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
    this.shortcutEl = this.querySelector<HTMLElement>(".search-input__shortcut");
    this.clearBtn = this.querySelector<HTMLButtonElement>(".search-input__clear");

    if (this.iconEl) {
      this.iconEl.style.maskImage = `url("${searchUrl}")`;
      this.iconEl.style.webkitMaskImage = `url("${searchUrl}")`;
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
    if (this.shortcutEl) {
      this.shortcutEl.hidden = hasValue;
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
