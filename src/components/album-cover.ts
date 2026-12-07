import vinylSvg from "../assets/icons/vynil.svg?raw";
import { extractPaletteFromImageData, rgbToRgba, type Rgb } from "../core/averagecolor";
import { Component } from "../core/component";
import type { AudioPeaks } from "../core/ipc";
import { isVisualVisible } from "../core/visual-visibility.ts";
import {
  AdaptivePeakEnvelope,
  applyAmbientGlow,
  computeBreathGlow,
  prefersReducedMotion,
  type BandEnvelopeConfig,
} from "../core/peaks-envelope";
import "../styles/ambient-glow.css";
import "./album-cover.css";

const LAYER_SIZE = 256;
const BAND_COUNT = 4;
const COVER_ENVELOPE: readonly [
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
] = [
  {
    attackTau: 0.014,
    fastDecayTau: 0.075,
    slowDecayTau: 0.36,
    minInterval: 0.1,
    maxInterval: 0.55,
  },
  {
    attackTau: 0.014,
    fastDecayTau: 0.075,
    slowDecayTau: 0.34,
    minInterval: 0.1,
    maxInterval: 0.55,
  },
  { attackTau: 0.012, fastDecayTau: 0.065, slowDecayTau: 0.3, minInterval: 0.09, maxInterval: 0.5 },
  { attackTau: 0.012, fastDecayTau: 0.06, slowDecayTau: 0.28, minInterval: 0.09, maxInterval: 0.5 },
];

const template = document.createElement("template");
template.innerHTML = `
  <div class="album-cover">
    <div class="album-cover__vinyl" aria-hidden="true">
      <div class="album-cover__vinyl-rotor"></div>
    </div>
    <div class="album-cover__stage reveal-outline">
      <div class="album-cover__glow ambient-glow" aria-hidden="true"></div>
      <div class="album-cover__art album-cover__art--back" aria-hidden="true"></div>
      <div class="album-cover__art album-cover__art--front"></div>
      <canvas class="album-cover__peaks" aria-hidden="true"></canvas>
    </div>
  </div>
`;

function clampByte(value: number): number {
  return Math.max(0, Math.min(255, Math.round(value)));
}

function smoothstep(edge0: number, edge1: number, x: number): number {
  if (edge1 <= edge0) return x >= edge1 ? 1 : 0;
  const t = Math.max(0, Math.min(1, (x - edge0) / (edge1 - edge0)));
  return t * t * (3 - 2 * t);
}

function loadCoverImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    if (!src.startsWith("blob:") && !src.startsWith("data:")) {
      img.crossOrigin = "anonymous";
    }
    img.decoding = "async";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("Failed to load album cover image"));
    img.src = src;
  });
}

interface BakedCover {
  layers: HTMLCanvasElement[];
  ambientColors: Rgb[];
}

