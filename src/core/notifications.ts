import { t, trackCount } from "./i18n";

export type NotificationTone = "info" | "success" | "warning" | "error";

export interface NotificationPayload {
  message: string;
  icon: string;
  tone?: NotificationTone;
  mergeKey?: string;
  durationMs?: number;
}

export interface NotificationState {
  message: string;
  icon: string;
  tone: NotificationTone;
  visible: boolean;
  switching: boolean;
}

export interface NotificationControllerHost {
  onChange: (state: NotificationState | null) => void;
  prefersReducedMotion?: () => boolean;
}

const DEFAULT_DURATION_MS = 3000;
const ERROR_DURATION_MS = 4500;
const TRANSITION_MS = 200;

export class NotificationController {
  private hideTimer: number | null = null;
  private clearTimer: number | null = null;
  private swapTimer: number | null = null;
  private current: NotificationState | null = null;
  private currentMergeKey: string | undefined;
  private pending: (NotificationPayload & { tone: NotificationTone }) | null = null;
  private total: { kind: "added" | "removed" | "seek"; value: number } | null = null;

  private readonly host: NotificationControllerHost;

  constructor(host: NotificationControllerHost) {
    this.host = host;
  }

  isActive(): boolean {
    return this.hideTimer !== null;
  }

  getState(): NotificationState | null {
    return this.current;
  }

  dispose(): void {
    this.clearTimers();
    this.pending = null;
    this.total = null;
    this.currentMergeKey = undefined;
    if (this.current !== null) {
      this.current = null;
      this.host.onChange(null);
    }
  }

  dismiss(): void {
    this.clearTimers();
    this.pending = null;
    this.total = null;
    this.currentMergeKey = undefined;
    if (!this.current) return;
    this.current = { ...this.current, visible: false, switching: false };
    this.host.onChange(this.current);
    const delay = this.prefersReducedMotion() ? 0 : TRANSITION_MS;
    this.clearTimer = globalThis.setTimeout(() => {
      this.clearTimer = null;
      this.current = null;
      this.host.onChange(null);
    }, delay) as unknown as number;
  }

  show(payload: NotificationPayload): void {
    if (!payload.message) return;
    const tone: NotificationTone = payload.tone ?? "info";
    const normalized = { ...payload, tone };
    this.total = null;

    if (this.clearTimer !== null) {
      globalThis.clearTimeout(this.clearTimer);
      this.clearTimer = null;
    }
    if (this.hideTimer !== null) {
      globalThis.clearTimeout(this.hideTimer);
      this.hideTimer = null;
    }

    if (this.swapTimer !== null) {
      globalThis.clearTimeout(this.swapTimer);
      this.swapTimer = null;
    }

    this.currentMergeKey = normalized.mergeKey;
    this.current = {
      message: normalized.message,
      icon: normalized.icon,
      tone,
      visible: true,
      switching: false,
    };
    this.host.onChange(this.current);

    const duration =
      normalized.durationMs ?? (tone === "error" ? ERROR_DURATION_MS : DEFAULT_DURATION_MS);
    this.hideTimer = globalThis.setTimeout(() => {
      this.hideTimer = null;
      this.dismiss();
    }, duration) as unknown as number;
  }

  notifyAdded(count: number): void {
    if (count <= 0) return;
    this.accumulate("added", count);
  }

  notifyRemoved(count = 1): void {
    if (count <= 0) return;
    this.accumulate("removed", count);
  }

  notifySeek(deltaMs: number, positionMs: number): void {
    if (Math.abs(deltaMs) < 500) return;
    this.accumulate("seek", deltaMs, positionMs);
  }

  private accumulate(kind: "added" | "removed" | "seek", value: number, positionMs = 0): void {
    const nextTotal = (this.total?.kind === kind ? this.total.value : 0) + value;
    if (kind === "added") {
      this.show({
        message: `+${trackCount(nextTotal)}`,
        icon: "send",
        tone: "success",
        mergeKey: "queue-add",
      });
    } else if (kind === "removed") {
      this.show({
        message: `-${trackCount(nextTotal)}`,
        icon: "trash",
        tone: "error",
        mergeKey: "queue-remove",
      });
    } else {
      const seconds = Math.round(Math.abs(nextTotal) / 1000);
      const position = Math.floor(Math.max(0, positionMs) / 1000);
      const time = `${Math.floor(position / 60)}:${String(position % 60).padStart(2, "0")}`;
      this.show({
        message: `${t("seekOffset", { value: `${nextTotal < 0 ? "-" : "+"}${seconds}` })} • ${time}`,
        icon: nextTotal < 0 ? "previous" : "next",
        tone: "info",
        mergeKey: "seek",
      });
    }
    this.total = { kind, value: nextTotal };
  }

  private clearTimers(): void {
    if (this.hideTimer !== null) {
      globalThis.clearTimeout(this.hideTimer);
      this.hideTimer = null;
    }
    if (this.clearTimer !== null) {
      globalThis.clearTimeout(this.clearTimer);
      this.clearTimer = null;
    }
    if (this.swapTimer !== null) {
      globalThis.clearTimeout(this.swapTimer);
      this.swapTimer = null;
    }
  }

  private prefersReducedMotion(): boolean {
    return this.host.prefersReducedMotion?.() ?? false;
  }
}
