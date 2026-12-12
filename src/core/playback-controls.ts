export class PlaybackControlState extends EventTarget {
  private readonly attributes = new Map<string, string>();

  setAttribute(name: string, value: string): void {
    this.attributes.set(name, value);
  }

  getAttribute(name: string): string | null {
    return this.attributes.get(name) ?? null;
  }

  hasAttribute(name: string): boolean {
    return this.attributes.has(name);
  }

  removeAttribute(name: string): void {
    this.attributes.delete(name);
  }

  toggleAttribute(name: string, force: boolean): void {
    if (force) this.setAttribute(name, "");
    else this.removeAttribute(name);
  }
}

export class TrackFeedbackState extends PlaybackControlState {
  setLiked(liked: boolean): void {
    const previous = this.hasAttribute("liked");
    this.toggleAttribute("liked", liked);
    if (liked) this.setDisliked(false);
    if (previous !== liked) this.dispatchEvent(new Event("change"));
  }

  setDisliked(disliked: boolean): void {
    const previous = this.hasAttribute("disliked");
    this.toggleAttribute("disliked", disliked);
    if (disliked) this.setLiked(false);
    if (previous !== disliked) this.dispatchEvent(new Event("change"));
  }
}

export class VolumeState extends PlaybackControlState {
  private lastNonZero = 0.7;

  override setAttribute(name: string, value: string): void {
    super.setAttribute(name, value);
    if (name === "volume") {
      const volume = Number(value);
      if (Number.isFinite(volume) && volume > 0) this.lastNonZero = Math.min(volume, 1);
    }
  }

  toggleMute(): void {
    let volume = Number(this.getAttribute("volume")) || 0;
    const muted = !(this.hasAttribute("muted") || volume <= 0);
    if (!muted && volume <= 0) {
      volume = this.lastNonZero;
      this.setAttribute("volume", String(volume));
    }
    this.toggleAttribute("muted", muted);
    this.dispatchEvent(
      new CustomEvent("volume-toggle", { detail: { muted, volume: muted ? 0 : volume } }),
    );
  }
}

export function coalesceVolumeRequests(
  send: (value: number) => Promise<void>,
): (value: number) => void {
  let pending = false;
  let queued: number | null = null;
  return (value) => {
    queued = value;
    if (pending) return;
    pending = true;
    const flush = async (): Promise<void> => {
      while (queued !== null) {
        const next = queued;
        queued = null;
        try {
          await send(next);
        } catch (error) {
          console.error("volume update failed", error);
        }
      }
      pending = false;
    };
    void flush();
  };
}