function buildBandLayers(img: HTMLImageElement, blur: boolean): BakedCover {
  const work = document.createElement("canvas");
  work.width = LAYER_SIZE;
  work.height = LAYER_SIZE;
  const workCtx = work.getContext("2d", { willReadFrequently: true });
  if (!workCtx) return { layers: [], ambientColors: [] };

  const nw = img.naturalWidth || LAYER_SIZE;
  const nh = img.naturalHeight || LAYER_SIZE;
  const side = Math.min(nw, nh);
  const sx = (nw - side) * 0.5;
  const sy = (nh - side) * 0.5;
  workCtx.drawImage(img, sx, sy, side, side, 0, 0, LAYER_SIZE, LAYER_SIZE);

  const srcData = workCtx.getImageData(0, 0, LAYER_SIZE, LAYER_SIZE).data;
  const pixelCount = LAYER_SIZE * LAYER_SIZE;

  const histogram = new Uint32Array(256);
  const lumMap = new Uint8Array(pixelCount);
  let rSum = 0;
  let gSum = 0;
  let bSum = 0;
  let minL = 255;
  let maxL = 0;

  for (let p = 0; p < pixelCount; p++) {
    const i = p * 4;
    const r = srcData[i] ?? 0;
    const g = srcData[i + 1] ?? 0;
    const b = srcData[i + 2] ?? 0;
    rSum += r;
    gSum += g;
    bSum += b;

    const lum = clampByte(0.2126 * r + 0.7152 * g + 0.0722 * b);
    lumMap[p] = lum;
    histogram[lum] = (histogram[lum] ?? 0) + 1;
    if (lum < minL) minL = lum;
    if (lum > maxL) maxL = lum;
  }

  const findQuantile = (fraction: number): number => {
    const target = pixelCount * fraction;
    let acc = 0;
    for (let l = 0; l < 256; l++) {
      acc += histogram[l] ?? 0;
      if (acc >= target) return l;
    }
    return maxL;
  };

  const span = Math.max(12, maxL - minL);
  const q25 = findQuantile(0.25);
  const q50 = findQuantile(0.5);
  const q75 = findQuantile(0.75);

  // Hybrid 25% threshold steps: balances perceptual quartiles with linear 25% steps
  const t1 = Math.round(q25 * 0.6 + (minL + span * 0.25) * 0.4);
  const t2 = Math.max(t1 + 4, Math.round(q50 * 0.6 + (minL + span * 0.5) * 0.4));
  const t3 = Math.max(t2 + 4, Math.round(q75 * 0.6 + (minL + span * 0.75) * 0.4));

  const avgR = rSum / pixelCount;
  const avgG = gSum / pixelCount;
  const avgB = bSum / pixelCount;

  const layers: HTMLCanvasElement[] = [];
  const layerBuffers: Uint8ClampedArray[] = [];
  const layerCtxs: CanvasRenderingContext2D[] = [];

  for (let b = 0; b < BAND_COUNT; b++) {
    const canvas = document.createElement("canvas");
    canvas.width = LAYER_SIZE;
    canvas.height = LAYER_SIZE;
    const ctx = canvas.getContext("2d");
    if (!ctx) return { layers: [], ambientColors: [] };
    layers.push(canvas);
    layerCtxs.push(ctx);
    layerBuffers.push(new Uint8ClampedArray(pixelCount * 4));
  }

  const w1 = Math.max(8, Math.round((t2 - t1) * 0.45));
  const w2 = Math.max(8, Math.round((t3 - t2) * 0.45));
  const w3 = Math.max(8, Math.round((maxL - t3) * 0.45));

  const b0 = layerBuffers[0]!;
  const b1 = layerBuffers[1]!;
  const b2 = layerBuffers[2]!;
  const b3 = layerBuffers[3]!;

  for (let p = 0; p < pixelCount; p++) {
    const i = p * 4;
    const r = srcData[i] ?? 0;
    const g = srcData[i + 1] ?? 0;
    const b = srcData[i + 2] ?? 0;
    const a = srcData[i + 3] ?? 255;
    if (a < 16) continue;

    const lum = lumMap[p] ?? 0;

    // Soft smoothstep transitions across 25% threshold boundaries
    const s1 = smoothstep(t1 - w1, t1 + w1, lum);
    const s2 = smoothstep(t2 - w2, t2 + w2, lum);
    const s3 = smoothstep(t3 - w3, t3 + w3, lum);

    const k0 = 1 - s1;
    const k1 = s1 * (1 - s2);
    const k2 = s2 * (1 - s3);
    const k3 = s3;

    if (k0 > 0.004) {
      b0[i] = clampByte(r * 2.8 + avgR * 0.35 + 24);
      b0[i + 1] = clampByte(g * 2.8 + avgG * 0.35 + 24);
      b0[i + 2] = clampByte(b * 2.8 + avgB * 0.35 + 24);
      b0[i + 3] = clampByte(a * k0);
    }
    if (k1 > 0.004) {
      b1[i] = clampByte(r * 1.7 + 26);
      b1[i + 1] = clampByte(g * 1.7 + 26);
      b1[i + 2] = clampByte(b * 1.7 + 26);
      b1[i + 3] = clampByte(a * k1);
    }
    if (k2 > 0.004) {
      b2[i] = clampByte(r * 1.55 + 28);
      b2[i + 1] = clampByte(g * 1.55 + 28);
      b2[i + 2] = clampByte(b * 1.55 + 28);
      b2[i + 3] = clampByte(a * k2);
    }
    if (k3 > 0.004) {
      b3[i] = clampByte(r * 1.35 + 42);
      b3[i + 1] = clampByte(g * 1.35 + 42);
      b3[i + 2] = clampByte(b * 1.35 + 42);
      b3[i + 3] = clampByte(a * k3);
    }
  }

  const scratch = document.createElement("canvas");
  scratch.width = LAYER_SIZE;
  scratch.height = LAYER_SIZE;
  const scratchCtx = scratch.getContext("2d");

  for (let b = 0; b < BAND_COUNT; b++) {
    const ctx = layerCtxs[b];
    const buf = layerBuffers[b];
    if (!ctx || !buf) continue;
    const imgData = new ImageData(new Uint8ClampedArray(buf), LAYER_SIZE, LAYER_SIZE);
    if (scratchCtx) {
      scratchCtx.putImageData(imgData, 0, 0);
      ctx.save();
      ctx.globalAlpha = 0.65;
      ctx.drawImage(scratch, 0, 0);
      if (blur) {
        ctx.filter = "blur(3px)";
        ctx.globalAlpha = 0.75;
        ctx.drawImage(scratch, 0, 0);
      }
      ctx.restore();
    } else {
      ctx.putImageData(imgData, 0, 0);
    }
  }

  const palette = extractPaletteFromImageData(srcData, LAYER_SIZE, LAYER_SIZE);
  const ambientColors: Rgb[] = [
    palette.dominant,
    palette.accent,
    palette.colors[1] ?? palette.secondary,
  ];

  return { layers, ambientColors };
}

