import "../styles/tooltip.css";

const tooltip = document.createElement("div");
tooltip.className = "tooltip";
tooltip.id = "app-tooltip";
tooltip.setAttribute("role", "tooltip");
document.body.append(tooltip);

let active: HTMLElement | null = null;
let pointerX: number | null = null;
let timer = 0;
let content = "";
const observer = new MutationObserver(() => {
  if (active) update();
});

function hide(): void {
  window.clearTimeout(timer);
  observer.disconnect();
  if (active) {
    const ids = (active.getAttribute("aria-describedby") ?? "")
      .split(/\s+/)
      .filter((id) => id && id !== tooltip.id);
    if (ids.length) active.setAttribute("aria-describedby", ids.join(" "));
    else active.removeAttribute("aria-describedby");
  }
  active = null;
  pointerX = null;
  content = "";
  tooltip.classList.remove("tooltip--visible");
}

function update(): void {
  if (!active?.isConnected) return hide();
  const text = active.dataset.tooltip ?? "";
  const shortcut = active.dataset.shortcut;
  if (!text && !shortcut) return hide();
  const suffix = shortcut ? `(${shortcut})` : "";
  const label =
    suffix && text.trimEnd().toLocaleLowerCase().endsWith(suffix.toLocaleLowerCase())
      ? text.trimEnd().slice(0, -suffix.length).trimEnd()
      : text;
  const nextContent = `${label}\0${shortcut ?? ""}`;
  if (
    content &&
    content !== nextContent &&
    !active.classList.contains("range") &&
    tooltip.classList.contains("tooltip--visible") &&
    !window.matchMedia("(prefers-reduced-motion: reduce)").matches
  ) {
    tooltip.animate(
      [
        { opacity: 0, transform: "translate(-50%, 4px)" },
        { opacity: 1, transform: "translate(-50%, 0)" },
      ],
      { duration: 150, easing: "ease-out" },
    );
  }
  if (content !== nextContent) {
    content = nextContent;
    tooltip.replaceChildren(...(label ? [document.createTextNode(label)] : []));
    if (shortcut) {
      for (const name of shortcut
        .split("|")
        .map((part) => part.trim())
        .filter(Boolean)) {
        const key = document.createElement("kbd");
        key.textContent = name;
        tooltip.append(key);
      }
    }
  }
  const anchor = active.classList.contains("range")
    ? (active.querySelector<HTMLElement>(".range__track") ?? active)
    : active.dataset.tooltipAnchor
      ? (active.querySelector<HTMLElement>(active.dataset.tooltipAnchor) ?? active)
      : active;
  const rect = anchor.getBoundingClientRect();
  const box = tooltip.getBoundingClientRect();
  const x = Math.max(
    box.width / 2 + 8,
    Math.min(
      (active.dataset.tooltipAnchor ? null : pointerX) ?? rect.left + rect.width / 2,
      window.innerWidth - box.width / 2 - 8,
    ),
  );
  const top = rect.top - box.height - 8;
  tooltip.style.left = `${x}px`;
  tooltip.style.top = `${top >= 8 ? top : rect.bottom + 8}px`;
}

function show(target: HTMLElement, immediate = false): void {
  if (
    document.documentElement.hasAttribute("data-no-tooltips") ||
    document.documentElement.hasAttribute("data-layout-inspector-active")
  )
    return;
  if (active !== target) hide();
  active = target;
  observer.observe(target, {
    attributes: true,
    attributeFilter: ["data-tooltip", "data-shortcut"],
  });
  const reveal = (): void => {
    if (active !== target) return;
    update();
    const ids = (target.getAttribute("aria-describedby") ?? "").split(/\s+/).filter(Boolean);
    if (!ids.includes(tooltip.id))
      target.setAttribute("aria-describedby", [...ids, tooltip.id].join(" "));
    tooltip.classList.add("tooltip--visible");
  };
  if (immediate) reveal();
  else timer = window.setTimeout(reveal, 400);
}

export function showTooltip(target: HTMLElement): void {
  show(target, true);
}

document.addEventListener("pointerover", (event) => {
  if (event.pointerType === "touch" || !(event.target instanceof Element)) return;
  const target = event.target.closest<HTMLElement>("[data-tooltip], [data-shortcut]");
  if (target && target !== active) show(target);
});
document.addEventListener("pointerout", (event) => {
  if (
    active &&
    event.target instanceof Node &&
    active.contains(event.target) &&
    !(event.relatedTarget instanceof Node && active.contains(event.relatedTarget))
  )
    hide();
});
document.addEventListener("focusin", (event) => {
  if (!(event.target instanceof Element)) return;
  const target = event.target.closest<HTMLElement>("[data-tooltip], [data-shortcut]");
  if (target) show(target, true);
});
document.addEventListener("focusout", (event) => {
  if (active && event.target instanceof Node && active.contains(event.target)) hide();
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") hide();
});
document.addEventListener(
  "click",
  () => {
    if (active && !active.closest("icon-button, [data-tooltip-persist]")) hide();
  },
  true,
);
window.addEventListener("scroll", hide, true);
window.addEventListener("resize", hide);
new MutationObserver(() => {
  if (
    document.documentElement.hasAttribute("data-no-tooltips") ||
    document.documentElement.hasAttribute("data-layout-inspector-active")
  )
    hide();
}).observe(document.documentElement, {
  attributes: true,
  attributeFilter: ["data-no-tooltips", "data-layout-inspector-active"],
});

export function attachRangeTooltip(
  target: HTMLElement,
  format: (ratio: number) => string,
  shortcut?: (ratio: number) => string,
): void {
  target.dataset.tooltip = format(0);
  target.addEventListener("pointermove", (event) => {
    if (event.pointerType === "touch") return;
    const rect = target.getBoundingClientRect();
    if (rect.width <= 0) return;
    const ratio = Math.min(Math.max((event.clientX - rect.left) / rect.width, 0), 1);
    const text = format(ratio);
    if (shortcut) target.dataset.shortcut = shortcut(ratio);
    if (active === target) pointerX = event.clientX;
    if (target.dataset.tooltip !== text) target.dataset.tooltip = text;
    else if (active === target) update();
  });
}
