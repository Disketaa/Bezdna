import { Component } from "../core/component";
import { mixRgb, rgbToRgba, type CoverPalette, type Rgb } from "../core/averagecolor";
import type { AudioPeaks } from "../core/ipc";
import { AdaptivePeakEnvelope, type BandEnvelopeConfig } from "../core/peaks-envelope";
import { isVisualVisible, subscribeVisualVisibility } from "../core/visual-visibility";
import "./gradient-canvas.css";

interface OrbStop {
  color: Rgb;
  alpha: number;
}

interface OrbLayout {
  x: number;
  y: number;
  radius: number;
  freqX: number;
  freqY: number;
  phaseOffset: number;
  role: "bass" | "mid" | "high" | "center";
}

// 6 directional Ambilight perimeter beams + 1 central seamless cover aura
const MAX_ORBS = 7;
const TRANSITION_MS = 750;
const BASE_DARK_RGB: Rgb = { r: 14, g: 15, b: 24 };
const DEFAULT_BASE_COLOR: Rgb = { r: 18, g: 19, b: 31 };

const GRADIENT_ENVELOPE: readonly [
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
] = [
  { attackTau: 0.028, fastDecayTau: 0.1, slowDecayTau: 0.44, minInterval: 0.1, maxInterval: 0.55 },
  { attackTau: 0.028, fastDecayTau: 0.1, slowDecayTau: 0.4, minInterval: 0.1, maxInterval: 0.55 },
  { attackTau: 0.014, fastDecayTau: 0.08, slowDecayTau: 0.36, minInterval: 0.09, maxInterval: 0.5 },
  { attackTau: 0.014, fastDecayTau: 0.075, slowDecayTau: 0.34, minInterval: 0.09, maxInterval: 0.5 },
];

// Matches averagecolor.extractEdgeColors sectors (0 deg = Right, +60 deg clockwise) + center aura
const ORB_LAYOUTS: readonly [
  OrbLayout,
  OrbLayout,
  OrbLayout,
  OrbLayout,
  OrbLayout,
  OrbLayout,
  OrbLayout,
] = [
  // 0: Right edge (0 deg)
  { x: 0.84, y: 0.5, radius: 0.58, freqX: 0.8, freqY: 1.0, phaseOffset: 0.0, role: "mid" },
  // 1: Bottom-Right corner (60 deg)
  { x: 0.78, y: 0.82, radius: 0.62, freqX: 1.0, freqY: 0.85, phaseOffset: 1.1, role: "bass" },
  // 2: Bottom-Left corner (120 deg)
  { x: 0.22, y: 0.82, radius: 0.6, freqX: 0.9, freqY: 1.05, phaseOffset: 2.2, role: "bass" },
  // 3: Left edge (180 deg)
  { x: 0.16, y: 0.5, radius: 0.58, freqX: 0.85, freqY: 0.95, phaseOffset: 3.3, role: "mid" },
  // 4: Top-Left corner (240 deg)
  { x: 0.22, y: 0.18, radius: 0.6, freqX: 1.05, freqY: 0.8, phaseOffset: 4.4, role: "high" },
  // 5: Top-Right corner (300 deg)
  { x: 0.78, y: 0.18, radius: 0.6, freqX: 0.95, freqY: 1.1, phaseOffset: 5.5, role: "high" },
  // 6: Center bridge behind the album cover
  { x: 0.5, y: 0.48, radius: 0.54, freqX: 0.6, freqY: 0.6, phaseOffset: 0.7, role: "center" },
];

const DEFAULT_ORBS: OrbStop[] = [
  { color: { r: 206, g: 186, b: 250 }, alpha: 0.08 },
  { color: { r: 206, g: 186, b: 250 }, alpha: 0.14 },
  { color: { r: 64, g: 58, b: 120 }, alpha: 0.12 },
  { color: { r: 64, g: 58, b: 120 }, alpha: 0.08 },
  { color: { r: 64, g: 58, b: 120 }, alpha: 0.14 },
  { color: { r: 206, g: 186, b: 250 }, alpha: 0.08 },
  { color: { r: 64, g: 58, b: 120 }, alpha: 0.08 },
];

function colorBrightness(rgb: Rgb): number {
  return (0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b) / 255;
}