export class AlbumCover extends Component {
  static observedAttributes = ["src", "alt", "playing", "genre", "year", "cover-loading"];

  private frontArt: HTMLDivElement | null = null;
  private backArt: HTMLDivElement | null = null;
  private vinylText: SVGTextElement | null = null;
  private vinylGenreKey = "";
  private genreAnimation: Animation | null = null;
  private glowEl: HTMLDivElement | null = null;
  private vinylRotor: HTMLDivElement | null = null;
  private peaksCanvas: HTMLCanvasElement | null = null;
  private peaksCtx: CanvasRenderingContext2D | null = null;
  private spin: Animation | null = null;
  private coverFlash = true;
  private vinylSpin = true;
  private blurEnabled = true;
  private spinRate = 0;

  private bandLayers: HTMLCanvasElement[] = [];
  private ambientColors: Rgb[] = [];
  private builtSrc: string | null = null;
  private layerBuildId = 0;
  private envelope = new AdaptivePeakEnvelope();
  private peaksRaf = 0;
  private lastFrameTime = 0;
  private breathPhase = 0;
  private lightPhase = 0;
  private playing = false;
  private hasCover = false;

  protected override render(): void {
    if (!this.frontArt) {
      const fragment = template.content.cloneNode(true) as DocumentFragment;
      this.appendChild(fragment);
      this.frontArt = this.querySelector<HTMLDivElement>(".album-cover__art--front");
      this.backArt = this.querySelector<HTMLDivElement>(".album-cover__art--back");
      this.glowEl = this.querySelector<HTMLDivElement>(".album-cover__glow");
      this.vinylRotor = this.querySelector<HTMLDivElement>(".album-cover__vinyl-rotor");
      this.peaksCanvas = this.querySelector<HTMLCanvasElement>(".album-cover__peaks");
      if (this.peaksCanvas) {
        this.peaksCanvas.width = LAYER_SIZE;
        this.peaksCanvas.height = LAYER_SIZE;
        this.peaksCtx = this.peaksCanvas.getContext("2d");
      }
      if (this.vinylRotor) {
        this.vinylRotor.innerHTML = vinylSvg;
        this.buildVinylText();
        this.spin = this.vinylRotor.animate(
          [{ transform: "rotate(0deg)" }, { transform: "rotate(360deg)" }],
          { duration: 4000, iterations: Infinity, easing: "linear" },
        );
        this.spin.pause();
      }
    }
    this.applySource();
    this.applyPlaying();
    this.applyGenre();
  }

