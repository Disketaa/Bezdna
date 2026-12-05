import type { AudioPeaks } from "./ipc";
import { isVisualVisible, subscribeVisualVisibility } from "./visual-visibility.ts";

export interface BandEnvelopeConfig {
  attackTau: number;
  fastDecayTau: number;
  slowDecayTau: number;
  minInterval: number;
  maxInterval: number;
}

export type BandEnvelopeConfigs = readonly [
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
  BandEnvelopeConfig,
];

export const DEFAULT_GLOW_ENVELOPE: BandEnvelopeConfigs = [
  { attackTau: 0.022, fastDecayTau: 0.09, slowDecayTau: 0.4, minInterval: 0.1, maxInterval: 0.55 },
  { attackTau: 0.022, fastDecayTau: 0.09, slowDecayTau: 0.38, minInterval: 0.1, maxInterval: 0.55 },
  { attackTau: 0.016, fastDecayTau: 0.08, slowDecayTau: 0.34, minInterval: 0.09, maxInterval: 0.5 },
  {
    attackTau: 0.016,
    fastDecayTau: 0.075,
    slowDecayTau: 0.32,
    minInterval: 0.09,
    maxInterval: 0.5,
  },
];

let mediaWindow: Window | undefined;
let reducedMotionQuery: MediaQueryList;

export function prefersReducedMotion(): boolean {
  if (typeof window === "undefined") return false;
  if (mediaWindow !== window) {
    reducedMotionQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
    mediaWindow = window;
  }
  return reducedMotionQuery.matches;
}

export class AdaptivePeakEnvelope {
  readonly target: [number, number, number, number] = [0, 0, 0, 0];
  readonly display: [number, number, number, number] = [0, 0, 0, 0];
  private readonly sincePeak: [number, number, number, number] = [1, 1, 1, 1];
  private readonly interval: [number, number, number, number] = [0.35, 0.35, 0.35, 0.35];

  setTargets(peaks: AudioPeaks): boolean {
    let active = false;
    for (let i = 0; i < 4; i++) {
      const normalized = Math.max(0, Math.min(1, (peaks[i] ?? 0) / 255));
      this.target[i] = normalized;
      if (normalized > 0.003 || (this.display[i] ?? 0) > 0.003) {
        active = true;
      }
    }
    return active;
  }

  clearTargets(): void {
    this.target[0] = 0;
    this.target[1] = 0;
    this.target[2] = 0;
    this.target[3] = 0;
  }

  reset(): void {
    this.clearTargets();
    for (let i = 0; i < 4; i++) {
      this.display[i] = 0;
      this.sincePeak[i] = 1;
      this.interval[i] = 0.35;
    }
  }

  hasEnergy(): boolean {
    for (let i = 0; i < 4; i++) {
      if ((this.target[i] ?? 0) > 0.003 || (this.display[i] ?? 0) > 0.003) {
        return true;
      }
    }
    return false;
  }

  step(dt: number, configs: BandEnvelopeConfigs): boolean {
    let active = false;

    for (let i = 0; i < 4; i++) {
      const cfg = configs[i]!;
      const target = this.target[i] ?? 0;
      const current = this.display[i] ?? 0;
      const since = (this.sincePeak[i] ?? 1) + dt;
      this.sincePeak[i] = Math.min(2, since);

      // Register new peak onset when target jumps above current after debounce window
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
      if ((this.display[i] ?? 0) > 0 || target > 0.003) {
        active = true;
      }
    }

    return active;
  }
}

export function computeBreathGlow(
  envelope: AdaptivePeakEnvelope,
  phase: number,
  playing: boolean,
): number {
  const bass = envelope.display[0] ?? 0;
  const mid = envelope.display[1] ?? 0;
  const high = ((envelope.display[2] ?? 0) + (envelope.display[3] ?? 0)) * 0.5;
  const peakEnergy = Math.min(1, bass * 0.62 + mid * 0.28 + high * 0.22);
  const breath = playing ? 0.5 + 0.5 * Math.sin(phase) : 0;
  return Math.min(1, peakEnergy * 0.85 + breath * 0.22);
}

