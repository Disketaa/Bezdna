import type { Track } from "./ipc";
import { PlaybackControlState } from "./playback-controls";

const QUEUE_HIDDEN_KEY = "bezdna:queueHidden";
const DEFAULT_VISIBLE_QUEUE_CARDS = 6;

export class DiveState extends PlaybackControlState {
  tracks: Track[] = [];
  activeIndex = -1;
  previousIndex = -1;
  diveEntryIds: Array<string | null> = [];
  positionMs = 0;
  loading = false;
  playing = false;
  hidden = false;
  private expanded = false;
  private queueOnly = false;
  private temporaryHidden: boolean | null = null;
  private userHidden = this.loadHidden();

  private loadHidden(): boolean {
    try {
      return localStorage.getItem(QUEUE_HIDDEN_KEY) === "1";
    } catch {
      return false;
    }
  }

  setQueue(
    tracks: Track[],
    activeIndex: number,
    previousIndex: number,
    ids: Array<string | null>,
  ): void {
    if (
      activeIndex !== this.activeIndex ||
      tracks[activeIndex]?.id !== this.tracks[this.activeIndex]?.id
    ) {
      this.positionMs = 0;
    }
    this.tracks = tracks;
    this.activeIndex = activeIndex;
    this.previousIndex = previousIndex;
    this.diveEntryIds = ids;
  }

  setDiveLoading(loading: boolean): void {
    this.loading = loading;
  }

  setPosition(positionMs: number): void {
    this.positionMs = Number.isFinite(positionMs) ? Math.max(0, positionMs) : 0;
  }

  setPlaying(playing: boolean): void {
    this.playing = playing;
  }

  setQueueOnly(queueOnly: boolean): void {
    if (this.queueOnly === queueOnly) return;
    this.queueOnly = queueOnly;
    this.temporaryHidden = queueOnly ? true : null;
    this.expanded = false;
  }

  private setHidden(hidden: boolean): void {
    if (this.queueOnly) {
      this.temporaryHidden = hidden;
    } else {
      this.userHidden = hidden;
      try {
        localStorage.setItem(QUEUE_HIDDEN_KEY, hidden ? "1" : "0");
      } catch {
        // Ignore storage failures.
      }
    }
  }

  toggleQueueHidden(): boolean {
    if (!this.tracks.length) return false;
    const hidden = !(this.temporaryHidden ?? this.userHidden);
    this.setHidden(hidden);
    if (hidden) this.expanded = false;
    return true;
  }

  toggleQueue(): boolean {
    if (!this.tracks.length) return false;
    if (this.temporaryHidden ?? this.userHidden) {
      this.setHidden(false);
      return true;
    }
    if (
      !this.expanded &&
      this.tracks.length + Number(this.loading) <= DEFAULT_VISIBLE_QUEUE_CARDS
    ) {
      return this.toggleQueueHidden();
    }
    this.expanded = !this.expanded;
    return true;
  }

  get isQueueExpanded(): boolean {
    return this.expanded && !this.hidden;
  }

  showQueueNotification(message: string, icon: string): void {
    this.dispatchEvent(new CustomEvent("queue-notification", { detail: { message, icon } }));
  }

  notifyTracksAdded(count: number): void {
    this.dispatchEvent(new CustomEvent("queue-tracks-added", { detail: { count } }));
  }

  notifyTracksRemoved(count = 1): void {
    this.dispatchEvent(new CustomEvent("queue-tracks-removed", { detail: { count } }));
  }

  notifySeek(deltaMs: number, positionMs: number): void {
    this.dispatchEvent(new CustomEvent("queue-seek", { detail: { deltaMs, positionMs } }));
  }
}
