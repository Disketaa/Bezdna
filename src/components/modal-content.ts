import { animateHeightFrom, animateRiseIn } from "../core/page-transition";
import type { ModalDialog } from "./modal-dialog";
import "../styles/glint.css";
import "../styles/modal-content.css";

export interface ModalSectionHeaderOptions {
  title: string;
  icon?: string;
  iconRotate?: boolean;
  danger?: boolean;
  glintIndex?: number;
  htmlFor?: string;
}

/** Returns true when the user prefers reduced motion. */
export function prefersReducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** Creates a modal hero banner with loading placeholder and reveal animation. */
export function createModalHero(src?: string, alt = ""): HTMLElement {
  const hero = document.createElement("div");
  hero.className = "modal-hero";
  if (!src) return hero;

  const img = document.createElement("img");
  img.className = "modal-hero-img";
  img.src = src;
  img.alt = alt;
  if (!img.complete) {
    hero.classList.add("cover-loading");
    const finishLoad = (loaded: boolean): void => {
      const prevHeroHeight = hero.isConnected ? hero.getBoundingClientRect().height : 0;
      hero.classList.remove("cover-loading");
      if (loaded) {
        if (prevHeroHeight > 0) animateHeightFrom(hero, prevHeroHeight, 240);
        animateRiseIn(img, 8, 240);
      }
    };
    img.addEventListener("load", () => finishLoad(true), { once: true });
    img.addEventListener("error", () => finishLoad(false), { once: true });
  }
  hero.appendChild(img);
  return hero;
}

/** Creates a consistent left-aligned modal section header with optional icon and glint. */
export function createModalSectionHeader(options: ModalSectionHeaderOptions): HTMLElement {
  const divider = options.htmlFor ? document.createElement("label") : document.createElement("div");
  if (divider instanceof HTMLLabelElement && options.htmlFor) {
    divider.htmlFor = options.htmlFor;
  }
  divider.className = options.danger
    ? "section-divider section-divider--left section-divider--danger"
    : "section-divider section-divider--left";

  if (options.icon) {
    const iconEl = document.createElement("span");
    iconEl.className = options.iconRotate
      ? "modal-section-icon mask-icon modal-section-icon--rotated"
      : "modal-section-icon mask-icon";
    iconEl.setAttribute("aria-hidden", "true");
    const mask = `url("${options.icon}")`;
    iconEl.style.maskImage = mask;
    iconEl.style.webkitMaskImage = mask;
    divider.appendChild(iconEl);
  }

  const titleEl = document.createElement("span");
  titleEl.className = "glint-text";
  titleEl.textContent = options.title;
  titleEl.dataset.text = options.title;
  if (options.glintIndex !== undefined) {
    titleEl.style.setProperty("--glint-index", String(options.glintIndex));
  }
  divider.appendChild(titleEl);
  return divider;
}

/** Animates the modal title, metadata, and sections rising into view. */
export function animateModalReveal(dialog: ModalDialog, sections?: Iterable<Element>): void {
  if (prefersReducedMotion()) return;
  animateRiseIn(dialog.querySelector<HTMLElement>(".modal-dialog__title"), 6, 220);
  animateRiseIn(dialog.querySelector<HTMLElement>(".modal-dialog__meta"), 6, 220, 35);
  if (!sections) return;
  Array.from(sections).forEach((section, index) => {
    animateRiseIn(section as HTMLElement, 8, 240, index * 35);
  });
}
