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
  setState(state: "liked" | "disliked" | "none"): void {
    const liked = state === "liked";
    const disliked = state === "disliked";
    if (this.hasAttribute("liked") === liked && this.hasAttribute("disliked") === disliked) return;
    this.toggleAttribute("liked", liked);
    this.toggleAttribute("disliked", disliked);
    this.dispatchEvent(new Event("change"));
  }

  setLiked(liked: boolean): void {
    if (liked) this.setState("liked");
    else if (this.hasAttribute("liked")) this.setState("none");
  }

  setDisliked(disliked: boolean): void {
    if (disliked) this.setState("disliked");
    else if (this.hasAttribute("disliked")) this.setState("none");
  }
}

export class FeedbackRevisions {
  private readonly revisions = new Map<string, number>();
  private readonly pending = new Map<string, Promise<void>>();

  advance(trackId: string): number {
    const revision = (this.revisions.get(trackId) ?? 0) + 1;
    this.revisions.set(trackId, revision);
    return revision;
  }

  isCurrent(trackId: string, revision: number): boolean {
    return this.revisions.get(trackId) === revision;
  }

  submit<T>(trackId: string, operation: () => Promise<T>): Promise<T> {
    const previous = this.pending.get(trackId) ?? Promise.resolve();
    const result = previous.then(operation);
    const settled = result.then(
      () => undefined,
      () => undefined,
    );
    this.pending.set(trackId, settled);
    void settled.then(() => {
      if (this.pending.get(trackId) === settled) this.pending.delete(trackId);
    });
    return result;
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
