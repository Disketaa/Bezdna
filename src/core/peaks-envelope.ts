import type { AudioPeaks } from "./ipc";

export interface BandEnvelopeConfig {
  attackTau: number;
  fastDecayTau: number;
  slowDecayTau: number;
  minInterval: number;
  maxInterval: number;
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

  step(dt: number, configs: readonly [BandEnvelopeConfig, BandEnvelopeConfig, BandEnvelopeConfig, BandEnvelopeConfig]): boolean {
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
        Math.min(1, (effInterval - cfg.minInterval) / Math.max(0.01, cfg.maxInterval - cfg.minInterval)),
      );
      const decayTau = cfg.fastDecayTau + densityT * (cfg.slowDecayTau - cfg.fastDecayTau);

      const coeff =
        target > current
          ? 1 - Math.exp(-dt / cfg.attackTau)
          : 1 - Math.exp(-dt / decayTau);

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
