import colorsText from "../design/colors.css?raw";
import paletteApprovalsText from "../design/palette-approvals.json?raw";
import { devT } from "./translations";
import "./gallery-colors.css";

type PaletteColor = { token: string; hex: string; family: string; step: number };
type Alpha = { token: string; value: number };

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
const approvedPalette = new Set(
  Object.keys((JSON.parse(paletteApprovalsText) as { approved: Record<string, string> }).approved),
);

function element<K extends keyof HTMLElementTagNameMap>(
  doc: Document,
  tag: K,
  className?: string,
): HTMLElementTagNameMap[K] {
  const node = doc.createElement(tag);
  if (className) node.className = className;
  return node;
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
      if (!approvedPalette.has(color.token)) {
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
    ["--palette-neutral-50", devT("galleryBackgroundCanvas")],
    ["--palette-neutral-300", devT("galleryBackgroundSurface")],
    ["--palette-neutral-400", devT("galleryBackgroundRaised")],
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
}
