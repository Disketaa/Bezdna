import {
  extractPaletteFromImageData,
  mixRgb,
  rgbToRgba,
  type CoverPalette,
  type Rgb,
} from "../core/averagecolor";
import type { AudioPeaks } from "../core/ipc";
import { isVisualVisible } from "../core/visual-visibility";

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

interface BandEnvelopeConfig {
  attackTau: number;
  fastDecayTau: number;
  slowDecayTau: number;
  minInterval: number;
  maxInterval: number;
}

const MAX_ORBS = 7;
const BASE_DARK_RGB: Rgb = { r: 14, g: 15, b: 24 };
const DEFAULT_BASE_COLOR: Rgb = { r: 18, g: 19, b: 31 };
const BRIGHTNESS_SCALE = 0.74;

const GRADIENT_ENVELOPE: readonly [
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
] = [
  { attackTau: 0.028, fastDecayTau: 0.1, slowDecayTau: 0.44, minInterval: 0.1, maxInterval: 0.55 },
  { attackTau: 0.028, fastDecayTau: 0.1, slowDecayTau: 0.4, minInterval: 0.1, maxInterval: 0.55 },
  { attackTau: 0.014, fastDecayTau: 0.08, slowDecayTau: 0.36, minInterval: 0.09, maxInterval: 0.5 },
  {
    attackTau: 0.014,
    fastDecayTau: 0.075,
    slowDecayTau: 0.34,
    minInterval: 0.09,
    maxInterval: 0.5,
  },
];

