import "../styles/glint.css";
import { t } from "./i18n";

export function renderAuthorList(
  container: HTMLElement,
  rawAuthor: string,
  extra = "",
): void {
  container.replaceChildren();
  const appendSeparator = (text: string): void => {
    const sep = document.createElement("span");
    sep.className = "author-list__separator";
    sep.textContent = text;
    container.append(sep);
  };
  const authors = rawAuthor
    .trim()
    .split(/\s*,\s*/)
    .filter(Boolean);
  authors.forEach((name, index) => {
    if (index > 0) appendSeparator(", ");
    const button = document.createElement("button");
    button.type = "button";
    button.className = "author-list__item glint-text";
    button.textContent = name;
    button.dataset.text = name;
    button.dataset.tooltip = t("openAuthor");
    button.style.setProperty("--glint-index", String(index));
    button.addEventListener("click", (event) => {
      event.stopPropagation();
      container.dispatchEvent(
        new CustomEvent("author-select", {
          detail: { author: name },
          bubbles: true,
          composed: true,
        }),
      );
    });
    container.append(button);
  });
  if (extra) appendSeparator(`${authors.length ? " \u2022 " : ""}${extra}`);
}