function orbsFromPalette(palette: CoverPalette | null): OrbStop[] {
  if (!palette) {
    return cloneOrbs(DEFAULT_ORBS);
  }

  const edges = palette.edges;
  const stops: OrbStop[] = [];

  for (let i = 0; i < 6; i++) {
    const edgeColor = edges[i] ?? palette.colors[i % palette.colors.length] ?? palette.dominant;
    const lum = colorBrightness(edgeColor);
    const alpha =
      lum > 0.65
        ? Math.max(0.09, 0.24 - (lum - 0.65) * 0.36)
        : 0.14 + Math.min(1, lum * 1.4) * 0.14;
    stops.push({
      color: { ...edgeColor },
      alpha,
    });
  }

  // Soft center ambient bridge behind the cover so edge beams connect seamlessly
  const domLum = colorBrightness(palette.dominant);
  stops.push({
    color: { ...palette.dominant },
    alpha: domLum > 0.65 ? 0.07 : 0.15,
  });

  return stops;
}

function cloneOrbs(orbs: readonly OrbStop[]): OrbStop[] {
  return orbs.map((orb) => ({
    color: { ...orb.color },
    alpha: orb.alpha,
  }));
}

function easeOutCubic(t: number): number {
  return 1 - Math.pow(1 - t, 3);
}

export class GradientCanvas extends Component {
  private canvas: HTMLCanvasElement | null = null;
  private ctx: CanvasRenderingContext2D | null = null;
  private resizeObserver: ResizeObserver | null = null;
  private rafId = 0;
  private unlistenVisibility: (() => void) | null = null;

  private currentOrbs: OrbStop[] = cloneOrbs(DEFAULT_ORBS);
  private fromOrbs: OrbStop[] = cloneOrbs(DEFAULT_ORBS);
  private targetOrbs: OrbStop[] = cloneOrbs(DEFAULT_ORBS);
  private currentBase: Rgb = { ...DEFAULT_BASE_COLOR };
  private fromBase: Rgb = { ...DEFAULT_BASE_COLOR };
  private targetBase: Rgb = { ...DEFAULT_BASE_COLOR };
  private transitionStart = 0;
  private transitioning = false;
  private renderedOnce = false;
  private solidColor: string | null = null;

  private playing = false;
  private flashEnabled = true;
  private gradientEnabled = true;
  private lastTick = 0;
  private driftPhase = 0;
  private bassPhase = 0;

  private envelope = new AdaptivePeakEnvelope();

  protected override render(): void {
    if (!this.unlistenVisibility) {
      this.unlistenVisibility = subscribeVisualVisibility((visible) => {
        if (!visible && this.rafId) {
          cancelAnimationFrame(this.rafId);
          this.rafId = 0;
        } else if (visible && (this.transitioning || this.playing || this.envelope.hasEnergy())) {
          this.ensureLoop();
        }
      });
    }
    if (!this.canvas) {
      const canvas = document.createElement("canvas");
      canvas.className = "gradient-canvas__surface";
      canvas.setAttribute("aria-hidden", "true");
      this.appendChild(canvas);
      this.canvas = canvas;
      this.ctx = canvas.getContext("2d");
    }

    if (!this.resizeObserver) {
      this.resizeObserver = new ResizeObserver(() => {
        this.resizeCanvas();
        this.draw();
      });
      this.resizeObserver.observe(this);
    }

    this.resizeCanvas();
    this.draw();
    this.renderedOnce = true;
  }

  disconnectedCallback(): void {
    this.unlistenVisibility?.();
    this.unlistenVisibility = null;
    if (this.rafId) {
      cancelAnimationFrame(this.rafId);
      this.rafId = 0;
    }
    this.transitioning = false;
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
  }

  private lastDraw = 0;
  private lowFxBound = false;