// Matches averagecolor.extractEdgeColors sectors (0 deg = Right, +60 deg clockwise) + center aura.
const ORB_LAYOUTS: readonly [
  OrbLayout,
  OrbLayout,
  OrbLayout,
  OrbLayout,
  OrbLayout,
  OrbLayout,
  OrbLayout,
] = [
  { x: 0.84, y: 0.5, radius: 0.58, freqX: 0.8, freqY: 1.0, phaseOffset: 0.0, role: "mid" },
  { x: 0.78, y: 0.82, radius: 0.62, freqX: 1.0, freqY: 0.85, phaseOffset: 1.1, role: "bass" },
  { x: 0.22, y: 0.82, radius: 0.6, freqX: 0.9, freqY: 1.05, phaseOffset: 2.2, role: "bass" },
  { x: 0.16, y: 0.5, radius: 0.58, freqX: 0.85, freqY: 0.95, phaseOffset: 3.3, role: "mid" },
  { x: 0.22, y: 0.18, radius: 0.6, freqX: 1.05, freqY: 0.8, phaseOffset: 4.4, role: "high" },
  { x: 0.78, y: 0.18, radius: 0.6, freqX: 0.95, freqY: 1.1, phaseOffset: 5.5, role: "high" },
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

class AdaptivePeakEnvelope {
  readonly target: [number, number, number, number] = [0, 0, 0, 0];
  readonly display: [number, number, number, number] = [0, 0, 0, 0];
  private readonly sincePeak: [number, number, number, number] = [1, 1, 1, 1];
  private readonly interval: [number, number, number, number] = [0.35, 0.35, 0.35, 0.35];

  setTargets(peaks: AudioPeaks): boolean {
    let active = false;
    for (let i = 0; i < 4; i += 1) {
      const normalized = Math.max(0, Math.min(1, (peaks[i] ?? 0) / 255));
      this.target[i] = normalized;
      if (normalized > 0.003 || (this.display[i] ?? 0) > 0.003) active = true;
    }
    return active;
  }

  clearTargets(): void {
    this.target[0] = 0;
    this.target[1] = 0;
    this.target[2] = 0;
    this.target[3] = 0;
  }

  hasEnergy(): boolean {
    for (let i = 0; i < 4; i += 1) {
      if ((this.target[i] ?? 0) > 0.003 || (this.display[i] ?? 0) > 0.003) return true;
    }
    return false;
  }

  step(dt: number): boolean {
    let active = false;
    for (let i = 0; i < 4; i += 1) {
      const cfg = GRADIENT_ENVELOPE[i]!;
      const target = this.target[i] ?? 0;
      const current = this.display[i] ?? 0;
      const since = (this.sincePeak[i] ?? 1) + dt;
      this.sincePeak[i] = Math.min(2, since);

      if (target > current + 0.08 && target > 0.16 && since >= 0.045) {
        const clamped = Math.max(cfg.minInterval, Math.min(cfg.maxInterval, since));
        const prevInterval = this.interval[i] ?? 0.35;
        const blend = clamped < prevInterval ? 0.55 : 0.35;
        this.interval[i] = prevInterval + (clamped - prevInterval) * blend;
        this.sincePeak[i] = 0;
      }

      const effInterval = Math.max(
        this.interval[i] ?? 0.35,
        Math.min(cfg.maxInterval, (this.sincePeak[i] ?? 0) * 0.85),
      );
      const densityT = Math.max(
        0,
        Math.min(
          1,
          (effInterval - cfg.minInterval) / Math.max(0.01, cfg.maxInterval - cfg.minInterval),
        ),
      );
      const decayTau = cfg.fastDecayTau + densityT * (cfg.slowDecayTau - cfg.fastDecayTau);
      const coeff =
        target > current ? 1 - Math.exp(-dt / cfg.attackTau) : 1 - Math.exp(-dt / decayTau);
      const next = current + (target - current) * coeff;
      this.display[i] = next < 0.003 && target < 0.003 ? 0 : next;
      if ((this.display[i] ?? 0) > 0 || target > 0.003) active = true;
    }
    return active;
  }
}

function colorBrightness(rgb: Rgb): number {
  return (0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b) / 255;
}

function cloneOrbs(orbs: readonly OrbStop[]): OrbStop[] {
  return orbs.map((orb) => ({ color: { ...orb.color }, alpha: orb.alpha }));
}

function orbsFromPalette(palette: CoverPalette | null): OrbStop[] {
  if (!palette) return cloneOrbs(DEFAULT_ORBS);
  const edges = palette.edges;
  const stops: OrbStop[] = [];
  for (let i = 0; i < 6; i += 1) {
    const edgeColor = edges[i] ?? palette.colors[i % palette.colors.length] ?? palette.dominant;
    const lum = colorBrightness(edgeColor);
    const alpha =
      lum > 0.65
        ? Math.max(0.09, 0.24 - (lum - 0.65) * 0.36)
        : 0.14 + Math.min(1, lum * 1.4) * 0.14;
    stops.push({ color: { ...edgeColor }, alpha });
  }
  const domLum = colorBrightness(palette.dominant);
  stops.push({ color: { ...palette.dominant }, alpha: domLum > 0.65 ? 0.07 : 0.15 });
  return stops;
}

interface OrbLayer {
  root: HTMLDivElement;
  stops: OrbStop[];
}

function createOrbLayer(doc: Document): OrbLayer {
  const root = doc.createElement("div");
  root.className = "artwork-background-layer";
  return { root, stops: cloneOrbs(DEFAULT_ORBS) };
}

function applyLayerPalette(layer: OrbLayer, stops: OrbStop[], baseColor: Rgb): void {
  layer.stops = cloneOrbs(stops);
  layer.root.style.backgroundColor = rgbToRgba(baseColor, 1);
  layer.root.style.backgroundImage = stops
    .map((stop, i) => {
      const r = Math.max(0, Math.min(255, Math.round(stop.color.r)));
      const g = Math.max(0, Math.min(255, Math.round(stop.color.g)));
      const b = Math.max(0, Math.min(255, Math.round(stop.color.b)));
      return `radial-gradient(circle calc(max(100cqw, 100cqh) * var(--orb-${i}-r)) at var(--orb-${i}-x) var(--orb-${i}-y), rgb(${r} ${g} ${b} / var(--orb-${i}-a)) 0%, rgb(${r} ${g} ${b} / calc(var(--orb-${i}-a) * 0.44)) 50%, rgb(${r} ${g} ${b} / 0) 100%)`;
    })
    .join(", ");
}

export function mountArtworkBackground(main: HTMLElement) {
  const doc = main.ownerDocument;
  const view = doc.defaultView!;
  const layer = doc.createElement("div");
  layer.className = "artwork-background";
  layer.setAttribute("aria-hidden", "true");

  let current = createOrbLayer(doc);
  let incoming = createOrbLayer(doc);
  incoming.root.hidden = true;
  applyLayerPalette(current, DEFAULT_ORBS, DEFAULT_BASE_COLOR);
  layer.append(current.root, incoming.root);
  main.prepend(layer);

  const reducedMotion = view.matchMedia("(prefers-reduced-motion: reduce)");
  const envelope = new AdaptivePeakEnvelope();

  let animation: Animation | undefined;
  let pending: { orbs: OrbStop[]; base: Rgb } | undefined;
  let playing = false;
  let rafId = 0;
  let lastTick = 0;
  let lastDraw = 0;
  let driftPhase = 0;
  let bassPhase = 0;
  let disposed = false;

  const updateOrbs = (targetLayer: OrbLayer): void => {
    const low = envelope.display[0] ?? 0;
    const mid = envelope.display[1] ?? 0;
    const highMid = envelope.display[2] ?? 0;
    const high = envelope.display[3] ?? 0;
    const highFlash = Math.min(1, high * 0.8 + highMid * 0.35);

    for (let i = 0; i < MAX_ORBS; i += 1) {
      const stop = targetLayer.stops[i];
      const layout = ORB_LAYOUTS[i];
      if (!stop || !layout) continue;

      let cxRatio = layout.x;
      let cyRatio = layout.y;
      let radiusScale = layout.radius;
      let orbAlpha = stop.alpha;

      if (layout.role === "bass") {
        const amp = 0.024 + low * 0.048;
        cxRatio += Math.cos(bassPhase * layout.freqX + layout.phaseOffset) * amp;
        cyRatio += Math.sin(bassPhase * layout.freqY + layout.phaseOffset) * amp;
        radiusScale += low * 0.12;
        orbAlpha = Math.min(0.46, orbAlpha + low * 0.1);
      } else if (layout.role === "mid") {
        const amp = 0.022 + low * 0.035;
        cxRatio += Math.sin(driftPhase * layout.freqX + layout.phaseOffset) * amp;
        cyRatio += Math.cos(driftPhase * layout.freqY + layout.phaseOffset) * amp;
        radiusScale += (low * 0.4 + mid * 0.6) * 0.09;
        orbAlpha = Math.min(0.42, orbAlpha + mid * 0.08);
      } else if (layout.role === "high") {
        const amp = 0.026;
        cxRatio += Math.cos(driftPhase * layout.freqX + layout.phaseOffset) * amp;
        cyRatio += Math.sin(driftPhase * layout.freqY + layout.phaseOffset) * amp;
        radiusScale += highFlash * 0.12;
        orbAlpha = Math.min(0.4, orbAlpha + highFlash * 0.12);
      } else {
        radiusScale += low * 0.1;
        orbAlpha = Math.min(0.32, orbAlpha + (low * 0.5 + highFlash * 0.5) * 0.08);
      }

      const style = targetLayer.root.style;
      style.setProperty(`--orb-${i}-x`, `${(cxRatio * 100).toFixed(2)}%`);
      style.setProperty(`--orb-${i}-y`, `${(cyRatio * 100).toFixed(2)}%`);
      style.setProperty(`--orb-${i}-r`, radiusScale.toFixed(4));
      style.setProperty(`--orb-${i}-a`, (orbAlpha * BRIGHTNESS_SCALE).toFixed(4));
    }
  };

  const draw = (): void => {
    updateOrbs(current);
    if (!incoming.root.hidden) updateOrbs(incoming);
  };

  const startTransition = (): void => {
    if (animation || !pending) return;
    const next = pending;
    pending = undefined;
    applyLayerPalette(incoming, next.orbs, next.base);
    updateOrbs(incoming);
    layer.append(incoming.root);
    incoming.root.hidden = false;
    incoming.root.setAttribute("data-entering", "");
    animation = incoming.root.getAnimations()[0];
    const finish = (): void => {
      if (disposed) return;
      current.root.hidden = true;
      incoming.root.removeAttribute("data-entering");
      [current, incoming] = [incoming, current];
      animation = undefined;
      startTransition();
    };
    if (animation) void animation.finished.then(finish, finish);
    else finish();
  };

  const tick = (now: number): void => {
    if (disposed || doc.hidden || !isVisualVisible()) {
      rafId = 0;
      return;
    }
    if (now - lastDraw < 33) {
      rafId = view.requestAnimationFrame(tick);
      return;
    }
    lastDraw = now;
    const dt = Math.min(0.05, Math.max(0.001, (now - lastTick) / 1000));
    lastTick = now;

    const activeEnergy = envelope.step(dt);
    const low = envelope.display[0] ?? 0;
    if (playing) {
      driftPhase += dt * (0.28 + low * 0.55);
      bassPhase += dt * (0.42 + low * 1.45);
    }

    draw();

    if (playing || activeEnergy) {
      rafId = view.requestAnimationFrame(tick);
    } else {
      rafId = 0;
    }
  };

  const ensureLoop = (): void => {
    if (disposed || doc.hidden || !isVisualVisible() || rafId) return;
    lastTick = view.performance.now();
    rafId = view.requestAnimationFrame(tick);
  };

  draw();

  return {
    setPlaying(nextPlaying: boolean): void {
      playing = nextPlaying;
      layer.toggleAttribute("data-playing", nextPlaying);
      if (!nextPlaying) envelope.clearTargets();
      if (doc.hidden || !isVisualVisible()) {
        if (rafId) view.cancelAnimationFrame(rafId);
        rafId = 0;
        return;
      }
      if (!reducedMotion.matches && (nextPlaying || envelope.hasEnergy())) {
        ensureLoop();
      }
    },
    setPeaks(peaks: AudioPeaks): void {
      if (reducedMotion.matches) {
        envelope.clearTargets();
        return;
      }
      envelope.setTargets(peaks);
      if (playing || envelope.hasEnergy()) ensureLoop();
    },
    clearPeaks(): void {
      envelope.clearTargets();
      if (!playing) draw();
    },
    setArtwork(data?: Uint8ClampedArray, size = 0): void {
      const palette = data && size > 0 ? extractPaletteFromImageData(data, size, size) : null;
      const orbs = orbsFromPalette(palette);
      const base = palette
        ? mixRgb(BASE_DARK_RGB, palette.accent, 0.06)
        : { ...DEFAULT_BASE_COLOR };

      if (reducedMotion.matches || doc.hidden || !isVisualVisible()) {
        animation?.cancel();
        animation = undefined;
        pending = undefined;
        incoming.root.hidden = true;
        applyLayerPalette(current, orbs, base);
        draw();
        return;
      }

      pending = { orbs, base };
      startTransition();
    },
    dispose(): void {
      disposed = true;
      animation?.cancel();
      if (rafId) view.cancelAnimationFrame(rafId);
      rafId = 0;
      layer.remove();
    },
  };
}
