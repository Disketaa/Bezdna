import { listenSearch, player, type SearchArtist, type SearchItem, type Track } from "./ipc";

const HISTORY_KEY = "search-recent-queries";
const PREFERENCES_KEY = "search-artist-preferences";

export class SearchState extends EventTarget {
  hidden = false;
  tracks: Track[] = [];
  best: SearchItem | null = null;
  heroArtist: SearchArtist | null = null;
  popular: Track[] = [];
  recent: Track[] = [];
  loading = false;
  artistLoading = { popular: false, recent: false };
  activeTrackId: string | null = null;
  playback: { track: Track | null; playing: boolean; loading: boolean } = {
    track: null,
    playing: false,
    loading: false,
  };
  mode: "popular" | "recent" = "popular";
  shuffle = false;
  history: string[] = [];
  private requestId = 0;
  private unlisten: (() => void) | null = null;

  constructor() {
    super();
    try {
      const history: unknown = JSON.parse(localStorage.getItem(HISTORY_KEY) ?? "[]");
      if (Array.isArray(history)) {
        this.history = history
          .filter((item): item is string => typeof item === "string" && !!item.trim())
          .slice(0, 3);
      }
      const prefs = JSON.parse(localStorage.getItem(PREFERENCES_KEY) ?? "null");
      this.mode = prefs?.mode === "recent" ? "recent" : "popular";
      this.shuffle = prefs?.shuffle === true;
    } catch {
      // Storage is optional for search.
    }
  }

  focusSearch(): void {
    this.dispatchEvent(new Event("focus-search"));
  }

  closeSearch(): void {
    this.dispatchEvent(new Event("close-search"));
  }

  setActiveTrackId(id: string | null): void {
    this.activeTrackId = id;
  }

  setPlaybackState(track: Track | null, playing: boolean, loading = false): void {
    this.playback = { track, playing, loading };
  }

  markTrackUnavailable(id: string, reason: string): void {
    for (const track of [...this.tracks, ...this.popular, ...this.recent]) {
      if (track.id === id) {
        track.playable = false;
        track.unavailable_reason = reason;
      }
    }
  }

  setArtistPreferences(mode: "popular" | "recent", shuffle: boolean): void {
    this.mode = mode;
    this.shuffle = shuffle;
    try {
      localStorage.setItem(PREFERENCES_KEY, JSON.stringify({ mode, shuffle }));
    } catch {
      // Keep the selection for this session if persistence fails.
    }
  }

  artistQueue(shuffle = this.shuffle): Track[] {
    const queue = [...this[this.mode]].filter((track) => track.playable !== false);
    if (shuffle) {
      for (let i = queue.length - 1; i > 0; i -= 1) {
        const j = Math.floor(Math.random() * (i + 1));
        [queue[i], queue[j]] = [queue[j]!, queue[i]!];
      }
    }
    return queue;
  }

  playArtistQueue(): void {
    const queue = this.artistQueue();
    const track = queue[0];
    if (track) this.dispatchEvent(new CustomEvent("track-select", { detail: { track, queue } }));
  }

  toggleArtistPlayback(): void {
    if (this.heroArtist?.id === this.playback.track?.artist_id && this.playback.playing) {
      this.dispatchEvent(new Event("artist-playback-toggle"));
    } else {
      this.playArtistQueue();
    }
  }

  enqueueArtistQueue(): boolean {
    if (this.artistLoading[this.mode]) return false;
    const tracks = this.artistQueue(false);
    if (!tracks.length) return false;
    return this.dispatchEvent(
      new CustomEvent("track-enqueue", {
        detail: { tracks, shuffle: this.shuffle },
        cancelable: true,
      }),
    );
  }

  search(query: string): void {
    void this.runSearch(query);
  }

  dispose(): void {
    this.requestId += 1;
    this.unlisten?.();
    this.unlisten = null;
  }

  async runSearch(query: string): Promise<void> {
    const requestId = ++this.requestId;
    this.unlisten?.();
    this.unlisten = null;
    this.tracks = [];
    this.best = null;
    this.heroArtist = null;
    this.popular = [];
    this.recent = [];
    this.artistLoading = { popular: false, recent: false };
    if (!query.trim()) {
      this.loading = false;
      void player.searchStream("", String(requestId)).catch(() => {});
      return;
    }
    this.loading = true;
    const sourceTracks: Record<string, Track[]> = {};
    let completed = 0;
    let yandexResolved = false;
    try {
      const unlisten = await listenSearch((update) => {
        if (requestId !== this.requestId || update.search_id !== String(requestId)) return;
        sourceTracks[update.source] = update.items;
        if (update.source === "yandex") {
          yandexResolved = true;
          this.rememberSearch(query);
          this.best = update.best;
          const track = update.best?.type === "track" ? update.best.value : null;
          this.heroArtist =
            update.best?.type === "artist"
              ? update.best.value
              : track?.artist_id
                ? (update.artists.find((artist) => artist.id === track.artist_id) ?? {
                    id: track.artist_id,
                    name: track.artist.split(",")[0]?.trim() || track.artist,
                    image_url: track.avatar_url ?? null,
                  })
                : null;
          if (this.heroArtist) {
            const artistId = this.heroArtist.id;
            this.artistLoading = { popular: true, recent: true };
            for (const mode of ["popular", "recent"] as const) {
              const request =
                mode === "popular"
                  ? player.searchArtistPopular(artistId)
                  : player.searchArtistRecent(artistId);
              void request
                .then((tracks) => {
                  if (requestId === this.requestId) this[mode] = tracks;
                })
                .catch(() => {})
                .finally(() => {
                  if (requestId === this.requestId) {
                    this.artistLoading[mode] = false;
                    this.dispatchEvent(new Event("search-updated"));
                  }
                });
            }
          }
        }
        completed += 1;
        if (!yandexResolved) return;
        const incoming = [...(sourceTracks.yandex ?? []), ...(sourceTracks.soundcloud ?? [])];
        const byId = new Map(incoming.map((track) => [track.id, track]));
        const previous = this.tracks.flatMap((track) => {
          const current = byId.get(track.id);
          byId.delete(track.id);
          return current ? [current] : [];
        });
        this.tracks = [...previous, ...byId.values()].slice(0, 10);
        this.loading = !this.tracks.length && !this.heroArtist && completed < 2;
        this.dispatchEvent(new Event("search-updated"));
      });
      if (requestId !== this.requestId) {
        unlisten();
        return;
      }
      this.unlisten = unlisten;
      await player.searchStream(query, String(requestId));
    } catch (error) {
      if (requestId !== this.requestId) return;
      console.error("search failed", error);
      this.tracks = [];
      this.loading = false;
      this.dispatchEvent(new Event("search-updated"));
    }
  }

  private rememberSearch(query: string): void {
    const trimmed = query.trim().replace(/\s+/g, " ");
    if (!trimmed) return;
    const key = trimmed.toLocaleLowerCase();
    this.history = [
      trimmed,
      ...this.history.filter((item) => item.toLocaleLowerCase() !== key),
    ].slice(0, 3);
    try {
      localStorage.setItem(HISTORY_KEY, JSON.stringify(this.history));
    } catch {
      // Keep history for this session if persistence fails.
    }
  }
}