  setPalette(palette: CoverPalette | null): void {
    const next = orbsFromPalette(palette);
    const nextBase = palette
      ? mixRgb(BASE_DARK_RGB, palette.accent, 0.06)
      : { ...DEFAULT_BASE_COLOR };

    this.fromOrbs = cloneOrbs(this.currentOrbs);
    this.targetOrbs = next;
    this.fromBase = { ...this.currentBase };
    this.targetBase = nextBase;

    if (!this.renderedOnce || this.prefersReducedMotion()) {
      this.currentOrbs = cloneOrbs(next);
      this.currentBase = { ...nextBase };
      this.transitioning = false;
      this.draw();
      return;
    }

    this.transitionStart = performance.now();
    this.transitioning = true;
    this.ensureLoop();
  }

  setPlaying(playing: boolean): void {
    this.playing = playing;
    if (!playing) {
      this.envelope.clearTargets();
    }
    if (!this.prefersReducedMotion() && (playing || this.envelope.hasEnergy())) {
      this.ensureLoop();
    }
  }

  setPeaks(peaks: AudioPeaks): void {
    if (this.prefersReducedMotion()) {
      this.envelope.clearTargets();
      return;
    }
    this.envelope.setTargets(peaks);
    if (this.playing || this.envelope.hasEnergy()) {
      this.ensureLoop();
    }
  }

  setFlashEnabled(enabled: boolean): void {
    this.flashEnabled = enabled;
    this.draw();
  }

  setGradientEnabled(enabled: boolean): void {
    if (this.gradientEnabled === enabled) return;
    this.gradientEnabled = enabled;
    this.toggleAttribute("data-solid", !enabled);
    this.draw();
  }

  private prefersReducedMotion(): boolean {
    return (
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    );
  }

  private ensureLoop(): void {
    if (!this.lowFxBound && typeof document !== "undefined") {
      this.lowFxBound = true;
      const resume = () => {
        if (this.transitioning || this.playing || this.envelope.hasEnergy()) this.ensureLoop();
      };
      document.addEventListener("visibilitychange", resume);
      window.addEventListener("focus", resume);
    }
    if (!isVisualVisible() || this.rafId || !this.renderedOnce) return;
    this.lastTick = performance.now();
    this.rafId = requestAnimationFrame(this.tick);
  }

  private tick = (now: number): void => {
    if (!isVisualVisible()) {
      this.rafId = 0;
      return;
    }
    if (now - this.lastDraw < 33) {
      this.rafId = requestAnimationFrame(this.tick);
      return;
    }
    this.lastDraw = now;
    const dt = Math.min(0.05, Math.max(0.001, (now - this.lastTick) / 1000));
    this.lastTick = now;

    if (this.transitioning) {
      const elapsed = now - this.transitionStart;
      const raw = Math.min(1, elapsed / TRANSITION_MS);
      const t = easeOutCubic(raw);

      for (let i = 0; i < MAX_ORBS; i++) {
        const from = this.fromOrbs[i]!;
        const target = this.targetOrbs[i]!;
        this.currentOrbs[i] = {
          color: mixRgb(from.color, target.color, t),
          alpha: from.alpha + (target.alpha - from.alpha) * t,
        };
      }
      this.currentBase = mixRgb(this.fromBase, this.targetBase, t);

      if (raw >= 1) {
        this.transitioning = false;
      }
    }

    const activeEnergy = this.envelope.step(dt, GRADIENT_ENVELOPE);

    const low = this.flashEnabled ? this.envelope.display[0] ?? 0 : 0;
    if (this.playing) {
      this.driftPhase += dt * (0.28 + low * 0.55);
      this.bassPhase += dt * (0.42 + low * 1.45);
    }

    this.draw();

    if (this.transitioning || this.playing || activeEnergy) {
      this.rafId = requestAnimationFrame(this.tick);
    } else {
      this.rafId = 0;
    }
  };

  private resizeCanvas(): void {
    if (!this.canvas) return;
    const scale = 0.5;
    const width = Math.max(1, Math.floor((this.clientWidth || window.innerWidth) * scale));
    const height = Math.max(1, Math.floor((this.clientHeight || window.innerHeight) * scale));

    if (this.canvas.width !== width || this.canvas.height !== height) {
      this.canvas.width = width;
      this.canvas.height = height;
      this.solidColor = null;
    }
  }