  private buildVinylText(): void {
    if (!this.vinylRotor) return;
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 344 344");
    svg.setAttribute("class", "album-cover__vinyl-text");
    const defs = document.createElementNS(ns, "defs");
    const path = document.createElementNS(ns, "path");
    path.setAttribute("id", "album-cover__vinyl-radial");
    path.setAttribute("d", "M 172 108 A 64 64 0 1 1 171.9 108");
    path.setAttribute("fill", "none");
    defs.appendChild(path);
    const text = document.createElementNS(ns, "text");
    text.setAttribute("class", "album-cover__vinyl-text-label");
    svg.append(defs, text);
    this.vinylRotor.appendChild(svg);
    this.vinylText = text;
  }

  private measureVinylTokens(values: string[]): Map<string, number> {
    const widths = new Map<string, number>();
    if (!this.vinylText || typeof document.createElementNS !== "function") {
      for (const value of values) {
        widths.set(value, value.length * 11);
      }
      return widths;
    }
    const ns = "http://www.w3.org/2000/svg";
    const probe = document.createElementNS(ns, "textPath");
    probe.setAttribute("href", "#album-cover__vinyl-radial");
    probe.setAttribute("visibility", "hidden");
    this.vinylText.appendChild(probe);
    try {
      for (const value of values) {
        if (widths.has(value)) continue;
        probe.textContent = value;
        const measured =
          typeof probe.getComputedTextLength === "function" ? probe.getComputedTextLength() : 0;
        widths.set(value, measured > 0 ? measured : value.length * 11);
      }
    } finally {
      probe.remove();
    }
    return widths;
  }

