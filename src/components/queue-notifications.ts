import { t, trackCount } from "../core/i18n";

export type QueueNotificationIcon =
  | "shuffle"
  | "play"
  | "pause"
  | "trash"
  | "repeat"
  | "send"
  | "volume"
  | "volume_mute"
  | "skip_previous"
  | "skip_next"
  | "broken_heart"
  | "broken_heart_filled"
  | "heart"
  | "heart_filled"
  | "profile"
  | "dive_off"
  | "dive_on";

export interface QueueNotificationHost {
  getHeader: () => HTMLElement | null;
  isQueueHidden: () => boolean;
  isEmptyQueue: () => boolean;
  onEmptyQueueSync: () => void;
  prefersReducedMotion: () => boolean;
}

export class QueueNotificationController {
  private notificationTimer: number | null = null;
  private swapTimer: number | null = null;
  private pending: { message: string; icon: QueueNotificationIcon } | null = null;
  private total: { kind: "added" | "removed" | "seek"; value: number } | null = null;
  private readonly host: QueueNotificationHost;

  constructor(host: QueueNotificationHost) {
    this.host = host;
  }

  isActive(): boolean {
    return this.notificationTimer !== null;
  }

  dispose(): void {
    if (this.notificationTimer !== null) {
      window.clearTimeout(this.notificationTimer);
      this.notificationTimer = null;
    }
    if (this.swapTimer !== null) {
      window.clearTimeout(this.swapTimer);
      this.swapTimer = null;
    }
    this.pending = null;
    this.total = null;
  }

  show(message: string, icon: QueueNotificationIcon): void {
    const header = this.host.getHeader();
    if (!header) return;
    this.total = null;
    const summary = header.querySelector<HTMLElement>(".dive__queue-summary");
    const notification = header.querySelector<HTMLElement>(".dive__queue-notification");
    if (!summary || !notification) return;
    if (this.notificationTimer !== null) window.clearTimeout(this.notificationTimer);
    const changed =
      notification.textContent !== message || summary.dataset.notificationIcon !== icon;
    const updatingVolume = icon === "volume" && summary.dataset.notificationIcon === icon;
    if (this.swapTimer !== null) {
      this.pending = { message, icon };
    } else if (
      changed &&
      summary.classList.contains("dive__queue-summary--notifying") &&
      !updatingVolume
    ) {
      this.pending = { message, icon };
      summary.classList.add("dive__queue-summary--switching");
      this.swapTimer = window.setTimeout(
        () => {
          const pending = this.pending;
          this.pending = null;
          this.swapTimer = null;
          if (pending) {
            notification.textContent = pending.message;
            summary.dataset.notificationIcon = pending.icon;
          }
          summary.classList.remove("dive__queue-summary--switching");
        },
        this.host.prefersReducedMotion() ? 0 : 200,
      );
    } else {
      if (notification.textContent !== message) notification.textContent = message;
      summary.dataset.notificationIcon = icon;
    }
    const wasHidden = this.host.isQueueHidden();
    this.notificationTimer = window.setTimeout(() => {
      summary.classList.remove("dive__queue-summary--notifying");
      this.notificationTimer = window.setTimeout(() => {
        this.notificationTimer = null;
        this.total = null;
        notification.textContent = "";
        if (this.host.isEmptyQueue()) this.host.onEmptyQueueSync();
      }, 200);
    }, 3000);
    if (this.host.isEmptyQueue()) this.host.onEmptyQueueSync();
    if (wasHidden) {
      void summary.offsetWidth;
      requestAnimationFrame(() => {
        if (this.notificationTimer !== null)
          summary.classList.add("dive__queue-summary--notifying");
      });
    } else {
      summary.classList.add("dive__queue-summary--notifying");
    }
  }

  notifyAdded(count: number): void {
    this.accumulate("added", count);
  }

  notifyRemoved(count = 1): void {
    this.accumulate("removed", count);
  }

  notifySeek(deltaMs: number, positionMs: number): void {
    if (Math.abs(deltaMs) < 500) return;
    this.accumulate("seek", deltaMs, positionMs);
  }

  private accumulate(kind: "added" | "removed" | "seek", value: number, positionMs = 0): void {
    const nextTotal = (this.total?.kind === kind ? this.total.value : 0) + value;
    if (kind === "added") {
      this.show(`+${trackCount(nextTotal)}`, "send");
    } else if (kind === "removed") {
      this.show(`-${trackCount(nextTotal)}`, "trash");
    } else {
      const seconds = Math.round(Math.abs(nextTotal) / 1000);
      const position = Math.floor(Math.max(0, positionMs) / 1000);
      const time = `${Math.floor(position / 60)}:${String(position % 60).padStart(2, "0")}`;
      this.show(
        `${t("seekOffset", { value: `${nextTotal < 0 ? "-" : "+"}${seconds}` })} • ${time}`,
        nextTotal < 0 ? "skip_previous" : "skip_next",
      );
    }
    this.total = { kind, value: nextTotal };
  }
}