export function applyAmbientGlow(
  el: HTMLElement | null,
  glow: number,
  visible: boolean,
  reducedMotion = prefersReducedMotion(),
): void {
  if (!el) return;
  if (!visible) {
    el.style.opacity = "0";
    el.style.transform = "scale(1)";
    return;
  }
  if (reducedMotion) {
    el.style.opacity = "0.55";
    el.style.transform = "scale(1.02)";
    return;
  }
  el.style.opacity = (0.42 + glow * 0.56).toFixed(3);
  el.style.transform = `scale(${(1 + glow * 0.065).toFixed(4)})`;
}

export class GlowEnvelopeLoop {
  private readonly envelope = new AdaptivePeakEnvelope();
  private rafId = 0;
  private lastTick = 0;
  private breathPhase: number;
  private playing = false;
  private enabled = true;
  private unlistenVisibility: (() => void) | undefined;

  constructor(
    private readonly onGlow: (glow: number, reducedMotion: boolean) => void,
    private readonly configs: BandEnvelopeConfigs = DEFAULT_GLOW_ENVELOPE,
    initialPhase = 0,
  ) {
    this.breathPhase = initialPhase;
  }

  setPlaying(playing: boolean): void {
    this.playing = playing;
    this.watchVisibility();
    if (!playing) {
      this.envelope.clearTargets();
    } else if (this.enabled && isVisualVisible() && !prefersReducedMotion() && !this.rafId) {
      this.lastTick = performance.now();
      this.rafId = requestAnimationFrame(this.tick);
    }
    this.emit();
  }

  setPeaks(peaks: AudioPeaks): void {
    if (!this.enabled) return;
    this.watchVisibility();
    if (!isVisualVisible()) return;
    if (prefersReducedMotion()) {
      this.envelope.clearTargets();
      return;
    }
    if ((this.envelope.setTargets(peaks) || this.playing) && !this.rafId) {
      this.lastTick = performance.now();
      this.rafId = requestAnimationFrame(this.tick);
    }
  }

  emit(): void {
    const reduced = !this.enabled || prefersReducedMotion();
    const glow = reduced ? 0 : computeBreathGlow(this.envelope, this.breathPhase, this.playing);
    this.onGlow(glow, reduced);
  }

  reset(): void {
    this.stop();
    this.envelope.reset();
    this.emit();
  }

  stop(): void {
    this.unlistenVisibility?.();
    this.unlistenVisibility = undefined;
    this.cancelFrame();
  }

  setEnabled(enabled: boolean): void {
    if (this.enabled === enabled) return;
    this.enabled = enabled;
    if (!enabled) {
      this.cancelFrame();
      this.envelope.reset();
      this.emit();
    } else {
      this.setPlaying(this.playing);
    }
  }

  private cancelFrame(): void {
    if (this.rafId) {
      cancelAnimationFrame(this.rafId);
      this.rafId = 0;
    }
  }

  private watchVisibility(): void {
    if (this.unlistenVisibility) return;
    this.unlistenVisibility = subscribeVisualVisibility((visible) => {
      if (!visible) {
        this.cancelFrame();
      } else if (
        this.enabled &&
        isVisualVisible() &&
        (this.playing || this.envelope.hasEnergy()) &&
        !prefersReducedMotion() &&
        !this.rafId
      ) {
        this.lastTick = performance.now();
        this.rafId = requestAnimationFrame(this.tick);
      }
    });
  }

  private tick = (now: number): void => {
    if (!isVisualVisible()) {
      this.rafId = 0;
      return;
    }
    const dt = Math.min(0.05, Math.max(0.001, (now - this.lastTick) / 1000));
    this.lastTick = now;

    if (this.playing) {
      this.breathPhase += dt * 1.8;
    }

    const active = this.envelope.step(dt, this.configs);
    this.emit();

    if (active || this.playing) {
      this.rafId = requestAnimationFrame(this.tick);
    } else {
      this.rafId = 0;
    }
  };
}