  private applyGenre(): void {
    if (!this.vinylText) return;
    const genre = (this.getAttribute("genre") ?? "").trim();
    if (!genre) {
      this.genreAnimation?.cancel();
      this.genreAnimation = null;
      this.vinylGenreKey = "";
      this.vinylText.textContent = "";
      return;
    }
    const year = (this.getAttribute("year") ?? "").trim();
    const key = `${genre}\0${year}`;
    if (this.vinylGenreKey === key) return;
    this.vinylGenreKey = key;

    const circumference = 402;
    const minGap = 5;
    const dot = "·";
    const letterSpacing =
      typeof getComputedStyle === "function"
        ? parseFloat(getComputedStyle(this.vinylText).letterSpacing) || 0
        : 0;
    const genreUpper = genre.toUpperCase();
    const widths = this.measureVinylTokens(year ? [genreUpper, year, dot] : [genreUpper, dot]);
    const visualWidth = (raw: number): number => Math.max(0, raw - letterSpacing);
    const dotWidth = visualWidth(widths.get(dot) ?? 8);
    const yearWidth = year ? visualWidth(widths.get(year) ?? year.length * 11) : 0;
    const dotsPerRepeat = year ? 2 : 1;
    const gapsPerRepeat = dotsPerRepeat * 2;
    const minWidthForGenre = (gWidth: number): number =>
      gWidth + yearWidth + dotsPerRepeat * dotWidth + gapsPerRepeat * minGap;

    let finalGenre = genreUpper;
    let finalGenreWidth = visualWidth(widths.get(genreUpper) ?? genreUpper.length * 11);
    if (minWidthForGenre(finalGenreWidth) > circumference && genreUpper.length > 1) {
      let low = 1;
      let high = genreUpper.length - 1;
      let best = `${genreUpper.slice(0, 1)}…`;
      let bestWidth = visualWidth(this.measureVinylTokens([best]).get(best) ?? best.length * 11);
      while (low <= high) {
        const mid = Math.floor((low + high) / 2);
        const candidate = `${genreUpper.slice(0, mid).trimEnd()}…`;
        const candidateWidth = visualWidth(
          this.measureVinylTokens([candidate]).get(candidate) ?? candidate.length * 11,
        );
        if (minWidthForGenre(candidateWidth) <= circumference) {
          best = candidate;
          bestWidth = candidateWidth;
          low = mid + 1;
        } else {
          high = mid - 1;
        }
      }
      finalGenre = best;
      finalGenreWidth = bestWidth;
    }

    const minRepeat = minWidthForGenre(finalGenreWidth);
    const repeats = Math.max(1, Math.floor(circumference / minRepeat));
    const totalContent = repeats * (finalGenreWidth + yearWidth + dotsPerRepeat * dotWidth);
    const gap = Math.max(0, (circumference - totalContent) / (repeats * gapsPerRepeat));

    this.genreAnimation?.cancel();
    if (typeof document.createElementNS !== "function") {
      const unit = year ? `${finalGenre} · ${year} · ` : `${finalGenre} · `;
      this.vinylText.textContent = unit.repeat(repeats).trimEnd();
    } else {
      const ns = "http://www.w3.org/2000/svg";
      const fragment = document.createDocumentFragment();
      const tokens = year ? [finalGenre, year] : [finalGenre];
      const tokenWidths = year ? [finalGenreWidth, yearWidth] : [finalGenreWidth];
      let offset = 0;
      for (let r = 0; r < repeats; r += 1) {
        for (let i = 0; i < tokens.length; i += 1) {
          const token = tokens[i] ?? "";
          const tokenWidth = tokenWidths[i] ?? 0;
          const itemPath = document.createElementNS(ns, "textPath");
          itemPath.setAttribute("href", "#album-cover__vinyl-radial");
          itemPath.setAttribute("startOffset", offset.toFixed(2));
          if (i === 1) itemPath.setAttribute("class", "album-cover__vinyl-text-year");
          itemPath.textContent = token;
          fragment.appendChild(itemPath);
          offset += tokenWidth + gap;

          const dotPath = document.createElementNS(ns, "textPath");
          dotPath.setAttribute("href", "#album-cover__vinyl-radial");
          dotPath.setAttribute("startOffset", (offset + dotWidth / 2).toFixed(2));
          dotPath.setAttribute("text-anchor", "middle");
          dotPath.style.letterSpacing = "0";
          dotPath.textContent = dot;
          fragment.appendChild(dotPath);
          offset += dotWidth + gap;
        }
      }
      this.vinylText.replaceChildren(fragment);
    }

    if (!prefersReducedMotion()) {
      this.genreAnimation = this.vinylText.animate([{ opacity: 0 }, { opacity: 1 }], {
        duration: 300,
        easing: "ease-out",
      });
    }
  }

  disconnectedCallback(): void {
    if (this.peaksRaf) {
      cancelAnimationFrame(this.peaksRaf);
      this.peaksRaf = 0;
    }
  }

  protected attributeChangedCallback(name: string): void {
    if (name === "src" || name === "alt" || name === "cover-loading") {
      this.applySource();
    } else if (name === "playing") {
      this.applyPlaying();
    } else if (name === "genre" || name === "year") {
      this.applyGenre();
    }
  }

