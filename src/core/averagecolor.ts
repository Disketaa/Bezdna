export interface Rgb {
  r: number;
  g: number;
  b: number;
}

export interface CoverPalette {
  average: Rgb;
  dominant: Rgb;
  secondary: Rgb;
  accent: Rgb;
  accentHex: string;
  colors: Rgb[];
  /** Six perimeter edge colors starting at Right (0 deg) every 60 deg clockwise. */
  edges: Rgb[];
}

interface Hsl {
  h: number;
  s: number;
  l: number;
}

interface ColorBucket {
  rSum: number;
  gSum: number;
  bSum: number;
  count: number;
  score: number;
}

const SAMPLE_SIZE = 48;
const QUANTIZE_BITS = 3;
const QUANTIZE_SHIFT = 8 - QUANTIZE_BITS;
const BUCKET_COUNT = 1 << (QUANTIZE_BITS * 3);

// Dark-theme surface references from tokens.css (--color-canvas, --color-acrylic)
const CANVAS_DARK: Rgb = { r: 18, g: 19, b: 31 };
const ACRYLIC_DARK: Rgb = { r: 48, g: 50, b: 70 };
const DEFAULT_INTERACTION: Rgb = { r: 206, g: 186, b: 250 };

function clampByte(value: number): number {
  return Math.max(0, Math.min(255, Math.round(value)));
}

function clampUnit(value: number): number {
  return Math.max(0, Math.min(1, value));
}

function rgbToHex(rgb: Rgb): string {
  const toHex = (n: number): string => clampByte(n).toString(16).padStart(2, "0");
  return `#${toHex(rgb.r)}${toHex(rgb.g)}${toHex(rgb.b)}`;
}

export function rgbToRgba(rgb: Rgb, alpha: number): string {
  const a = Math.max(0, Math.min(1, alpha));
  return `rgba(${clampByte(rgb.r)}, ${clampByte(rgb.g)}, ${clampByte(rgb.b)}, ${Number(a.toFixed(3))})`;
}

export function mixRgb(from: Rgb, to: Rgb, t: number): Rgb {
  const k = clampUnit(t);
  return {
    r: from.r + (to.r - from.r) * k,
    g: from.g + (to.g - from.g) * k,
    b: from.b + (to.b - from.b) * k,
  };
}

function rgbToHsl(rgb: Rgb): Hsl {
  const r = clampUnit(rgb.r / 255);
  const g = clampUnit(rgb.g / 255);
  const b = clampUnit(rgb.b / 255);

  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const l = (max + min) / 2;
  const d = max - min;

  if (d === 0) {
    return { h: 0, s: 0, l };
  }

  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  let h = 0;
  if (max === r) {
    h = (g - b) / d + (g < b ? 6 : 0);
  } else if (max === g) {
    h = (b - r) / d + 2;
  } else {
    h = (r - g) / d + 4;
  }
  h /= 6;

  return { h, s, l };
}

function hueToRgb(p: number, q: number, t: number): number {
  let wrapped = t;
  if (wrapped < 0) wrapped += 1;
  if (wrapped > 1) wrapped -= 1;
  if (wrapped < 1 / 6) return p + (q - p) * 6 * wrapped;
  if (wrapped < 1 / 2) return q;
  if (wrapped < 2 / 3) return p + (q - p) * (2 / 3 - wrapped) * 6;
  return p;
}

function hslToRgb(hsl: Hsl): Rgb {
  const h = ((hsl.h % 1) + 1) % 1;
  const s = clampUnit(hsl.s);
  const l = clampUnit(hsl.l);

  if (s === 0) {
    const v = clampByte(l * 255);
    return { r: v, g: v, b: v };
  }

  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;

  return {
    r: clampByte(hueToRgb(p, q, h + 1 / 3) * 255),
    g: clampByte(hueToRgb(p, q, h) * 255),
    b: clampByte(hueToRgb(p, q, h - 1 / 3) * 255),
  };
}

