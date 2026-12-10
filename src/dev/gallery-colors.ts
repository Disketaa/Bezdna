import colorsText from "../design/colors.css?raw";
import { devT } from "./translations";
import "./gallery-colors.css";

type PaletteColor = { token: string; hex: string; family: string; step: number };
type Alpha = { token: string; value: number };
type Rgba = [number, number, number, number];

const palette: PaletteColor[] = [
  ...colorsText.matchAll(/--palette-([a-z]+)-(\d+):\s*(#[0-9a-f]{3,8});/gi),
].map(([, family, step, hex]) => ({
  token: `--palette-${family!}-${step!}`,
  hex: hex!,
  family: family!,
  step: Number(step),
}));

const alphas: Alpha[] = [...colorsText.matchAll(/--alpha-(\d+):\s*(\d+)%;/g)].map(
  ([, step, value]) => ({ token: `--alpha-${step!}`, value: Number(value) }),
);

const families = [...new Set(palette.map((color) => color.family))];
const originalColors = new Set([
  "#0e0f18",
  "#202232",
  "#282a3b",
  "#3c3e52",
  "#a6a6bc",
  "#f4f1fc",
  "#cebafa",
  "#f28b82",
  "#b8dcaa",
  "#f1c891",
  "#91d6df",
  "#b83a45",
  "#8f2632",
]);

const contrastPairs: Array<[string, string]> = [
  ["--color-text-primary", "--color-canvas"],
  ["--color-text-secondary", "--color-canvas"],
  ["--color-text-muted", "--color-canvas"],
  ["--color-text-primary", "--color-surface"],
  ["--color-text-muted", "--color-surface"],
  ["--color-on-accent", "--color-accent"],
  ["--color-on-danger", "--color-danger"],
  ["--color-text-inverse", "--color-success"],
  ["--color-text-inverse", "--color-warning"],
  ["--color-text-inverse", "--color-info"],
];

function element<K extends keyof HTMLElementTagNameMap>(
  doc: Document,
  tag: K,
  className?: string,
): HTMLElementTagNameMap[K] {
  const node = doc.createElement(tag);
  if (className) node.className = className;
  return node;
}

function parseColor(value: string): Rgba | null {
  const rgb = /rgba?\(([^)]+)\)/i.exec(value);
  if (rgb) {
    const parts = rgb[1]!
      .split(/[\s,/]+/)
      .filter(Boolean)
      .map(Number);
    return [parts[0] ?? 0, parts[1] ?? 0, parts[2] ?? 0, parts[3] ?? 1];
  }
  const srgb = /color\(srgb\s+([^)]+)\)/i.exec(value);
  if (srgb) {
    const parts = srgb[1]!
      .split(/[\s/]+/)
      .filter(Boolean)
      .map(Number);
    return [(parts[0] ?? 0) * 255, (parts[1] ?? 0) * 255, (parts[2] ?? 0) * 255, parts[3] ?? 1];
  }
  return null;
}

function composite(foreground: Rgba, background: Rgba): Rgba {
  const alpha = foreground[3] + background[3] * (1 - foreground[3]);
  if (alpha === 0) return [0, 0, 0, 0];
  const channel = (index: number): number =>
    (foreground[index]! * foreground[3] +
      background[index]! * background[3] * (1 - foreground[3])) /
    alpha;
  return [channel(0), channel(1), channel(2), alpha];
}

function luminance([red, green, blue]: Rgba): number {
  const linear = (channel: number): number => {
    const value = channel / 255;
    return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue);
}

function contrastRatio(first: Rgba, second: Rgba): number {
  const light = Math.max(luminance(first), luminance(second));
  const dark = Math.min(luminance(first), luminance(second));
  return (light + 0.05) / (dark + 0.05);
}

function resolveColor(host: HTMLElement, token: string, property: "color" | "background-color") {
  const doc = host.ownerDocument;
  const probe = element(doc, "span");
  probe.style.position = "absolute";
  probe.style.visibility = "hidden";
  probe.style.setProperty(property, `var(${token})`);
  host.append(probe);
  const value = doc.defaultView?.getComputedStyle(probe).getPropertyValue(property) ?? "";
  probe.remove();
  return parseColor(value);
}