  setPeaks(peaks: AudioPeaks): void {
    if (!isVisualVisible()) return;
    const reducedMotion =
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reducedMotion) {
      this.envelope.clearTargets();
      return;
    }

    if ((this.envelope.setTargets(peaks) || this.playing) && !this.peaksRaf) {
      this.lastFrameTime = performance.now();
      this.peaksRaf = requestAnimationFrame(this.tickPeaks);
    }
  }

  private tickPeaks = (now: number): void => {
    if (!isVisualVisible()) {
      this.peaksRaf = 0;
      return;
    }
    const dt = Math.min(0.05, Math.max(0.001, (now - this.lastFrameTime) / 1000));
    this.lastFrameTime = now;

    const low = this.envelope.display[0] ?? 0;
    if (this.playing) {
      this.breathPhase += dt * 1.8;
      this.lightPhase += dt * (0.55 + low * 1.35);
    }

    const active = this.envelope.step(dt, COVER_ENVELOPE);
    const spinning = this.stepSpinRate(dt);
    if (this.coverFlash) this.drawPeaks();
    this.updateGlow();

    if (active || spinning || (this.playing && this.hasCover)) {
      this.peaksRaf = requestAnimationFrame(this.tickPeaks);
    } else {
      this.peaksRaf = 0;
    }
  };

  private stepSpinRate(dt: number): boolean {
    if (!this.spin) return false;
    if (!this.vinylSpin) {
      this.spinRate = 0;
      this.spin.pause();
      return false;
    }
    const tLow = this.envelope.target[0] ?? 0;
    const tMid = this.envelope.target[1] ?? 0;
    const tHigh = ((this.envelope.target[2] ?? 0) + (this.envelope.target[3] ?? 0)) * 0.5;
    const liveEnergy = Math.min(1, tLow * 0.6 + tMid * 0.25 + tHigh * 0.15);

    const dLow = this.envelope.display[0] ?? 0;
    const dMid = this.envelope.display[1] ?? 0;
    const dHigh = ((this.envelope.display[2] ?? 0) + (this.envelope.display[3] ?? 0)) * 0.5;
    const smoothEnergy = Math.min(1, dLow * 0.6 + dMid * 0.25 + dHigh * 0.15);

    const hasMusic = this.playing && (liveEnergy > 0.015 || smoothEnergy > 0.02);
    const threshold = 0.22;
    const stepBoost =
      liveEnergy > threshold ? ((liveEnergy - threshold) / (1 - threshold)) * 1.15 : 0;
    const targetRate = hasMusic ? 0.3 + stepBoost : 0;

    // Gentle continuous base spin with subtle step acceleration on peaks; stops on silence/pause
    const tau = targetRate > this.spinRate ? 0.045 : hasMusic ? 0.14 : 0.18;
    const coeff = 1 - Math.exp(-dt / tau);
    this.spinRate += (targetRate - this.spinRate) * coeff;

    if (this.spinRate <= 0.015 && targetRate === 0) {
      this.spinRate = 0;
      this.spin.updatePlaybackRate(0);
      this.spin.pause();
      return false;
    }

    if (this.spin.playState !== "running") {
      this.spin.play();
    }
    this.spin.updatePlaybackRate(this.spinRate);
    return true;
  }

  private updateGlow(): void {
    const reduced = prefersReducedMotion() || !this.coverFlash;
    const glow = reduced ? 0 : computeBreathGlow(this.envelope, this.breathPhase, this.playing);
    applyAmbientGlow(this.glowEl, glow, this.hasCover, reduced);
  }

  private drawPeaks(): void {
    if (!this.peaksCanvas || !this.peaksCtx) return;
    const ctx = this.peaksCtx;
    const { width, height } = this.peaksCanvas;
    ctx.clearRect(0, 0, width, height);

    if (this.bandLayers.length === 0 && this.ambientColors.length === 0) return;

    ctx.save();
    ctx.globalCompositeOperation = "screen";
    for (let i = 0; i < BAND_COUNT; i++) {
      const level = this.envelope.display[i] ?? 0;
      const layer = this.bandLayers[i];
      if (!layer || level <= 0.008) continue;
      ctx.globalAlpha = Math.min(0.92, Math.pow(level, 0.82) * 0.9);
      ctx.drawImage(layer, 0, 0, width, height);
    }

    if (this.ambientColors.length > 0 && (this.playing || this.envelope.hasEnergy())) {
      const low = this.envelope.display[0] ?? 0;
      const mid = this.envelope.display[1] ?? 0;
      const highMid = this.envelope.display[2] ?? 0;
      const high = this.envelope.display[3] ?? 0;
      const highFlash = Math.min(1, high * 0.8 + highMid * 0.35);

      const orbs: Array<{ color: Rgb; cx: number; cy: number; radius: number; alpha: number }> = [
        {
          color: this.ambientColors[0]!,
          cx: width * (0.5 + Math.cos(this.lightPhase * 0.8) * 0.26),
          cy: height * (0.5 + Math.sin(this.lightPhase * 0.65) * 0.26),
          radius: width * (0.56 + low * 0.18),
          alpha: (this.playing ? 0.1 : 0.04) + low * 0.26 + mid * 0.08,
        },
        {
          color: this.ambientColors[1] ?? this.ambientColors[0]!,
          cx: width * (0.5 + Math.sin(this.lightPhase * 1.1 + 1.8) * 0.28),
          cy: height * (0.5 + Math.cos(this.lightPhase * 0.9 + 1.1) * 0.28),
          radius: width * (0.48 + highFlash * 0.18),
          alpha: (this.playing ? 0.08 : 0.03) + highFlash * 0.28,
        },
        {
          color: this.ambientColors[2] ?? this.ambientColors[0]!,
          cx: width * (0.5 + Math.cos(this.lightPhase * 0.7 + 3.4) * 0.24),
          cy: height * (0.5 + Math.sin(this.lightPhase * 1.05 + 2.5) * 0.24),
          radius: width * (0.44 + mid * 0.14),
          alpha: (this.playing ? 0.06 : 0.02) + (mid * 0.6 + highFlash * 0.4) * 0.2,
        },
      ];

      ctx.globalAlpha = 1;
      for (const orb of orbs) {
        if (orb.alpha <= 0.004) continue;
        const grad = ctx.createRadialGradient(orb.cx, orb.cy, 0, orb.cx, orb.cy, orb.radius);
        grad.addColorStop(0, rgbToRgba(orb.color, Math.min(0.45, orb.alpha)));
        grad.addColorStop(0.55, rgbToRgba(orb.color, Math.min(0.22, orb.alpha * 0.45)));
        grad.addColorStop(1, rgbToRgba(orb.color, 0));
        ctx.fillStyle = grad;
        ctx.fillRect(0, 0, width, height);
      }
    }

    ctx.restore();
  }

  private applyPlaying(): void {
    const playing = this.getAttribute("playing") === "true";
    this.playing = playing;
    if (!playing) {
      this.envelope.clearTargets();
    }
    const reducedMotion =
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reducedMotion) {
      this.spinRate = 0;
      this.spin?.pause();
    } else if (isVisualVisible() && (playing || this.spinRate > 0) && !this.peaksRaf) {
      this.lastFrameTime = performance.now();
      this.peaksRaf = requestAnimationFrame(this.tickPeaks);
    }
    this.updateGlow();
  }

  setAppearance(coverFlash: boolean, vinylSpin: boolean): void {
    this.coverFlash = coverFlash;
    this.vinylSpin = vinylSpin;
    this.toggleAttribute("data-no-cover-flash", !coverFlash);
    if (!vinylSpin) {
      this.spinRate = 0;
      this.spin?.pause();
    }
    this.updateGlow();
    this.applyPlaying();
  }

  setBlurEnabled(enabled: boolean): void {
    if (this.blurEnabled === enabled) return;
    this.blurEnabled = enabled;
    const src = this.builtSrc;
    if (!src) return;
    const buildId = ++this.layerBuildId;
    void loadCoverImage(src)
      .then((img) => {
        if (buildId !== this.layerBuildId) return;
        const baked = buildBandLayers(img, this.blurEnabled);
        this.bandLayers = baked.layers;
        this.ambientColors = baked.ambientColors;
        if (this.coverFlash) this.drawPeaks();
      })
      .catch(() => {});
  }

  setVisualVisible(visible: boolean): void {
    if (!visible) {
      if (this.peaksRaf) cancelAnimationFrame(this.peaksRaf);
      this.peaksRaf = 0;
      this.spin?.pause();
    } else {
      this.applyPlaying();
    }
  }

  private applySource(): void {
    if (!this.frontArt || !this.backArt) return;
    const src = this.getAttribute("src");
    const reducedMotion =
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (src) {
      this.hasCover = true;
      this.frontArt.classList.remove("cover-loading");
      const bgUrl = `url("${src}")`;
      if (this.glowEl) {
        this.glowEl.style.backgroundImage = bgUrl;
      }
      this.frontArt.setAttribute("role", "img");
      this.frontArt.setAttribute("aria-label", this.getAttribute("alt") ?? "");
      this.updateGlow();
      if (src !== this.builtSrc) {
        const prev = this.frontArt.style.backgroundImage;
        this.builtSrc = src;
        const buildId = ++this.layerBuildId;
        this.bandLayers = [];
        this.ambientColors = [];
        this.drawPeaks();
        if (prev && !reducedMotion) {
          // Crossfade: outgoing cover on the back layer fades out as the new one fades in
          this.backArt.style.transition = "none";
          this.frontArt.style.transition = "none";
          this.backArt.style.backgroundImage = prev;
          this.backArt.style.opacity = "1";
          this.frontArt.style.backgroundImage = bgUrl;
          this.frontArt.style.opacity = "0";
          void this.frontArt.offsetWidth;
          this.frontArt.style.transition = "";
          this.backArt.style.transition = "";
          requestAnimationFrame(() => {
            if (this.frontArt) this.frontArt.style.opacity = "1";
            if (this.backArt) this.backArt.style.opacity = "0";
          });
        } else {
          this.frontArt.style.transition = "none";
          this.frontArt.style.backgroundImage = bgUrl;
          this.frontArt.style.opacity = "1";
          this.backArt.style.opacity = "0";
          void this.frontArt.offsetWidth;
          this.frontArt.style.transition = "";
        }
        void loadCoverImage(src)
          .then((img) => {
            if (buildId !== this.layerBuildId) return;
            const baked = buildBandLayers(img, this.blurEnabled);
            this.bandLayers = baked.layers;
            this.ambientColors = baked.ambientColors;
          })
          .catch(() => {
            if (buildId === this.layerBuildId) {
              this.bandLayers = [];
              this.ambientColors = [];
            }
          });
      }
    } else {
      this.hasCover = false;
      this.frontArt.classList.toggle("cover-loading", this.hasAttribute("cover-loading"));
      this.builtSrc = null;
      this.layerBuildId++;
      this.bandLayers = [];
      this.ambientColors = [];
      this.envelope.reset();
      this.drawPeaks();
      this.updateGlow();
      if (this.glowEl) {
        this.glowEl.style.backgroundImage = "";
      }
      this.frontArt.style.backgroundImage = "";
      this.backArt.style.backgroundImage = "";
      this.frontArt.style.opacity = "1";
      this.backArt.style.opacity = "0";
      this.frontArt.removeAttribute("role");
      this.frontArt.removeAttribute("aria-label");
    }
  }
}

if (!customElements.get("album-cover")) {
  customElements.define("album-cover", AlbumCover);
}