function relativeLuminance(rgb: Rgb): number {
  const linearize = (channel: number): number => {
    const c = clampUnit(channel / 255);
    return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * linearize(rgb.r) + 0.7152 * linearize(rgb.g) + 0.0722 * linearize(rgb.b);
}

function contrastRatio(a: Rgb, b: Rgb): number {
  const lumA = relativeLuminance(a);
  const lumB = relativeLuminance(b);
  const lighter = Math.max(lumA, lumB);
  const darker = Math.min(lumA, lumB);
  return (lighter + 0.05) / (darker + 0.05);
}

function colorDistance(a: Rgb, b: Rgb): number {
  const dr = a.r - b.r;
  const dg = a.g - b.g;
  const db = a.b - b.b;
  return Math.sqrt(dr * dr + dg * dg + db * db);
}

/** Derives a high-contrast, dark-UI accent color preserving the cover's hue.
Ensures legibility both as foreground on --color-acrylic and as background
behind --color-canvas icons/text. */
function deriveAccentColor(source: Rgb): Rgb {
  const chroma = Math.max(source.r, source.g, source.b) - Math.min(source.r, source.g, source.b);
  const neutral = chroma < 16;
  const hsl = rgbToHsl(neutral ? { r: source.r, g: source.r, b: source.r } : source);
  const isNeutral = hsl.s < 0.08;
  const saturation = isNeutral ? hsl.s * 0.6 : Math.max(0.58, Math.min(0.9, hsl.s * 1.15));

  // Binary-search lightness toward a target luminance (~0.50) with safe contrast
  let low = 0.45;
  let high = 0.92;
  let best = hslToRgb({ h: hsl.h, s: saturation, l: 0.78 });

  for (let i = 0; i < 12; i++) {
    const mid = (low + high) / 2;
    const candidate = hslToRgb({ h: hsl.h, s: saturation, l: mid });
    const lum = relativeLuminance(candidate);
    const canvasContrast = contrastRatio(candidate, CANVAS_DARK);
    const acrylicContrast = contrastRatio(candidate, ACRYLIC_DARK);

    best = candidate;
    if (lum < 0.46 || canvasContrast < 6.5 || acrylicContrast < 4.2) {
      low = mid;
    } else if (lum > 0.66) {
      high = mid;
    } else {
      break;
    }
  }

  return best;
}

function enrichAmbientColor(rgb: Rgb, fallbackDominant: Rgb): Rgb {
  const hsl = rgbToHsl(rgb);
  if (hsl.s <= 0.06) {
    const domHsl = rgbToHsl(fallbackDominant);
    if (domHsl.s > 0.12) {
      // Neutral border on a colorful cover: tint softly toward cover hue instead of flat gray
      return hslToRgb({
        h: domHsl.h,
        s: Math.min(0.65, domHsl.s * 0.75),
        l: Math.max(0.24, Math.min(0.45, hsl.l * 0.7 + 0.12)),
      });
    }
    return rgb;
  }

  return hslToRgb({
    h: hsl.h,
    s: Math.min(0.95, Math.max(hsl.s * 1.4, hsl.s + 0.16)),
    l: Math.max(0.26, Math.min(0.6, hsl.l * 1.05)),
  });
}

function extractEdgeColors(
  data: Uint8ClampedArray,
  width: number,
  height: number,
  fallback: Rgb,
): Rgb[] {
  const sectorCount = 6;
  const rSums = new Float64Array(sectorCount);
  const gSums = new Float64Array(sectorCount);
  const bSums = new Float64Array(sectorCount);
  const weights = new Float64Array(sectorCount);

  const w = Math.max(1, width);
  const h = Math.max(1, height);

  for (let y = 0; y < h; y++) {
    const ny = (y + 0.5) / h;
    const dy = ny - 0.5;
    for (let x = 0; x < w; x++) {
      const nx = (x + 0.5) / w;
      const dx = nx - 0.5;
      const edgeDist = Math.max(Math.abs(dx), Math.abs(dy));
      // Sample the outer 24% border ring of the cover
      if (edgeDist < 0.26) continue;

      const i = (y * w + x) * 4;
      const a = data[i + 3] ?? 0;
      if (a < 16) continue;

      const r = data[i] ?? 0;
      const g = data[i + 1] ?? 0;
      const b = data[i + 2] ?? 0;

      const max = Math.max(r, g, b);
      const min = Math.min(r, g, b);
      const delta = max - min;
      const lightness = (max + min) / 510;
      const saturation = delta === 0 ? 0 : delta / (255 - Math.abs(max + min - 255));
      const rimWeight = (edgeDist - 0.26) / 0.24;
      const midtoneBoost = lightness > 0.08 && lightness < 0.9 ? 1 : 0.35;
      // Strongly favor vivid chromatic edge pixels so opposing neutral pixels don't wash edges gray
      const weight =
        (a / 255) *
        (0.4 + rimWeight * 0.9) *
        midtoneBoost *
        (0.25 + saturation * saturation * 6 + saturation * 2);

      // Angle in [-PI, PI], shifted by +30 deg so sector 0 centers on +X (Right edge)
      const angle = Math.atan2(dy, dx);
      const shifted = angle + Math.PI / 6;
      const wrapped = ((shifted % (Math.PI * 2)) + Math.PI * 2) % (Math.PI * 2);
      const sector = Math.min(sectorCount - 1, Math.floor((wrapped / (Math.PI * 2)) * sectorCount));

      rSums[sector] = (rSums[sector] ?? 0) + r * weight;
      gSums[sector] = (gSums[sector] ?? 0) + g * weight;
      bSums[sector] = (bSums[sector] ?? 0) + b * weight;
      weights[sector] = (weights[sector] ?? 0) + weight;
    }
  }

  const edges: Rgb[] = [];
  for (let s = 0; s < sectorCount; s++) {
    const wt = weights[s] ?? 0;
    const raw: Rgb =
      wt > 0
        ? {
            r: clampByte((rSums[s] ?? 0) / wt),
            g: clampByte((gSums[s] ?? 0) / wt),
            b: clampByte((bSums[s] ?? 0) / wt),
          }
        : { ...fallback };
    edges.push(enrichAmbientColor(raw, fallback));
  }
  return edges;
}

function sampleBucketStats(
  data: Uint8ClampedArray,
): { average: Rgb; dominant: Rgb; ranked: ColorBucket[] } | null {
  // oxlint-disable-next-line unicorn/no-new-array -- intentional sparse bucket allocation of fixed length
  const buckets: Array<ColorBucket | undefined> = new Array(BUCKET_COUNT);
  let totalR = 0;
  let totalG = 0;
  let totalB = 0;
  let totalAlphaWeight = 0;

  for (let i = 0; i + 3 < data.length; i += 4) {
    const a = data[i + 3] ?? 0;
    if (a < 16) continue;

    const r = data[i] ?? 0;
    const g = data[i + 1] ?? 0;
    const b = data[i + 2] ?? 0;
    const alphaWeight = a / 255;

    totalR += r * alphaWeight;
    totalG += g * alphaWeight;
    totalB += b * alphaWeight;
    totalAlphaWeight += alphaWeight;

    const max = Math.max(r, g, b);
    const min = Math.min(r, g, b);
    const delta = max - min;
    const lightness = (max + min) / 510;
    const saturation = delta === 0 ? 0 : delta / (255 - Math.abs(max + min - 255));

    // Down-weight near-black and near-white extremes unless the whole cover is dark/bright
    const midtoneWeight = lightness > 0.08 && lightness < 0.92 ? 1 : 0.22;
    const pixelScore = alphaWeight * midtoneWeight * (1 + saturation * 3.5);

    const idx =
      ((r >> QUANTIZE_SHIFT) << (QUANTIZE_BITS * 2)) |
      ((g >> QUANTIZE_SHIFT) << QUANTIZE_BITS) |
      (b >> QUANTIZE_SHIFT);

    let bucket = buckets[idx];
    if (!bucket) {
      bucket = { rSum: 0, gSum: 0, bSum: 0, count: 0, score: 0 };
      buckets[idx] = bucket;
    }
    bucket.rSum += r;
    bucket.gSum += g;
    bucket.bSum += b;
    bucket.count += 1;
    bucket.score += pixelScore;
  }

  if (totalAlphaWeight === 0) return null;

  const average: Rgb = {
    r: clampByte(totalR / totalAlphaWeight),
    g: clampByte(totalG / totalAlphaWeight),
    b: clampByte(totalB / totalAlphaWeight),
  };

  const ranked = buckets
    .filter((b): b is ColorBucket => b !== undefined && b.count > 0)
    .sort((a, b) => b.score - a.score);

  const primaryBucket = ranked[0];
  const dominant: Rgb = primaryBucket
    ? {
        r: clampByte(primaryBucket.rSum / primaryBucket.count),
        g: clampByte(primaryBucket.gSum / primaryBucket.count),
        b: clampByte(primaryBucket.bSum / primaryBucket.count),
      }
    : average;

  return { average, dominant, ranked };
}

export function extractAccentFromImageData(data: Uint8ClampedArray): string {
  const stats = sampleBucketStats(data);
  if (!stats) return rgbToHex(DEFAULT_INTERACTION);
  const accentSource = selectAccentSource(stats.dominant, stats.average);
  return rgbToHex(deriveAccentColor(accentSource));
}

function selectAccentSource(dominant: Rgb, average: Rgb): Rgb {
  const min = Math.min(dominant.r, dominant.g, dominant.b);
  const max = Math.max(dominant.r, dominant.g, dominant.b);
  if (min >= 224 && max - min < 16) return dominant;
  return rgbToHsl(dominant).s >= 0.12 ? dominant : average;
}

export function extractPaletteFromImageData(
  data: Uint8ClampedArray,
  width?: number,
  height?: number,
): CoverPalette {
  const inferredSide = Math.max(1, Math.round(Math.sqrt(data.length / 4)));
  const imgWidth = width ?? inferredSide;
  const imgHeight = height ?? inferredSide;
  const stats = sampleBucketStats(data);

  if (!stats) {
    const fallback = { ...DEFAULT_INTERACTION };
    return {
      average: fallback,
      dominant: fallback,
      secondary: CANVAS_DARK,
      accent: fallback,
      accentHex: rgbToHex(fallback),
      colors: [fallback],
      edges: Array.from({ length: 6 }, () => ({ ...fallback })),
    };
  }

  const { average, dominant, ranked } = stats;

  const totalVisiblePixels = ranked.reduce((sum, b) => sum + b.count, 0);
  const minClusterCount = Math.max(4, Math.floor(totalVisiblePixels * 0.008));
  const distinctColors: Rgb[] = [dominant];

  for (let i = 1; i < ranked.length && distinctColors.length < 6; i++) {
    const candidateBucket = ranked[i];
    if (!candidateBucket || candidateBucket.count < minClusterCount) continue;
    const candidate: Rgb = {
      r: clampByte(candidateBucket.rSum / candidateBucket.count),
      g: clampByte(candidateBucket.gSum / candidateBucket.count),
      b: clampByte(candidateBucket.bSum / candidateBucket.count),
    };
    const isDistinct = distinctColors.every((existing) => colorDistance(candidate, existing) >= 56);
    if (isDistinct) {
      distinctColors.push(candidate);
    }
  }

  let secondary: Rgb | null = distinctColors[1] ?? null;
  if (!secondary) {
    for (let i = 1; i < ranked.length; i++) {
      const candidateBucket = ranked[i];
      if (!candidateBucket) continue;
      const candidate: Rgb = {
        r: clampByte(candidateBucket.rSum / candidateBucket.count),
        g: clampByte(candidateBucket.gSum / candidateBucket.count),
        b: clampByte(candidateBucket.bSum / candidateBucket.count),
      };
      if (colorDistance(candidate, dominant) >= 48) {
        secondary = candidate;
        break;
      }
    }
  }

  if (!secondary) {
    const hsl = rgbToHsl(dominant);
    secondary = hslToRgb({
      h: (hsl.h + 0.12) % 1,
      s: Math.max(0.25, hsl.s * 0.8),
      l: Math.max(0.18, Math.min(0.45, hsl.l * 0.8)),
    });
  }

  const accentSource = selectAccentSource(dominant, average);
  const accent = deriveAccentColor(accentSource);
  const edges = extractEdgeColors(data, imgWidth, imgHeight, dominant);

  return {
    average,
    dominant,
    secondary,
    accent,
    accentHex: rgbToHex(accent),
    colors: distinctColors,
    edges,
  };
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    if (!src.startsWith("blob:") && !src.startsWith("data:")) {
      img.crossOrigin = "anonymous";
    }
    img.decoding = "async";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("Failed to load image for color extraction"));
    img.src = src;
  });
}

