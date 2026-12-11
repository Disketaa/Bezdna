export class ModalState extends EventTarget {
  private panel: HTMLElement | null = null;
  private previousFocus: HTMLElement | null = null;
  private active = false;
  private readonly pending: Array<{ kind: string; detail: unknown }> = [];

  get isOpen(): boolean {
    return this.active;
  }

  request(kind: string, detail?: unknown): void {
    this.pending.push({ kind, detail });
    this.dispatchEvent(new CustomEvent("modal-requested", { detail: { kind, detail } }));
  }

  takeRequest(): { kind: string; detail: unknown } | undefined {
    return this.pending.shift();
  }

  open(panel: HTMLElement): void {
    if (this.active) this.close();
    this.active = true;
    this.panel = panel;
    this.previousFocus =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    window.addEventListener("keydown", this.onKeyDown, true);
    window.addEventListener("focusin", this.onFocusIn);
    panel.focus();
  }

  close(): void {
    if (!this.active) return;
    this.active = false;
    window.removeEventListener("keydown", this.onKeyDown, true);
    window.removeEventListener("focusin", this.onFocusIn);
    if (this.previousFocus?.isConnected) this.previousFocus.focus();
    this.previousFocus = null;
    this.panel = null;
    this.dispatchEvent(new Event("modal-close"));
  }

  private readonly onFocusIn = (event: FocusEvent): void => {
    if (this.panel && event.target instanceof Node && !this.panel.contains(event.target)) {
      this.panel.focus();
    }
  };

  private readonly onKeyDown = (event: KeyboardEvent): void => {
    if (!this.panel) return;
    if (
      import.meta.env.DEV &&
      document.documentElement.hasAttribute("data-layout-inspector-active")
    )
      return;
    if (event.key.startsWith("Media")) return;
    event.stopPropagation();
    if (event.key === "Escape") {
      event.preventDefault();
      this.close();
    } else if (event.key === "Tab") {
      const focusable = Array.from(
        this.panel.querySelectorAll<HTMLElement>(
          'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((element) => !element.hidden && element.offsetParent !== null);
      const first = focusable[0];
      const last = focusable.at(-1);
      if (!first || !last) {
        event.preventDefault();
        this.panel.focus();
      } else if (
        event.shiftKey &&
        (document.activeElement === first || !this.panel.contains(document.activeElement))
      ) {
        event.preventDefault();
        last.focus();
      } else if (
        !event.shiftKey &&
        (document.activeElement === last || !this.panel.contains(document.activeElement))
      ) {
        event.preventDefault();
        first.focus();
      }
    } else if (
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      (event.key === "Enter" || event.code === "Space")
    ) {
      const target = event.target;
      if (
        target instanceof HTMLElement &&
        (target.isContentEditable || target.matches("input, textarea, select"))
      )
        return;
      event.preventDefault();
      if (
        target instanceof HTMLElement &&
        target.matches("button, a") &&
        this.panel.contains(target)
      ) {
        target.click();
      } else {
        const primary = this.panel.querySelector<HTMLButtonElement>("[data-modal-primary]");
        if (primary && !primary.disabled) primary.click();
        else if (!primary) this.close();
      }
    }
  };
}

export const modalState = new ModalState();