export function renderColorGallery(host: HTMLElement): void {
  const doc = host.ownerDocument;
  host.replaceChildren();

  const toolbar = element(doc, "div", "color-toolbar");
  const hint = element(doc, "p", "color-hint");
  hint.textContent = devT("galleryCopyHint");
  const status = element(doc, "p", "color-status");
  status.setAttribute("aria-live", "polite");
  toolbar.append(hint, status);
  host.append(toolbar);

  const copy = async (hex: string): Promise<void> => {
    try {
      await navigator.clipboard.writeText(hex);
      status.textContent = `${devT("galleryCopied")}: ${hex}`;
    } catch {
      status.textContent = devT("galleryCopyFailed");
    }
  };

  for (const family of families) {
    const section = element(doc, "section", "color-section");
    const heading = element(doc, "h3", "color-section__title");
    heading.textContent = family;
    section.append(heading);

    const swatches = element(doc, "div", "color-swatches");
    for (const color of palette.filter((item) => item.family === family)) {
      const swatch = element(doc, "button", "color-swatch");
      swatch.type = "button";
      swatch.setAttribute("aria-label", `${color.token} ${color.hex}`);
      swatch.addEventListener("click", () => void copy(color.hex));

      const chip = element(doc, "span", "color-swatch__chip");
      chip.style.background = `var(${color.token})`;
      const token = element(doc, "code", "color-swatch__token");
      token.textContent = color.token;
      const hex = element(doc, "span", "color-swatch__hex");
      hex.textContent = color.hex;
      swatch.append(chip, token, hex);
      if (!originalColors.has(color.hex)) {
        const draft = element(doc, "span", "color-swatch__draft");
        draft.textContent = devT("galleryDraft");
        swatch.append(draft);
      }
      swatches.append(swatch);
    }
    section.append(swatches);

    const matrix = element(doc, "details", "color-matrix");
    const summary = element(doc, "summary", "color-matrix__summary");
    summary.textContent = `${devT("galleryOpacity")} · ${family}`;
    matrix.append(summary);

    const preview = element(doc, "div", "color-matrix__preview");
    const grid = element(doc, "div", "color-matrix__grid");
    grid.style.gridTemplateColumns = `minmax(12rem, auto) repeat(${alphas.length}, minmax(0, 1fr))`;
    const corner = element(doc, "span", "color-matrix__label");
    corner.textContent = devT("galleryAlpha");
    grid.append(corner);
    for (const alpha of alphas) {
      const label = element(doc, "span", "color-matrix__alpha");
      label.textContent = `${alpha.value}%`;
      grid.append(label);
    }
    for (const color of palette.filter((item) => item.family === family)) {
      const label = element(doc, "code", "color-matrix__label");
      label.textContent = color.token;
      grid.append(label);
      for (const alpha of alphas) {
        const cell = element(doc, "span", "color-matrix__cell");
        cell.style.background = `color-mix(in srgb, var(${color.token}) var(${alpha.token}), transparent)`;
        cell.setAttribute("aria-label", `${color.token} ${alpha.value}%`);
        grid.append(cell);
      }
    }
    preview.append(grid);
    matrix.append(preview);
    section.append(matrix);
    host.append(section);
  }

  const backgroundSection = element(doc, "section", "color-section");
  const backgroundTitle = element(doc, "h3", "color-section__title");
  backgroundTitle.textContent = devT("galleryPreviewBackground");
  const backgroundSelect = element(doc, "select", "color-toolbar__select");
  backgroundSelect.setAttribute("aria-label", devT("galleryPreviewBackground"));
  const backgrounds: Array<[string, string]> = [
    ["--color-canvas", devT("galleryBackgroundCanvas")],
    ["--color-surface", devT("galleryBackgroundSurface")],
    ["--color-surface-raised", devT("galleryBackgroundRaised")],
    ["--palette-neutral-900", devT("galleryBackgroundLight")],
  ];
  for (const [token, label] of backgrounds) {
    const option = element(doc, "option");
    option.value = token;
    option.textContent = label;
    backgroundSelect.append(option);
  }
  const backgroundTargets = host.querySelectorAll<HTMLElement>(".color-matrix__preview");
  const applyBackground = (): void => {
    for (const target of backgroundTargets)
      target.style.background = `var(${backgroundSelect.value})`;
  };
  backgroundSelect.addEventListener("change", applyBackground);
  backgroundSection.append(backgroundTitle, backgroundSelect);
  host.append(backgroundSection);
  applyBackground();

  const contrastSection = element(doc, "section", "color-section");
  const contrastTitle = element(doc, "h3", "color-section__title");
  contrastTitle.textContent = `${devT("gallerySemantic")} · ${devT("galleryContrast")}`;
  const contrastList = element(doc, "div", "color-contrast");
  for (const [foreground, background] of contrastPairs) {
    const foregroundColor = resolveColor(host, foreground, "color");
    const backgroundColor = resolveColor(host, background, "background-color");
    const sample = element(doc, "div", "color-contrast__sample");
    sample.style.color = `var(${foreground})`;
    sample.style.background = `var(${background})`;
    sample.textContent = "Bezdna";
    const names = element(doc, "code", "color-contrast__names");
    names.textContent = `${foreground} / ${background}`;
    const ratio = element(doc, "span", "color-contrast__ratio");
    let value = 0;
    if (foregroundColor && backgroundColor) {
      const resolvedForeground =
        foregroundColor[3] < 1 ? composite(foregroundColor, backgroundColor) : foregroundColor;
      value = contrastRatio(resolvedForeground, backgroundColor);
    }
    ratio.textContent = `${value.toFixed(2)}:1`;
    const grade = element(doc, "span", "color-contrast__grade");
    const passed = value >= 4.5;
    grade.dataset.passed = String(passed);
    grade.textContent = devT(passed ? "galleryContrastPass" : "galleryContrastFail");
    contrastList.append(sample, names, ratio, grade);
  }
  contrastSection.append(contrastTitle, contrastList);
  host.append(contrastSection);

  const stateSection = element(doc, "section", "color-section");
  const stateTitle = element(doc, "h3", "color-section__title");
  stateTitle.textContent = devT("galleryInteraction");
  const states = element(doc, "div", "color-states");
  const stateLabels: Array<[string, string]> = [
    ["normal", devT("galleryStateNormal")],
    ["hover", devT("galleryStateHover")],
    ["pressed", devT("galleryStatePressed")],
    ["selected", devT("galleryStateSelected")],
    ["disabled", devT("galleryStateDisabled")],
    ["focus", devT("galleryStateFocus")],
  ];
  for (const [state, label] of stateLabels) {
    const item = element(doc, "div", `color-state color-state--${state}`);
    item.textContent = label;
    states.append(item);
  }
  stateSection.append(stateTitle, states);
  host.append(stateSection);
}