let scratchCtx: CanvasRenderingContext2D | null = null;

function getScratchContext(): CanvasRenderingContext2D {
  if (!scratchCtx) {
    const canvas = document.createElement("canvas");
    canvas.width = SAMPLE_SIZE;
    canvas.height = SAMPLE_SIZE;
    scratchCtx = canvas.getContext("2d", { willReadFrequently: true });
  }
  if (!scratchCtx) {
    throw new Error("2D canvas context unavailable");
  }
  return scratchCtx;
}

async function sampleImageData(
  source: string | HTMLImageElement | ImageBitmap,
): Promise<Uint8ClampedArray> {
  const drawable = typeof source === "string" ? await loadImage(source) : source;
  const ctx = getScratchContext();
  ctx.clearRect(0, 0, SAMPLE_SIZE, SAMPLE_SIZE);
  ctx.drawImage(drawable, 0, 0, SAMPLE_SIZE, SAMPLE_SIZE);
  return ctx.getImageData(0, 0, SAMPLE_SIZE, SAMPLE_SIZE).data;
}

export async function getCoverAccentHex(
  source: string | HTMLImageElement | ImageBitmap,
): Promise<string> {
  const data = await sampleImageData(source);
  return extractAccentFromImageData(data);
}

export async function getAverageColor(
  source: string | HTMLImageElement | ImageBitmap,
): Promise<CoverPalette> {
  const data = await sampleImageData(source);
  return extractPaletteFromImageData(data, SAMPLE_SIZE, SAMPLE_SIZE);
}

export function applyAccentColor(
  palette: CoverPalette | null,
  target: HTMLElement = document.documentElement,
): void {
  const style = target.style;
  if (!palette) {
    style.removeProperty("--color-interaction");
    style.removeProperty("--color-focus");
    style.removeProperty("--color-interaction-translucent");
    return;
  }

  style.setProperty("--color-interaction", palette.accentHex);
  style.setProperty("--color-focus", rgbToRgba(palette.accent, 0.4));
  style.setProperty("--color-interaction-translucent", rgbToRgba(palette.accent, 0.12));
}