  private draw(): void {
    if (!this.canvas || !this.ctx) return;
    const { width, height } = this.canvas;
    if (width <= 0 || height <= 0) return;

    const color = rgbToRgba(this.currentBase, 1);
    if (!this.gradientEnabled && this.solidColor === color) return;
    this.solidColor = this.gradientEnabled ? null : color;
    const ctx = this.ctx;
    ctx.globalCompositeOperation = "source-over";
    ctx.fillStyle = color;
    ctx.fillRect(0, 0, width, height);
    if (!this.gradientEnabled) return;

    // Screen-blend ambient light beams so overlapping edge colors stay vivid instead of graying out
    ctx.globalCompositeOperation = "screen";

    const maxDim = Math.max(width, height);
    const low = this.flashEnabled ? this.envelope.display[0] ?? 0 : 0;
    const mid = this.flashEnabled ? this.envelope.display[1] ?? 0 : 0;
    const highMid = this.flashEnabled ? this.envelope.display[2] ?? 0 : 0;
    const high = this.flashEnabled ? this.envelope.display[3] ?? 0 : 0;
    const highFlash = Math.min(1, high * 0.8 + highMid * 0.35);
    const white: Rgb = { r: 255, g: 255, b: 255 };

    for (let i = 0; i < MAX_ORBS; i++) {
      const orb = this.currentOrbs[i];
      const layout = ORB_LAYOUTS[i];
      if (!orb || !layout || orb.alpha <= 0.004) continue;

      let cxRatio = layout.x;
      let cyRatio = layout.y;
      let radiusScale = layout.radius;
      let orbAlpha = orb.alpha;
      let orbColor = orb.color;

      // Ambilight directional sway: each edge stays on its side of the album cover
      if (layout.role === "bass") {
        const amp = 0.024 + low * 0.048;
        cxRatio += Math.cos(this.bassPhase * layout.freqX + layout.phaseOffset) * amp;
        cyRatio += Math.sin(this.bassPhase * layout.freqY + layout.phaseOffset) * amp;
        radiusScale += low * 0.12;
        orbAlpha = Math.min(0.46, orbAlpha + low * 0.1);
      } else if (layout.role === "mid") {
        const amp = 0.022 + low * 0.035;
        cxRatio += Math.sin(this.driftPhase * layout.freqX + layout.phaseOffset) * amp;
        cyRatio += Math.cos(this.driftPhase * layout.freqY + layout.phaseOffset) * amp;
        radiusScale += (low * 0.4 + mid * 0.6) * 0.09;
        orbAlpha = Math.min(0.42, orbAlpha + mid * 0.08);
      } else if (layout.role === "high") {
        const amp = 0.026;
        cxRatio += Math.cos(this.driftPhase * layout.freqX + layout.phaseOffset) * amp;
        cyRatio += Math.sin(this.driftPhase * layout.freqY + layout.phaseOffset) * amp;
        radiusScale += highFlash * 0.12;
        orbAlpha = Math.min(0.4, orbAlpha + highFlash * 0.12);
        orbColor = mixRgb(orbColor, white, highFlash * 0.1);
      } else {
        radiusScale += low * 0.1;
        orbAlpha = Math.min(0.32, orbAlpha + (low * 0.5 + highFlash * 0.5) * 0.08);
      }

      const cx = width * cxRatio;
      const cy = height * cyRatio;
      const radius = maxDim * radiusScale;

      const gradient = ctx.createRadialGradient(cx, cy, 0, cx, cy, radius);
      gradient.addColorStop(0, rgbToRgba(orbColor, orbAlpha));
      gradient.addColorStop(0.5, rgbToRgba(orbColor, orbAlpha * 0.44));
      gradient.addColorStop(1, rgbToRgba(orbColor, 0));
      ctx.fillStyle = gradient;
      /* Outside the radius the transparent source is a no-op for screen blending.
      Round outward to avoid clipping pixels at a fractional gradient boundary. */
      const left = Math.max(0, Math.floor(cx - radius));
      const top = Math.max(0, Math.floor(cy - radius));
      const right = Math.min(width, Math.ceil(cx + radius));
      const bottom = Math.min(height, Math.ceil(cy + radius));
      if (right > left && bottom > top) {
        ctx.fillRect(left, top, right - left, bottom - top);
      }
    }
  }
}

if (!customElements.get("gradient-canvas")) {
  customElements.define("gradient-canvas", GradientCanvas);
}
