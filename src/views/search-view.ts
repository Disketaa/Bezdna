import shuffleUrl from "../assets/icons/shuffle.svg?url";
import playUrl from "../assets/icons/play.svg?url";
import pauseUrl from "../assets/icons/pause.svg?url";
import { Component } from "../core/component";
import { t } from "../core/i18n";
import {
  listenSearch,
  player,
  type AudioPeaks,
  type SearchArtist,
  type SearchItem,
  type Track,
} from "../core/ipc";
import { GlowEnvelopeLoop } from "../core/peaks-envelope";
import { syncScrollFade } from "../core/scroll-fade";
import { PauseSpectrum } from "../components/pause-spectrum";
import sendUrl from "../assets/icons/send.svg?url";
import "../styles/reactive-outline.css";
import "../styles/scroll-fade.css";
import { getCachedAvatarUrl } from "../core/cover";
import "../components/search-input";
import type { SearchInput } from "../components/search-input";
import "../components/track-list";
import "../components/author-avatar";
import "../components/icon-button";
import type { TrackList } from "../components/track-list";
import "./search-view.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="search-view">
    <search-input></search-input>
    <div class="search-view__popup" hidden>
      <div class="search-view__results">
        <div class="search-view__history" aria-label="${t("recentSearches")}" hidden></div>
        <div class="search-view__status" role="status"></div>
        <div class="search-view__best"></div>
        <track-list class="search-view__best-track" animated></track-list>
        <track-list class="search-view__popular" animated></track-list>
        <div class="section-divider search-view__track-heading"></div>
        <track-list class="search-view__tracks" animated></track-list>
      </div>
    </div>
  </div>
`;

const ARTIST_PREFERENCES_KEY = "search-artist-preferences";
const SEARCH_HISTORY_KEY = "search-recent-queries";

function loadSearchHistory(): string[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(SEARCH_HISTORY_KEY) ?? "[]");
    return Array.isArray(saved)
      ? saved
          .filter((item): item is string => typeof item === "string" && !!item.trim())
          .slice(0, 3)
      : [];
  } catch {
    return [];
  }
}

function sameTrack(left: Track, right: Track): boolean {
  if (left.id === right.id) return true;
  const normalize = (value: string): string =>
    value.normalize("NFKC").toLowerCase().replace(/ё/g, "е").replace(/\s+/g, " ").trim();
  return (
    left.duration_ms > 0 &&
    right.duration_ms > 0 &&
    Math.abs(left.duration_ms - right.duration_ms) <= 2000 &&
    normalize(left.title) === normalize(right.title) &&
    normalize(left.artist) === normalize(right.artist)
  );
}

function loadArtistPreferences(): { mode: "popular" | "recent"; shuffle: boolean } {
  try {
    const stored = JSON.parse(localStorage.getItem(ARTIST_PREFERENCES_KEY) ?? "null");
    return {
      mode: stored?.mode === "recent" ? "recent" : "popular",
      shuffle: stored?.shuffle === true,
    };
  } catch {
    return { mode: "popular", shuffle: false };
  }
}

export class SearchView extends Component {
  private viewEl: HTMLDivElement | null = null;
  private inputEl: SearchInput | null = null;
  private popupEl: HTMLDivElement | null = null;
  private resultsEl: HTMLDivElement | null = null;
  private list: TrackList | null = null;
  private bestTrackList: TrackList | null = null;
  private popularList: TrackList | null = null;
  private popular: Track[] = [];
  private recent: Track[] = [];
  private artistLoading = { popular: false, recent: false };
  private searchLoading = false;
  private artistPreferences = loadArtistPreferences();
  private artistTrackMode: "popular" | "recent" = this.artistPreferences.mode;
  private artistShuffle = this.artistPreferences.shuffle;
  private requestId = 0;
  private rendered = false;
  private open = false;
  private tracks: Track[] = [];
  private best: SearchItem | null = null;
  private heroArtist: SearchArtist | null = null;
  private activeArtistId: string | null = null;
  private artistPlaying = false;
  private artistPlaybackLoading = false;
  private artistGlow = new GlowEnvelopeLoop((glow, reduced) => {
    const hero = this.querySelector<HTMLElement>(".search-view__artist-hero");
    const strength = reduced ? 30 : 12 + Math.min(1, glow) * 38;
    hero?.style.setProperty("--artist-glow-strength", `${strength}%`);
    hero?.style.setProperty("--artist-inner-strength", `${Math.min(100, strength * 2)}%`);
  });
  private sourceTracks: Record<string, Track[]> = {};
  private completed = 0;
  private yandexResolved = false;
  private renderedHeroKey = "";
  private history = loadSearchHistory();
  private historyIndex = -1;
  private unlisten: (() => void) | null = null;
  private resizeObserver: ResizeObserver | null = null;

  closeSearch(): void {
    this.setOpen(false);
    if (this.contains(document.activeElement)) (document.activeElement as HTMLElement).blur();
  }

  private onDocumentPointerDown = (event: PointerEvent): void => {
    if (!this.open) return;
    if (!this.contains(event.target as Node)) {
      this.setOpen(false);
    }
  };

  protected override render(): void {
    if (!this.rendered) {
      this.rendered = true;
      const fragment = template.content.cloneNode(true) as DocumentFragment;
      this.appendChild(fragment);
      this.viewEl = this.querySelector<HTMLDivElement>(".search-view");
      this.inputEl = this.querySelector<SearchInput>("search-input");
      this.popupEl = this.querySelector<HTMLDivElement>(".search-view__popup");
      this.resultsEl = this.querySelector<HTMLDivElement>(".search-view__results");
      this.list = this.querySelector<TrackList>(".search-view__tracks");
      this.bestTrackList = this.querySelector<TrackList>(".search-view__best-track");
      this.popularList = this.querySelector<TrackList>(".search-view__popular");

      this.addEventListener("search", (event) => {
        const detail = (event as CustomEvent<{ query: string }>).detail;
        void this.runSearch(detail.query);
      });

      this.addEventListener("search-input-changed", () => {
        ++this.requestId;
        this.tracks = [];
        this.best = null;
        this.heroArtist = null;
        this.popular = [];
        this.recent = [];
        this.artistLoading = { popular: false, recent: false };
        this.setStatus("");
        this.list?.clearImmediately();
        this.bestTrackList?.clearImmediately();
        this.popularList?.clearImmediately();
        this.renderBest();
        if (this.inputEl?.getValue().trim()) {
          this.viewEl?.classList.remove("search-view--history");
          const history = this.querySelector<HTMLElement>(".search-view__history");
          if (history) history.hidden = true;
          this.setStatus(t("loading"));
          this.setOpen(true);
        } else {
          this.setOpen(false);
        }
        void player.searchStream("", String(this.requestId)).catch(() => {});
      });

      this.inputEl?.addEventListener("focusin", () => {
        if (!this.inputEl?.getValue().trim()) {
          this.showHistory();
        } else if (!this.open && this.tracks.length > 0) {
          this.setOpen(true);
        }
      });

      this.addEventListener("keydown", (event) => {
        if (
          this.open &&
          this.viewEl?.classList.contains("search-view--history") &&
          this.inputEl?.contains(event.target as Node) &&
          (event.key === "ArrowDown" || event.key === "ArrowUp")
        ) {
          event.preventDefault();
          const direction = event.key === "ArrowDown" ? 1 : -1;
          const index = this.historyIndex === -1 && direction === -1 ? 0 : this.historyIndex;
          this.selectHistory((index + direction + this.history.length) % this.history.length);
        } else if (
          this.open &&
          event.key === "Enter" &&
          this.inputEl?.contains(event.target as Node) &&
          this.viewEl?.classList.contains("search-view--history") &&
          this.historyIndex >= 0
        ) {
          event.preventDefault();
          this.inputEl.setQuery(this.history[this.historyIndex]!);
        } else if (event.key === "Escape") {
          event.preventDefault();
          this.inputEl?.clear();
          this.inputEl?.blur();
          this.setOpen(false);
        } else if (event.key === "Enter" && this.inputEl?.contains(event.target as Node)) {
          if (this.best?.type === "artist") {
            event.preventDefault();
            this.playArtistQueue(this.artistShuffle);
            return;
          }
          const track = this.best?.type === "track" ? this.best.value : undefined;
          if (track && track.playable !== false) {
            event.preventDefault();
            this.dispatchEvent(
              new CustomEvent("track-select", { detail: { track }, bubbles: true }),
            );
          }
        }
      });

      if (this.resultsEl && typeof ResizeObserver !== "undefined") {
        this.resizeObserver = new ResizeObserver(() => {
          this.syncScrollbarRadius();
          this.syncArtistModeLabels();
        });
        this.resizeObserver.observe(this.resultsEl);
      }
      this.resultsEl?.addEventListener("scroll", () => this.syncScrollbarRadius(), {
        passive: true,
      });
    }
    document.addEventListener("pointerdown", this.onDocumentPointerDown);
  }

  disconnectedCallback(): void {
    this.artistGlow.stop();
    document.removeEventListener("pointerdown", this.onDocumentPointerDown);
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
    this.unlisten?.();
    this.unlisten = null;
  }

  focusSearch(): void {
    this.inputEl?.focusAndSelect();
    if (this.tracks.length > 0 && this.inputEl?.getValue().trim()) {
      this.setOpen(true);
    }
  }

  search(query: string): void {
    const trimmed = query.trim();
    if (!trimmed) return;
    this.setOpen(true);
    this.inputEl?.setQuery(trimmed);
  }

  setFlashEnabled(enabled: boolean): void {
    this.artistGlow.setEnabled(enabled);
  }

  private artistQueue(): Track[] {
    return (this.artistTrackMode === "popular" ? this.popular : this.recent).filter(
      (track) => track.playable !== false,
    );
  }

  setActiveTrackId(trackId: string | null): void {
    this.list?.setActiveTrackId(trackId);
    this.bestTrackList?.setActiveTrackId(trackId);
    this.popularList?.setActiveTrackId(trackId);
  }

  setPlaybackState(track: Track | null, playing: boolean, loading = false): void {
    this.activeArtistId = track?.artist_id ?? null;
    this.artistPlaying = playing;
    this.artistPlaybackLoading = loading;
    this.syncArtistPlayback();
  }

  setPeaks(peaks: AudioPeaks): void {
    if (this.open && this.artistPlaying && this.heroArtist?.id === this.activeArtistId) {
      this.artistGlow.setPeaks(
        peaks.map((peak) => Math.sqrt(Math.max(0, Math.min(255, peak)) / 255) * 255) as AudioPeaks,
      );
      this.querySelector<PauseSpectrum>(".search-view__artist-play pause-spectrum")?.setPeaks(
        peaks,
      );
    }
  }

  private syncArtistPlayback(): void {
    const hero = this.querySelector<HTMLElement>(".search-view__artist-hero");
    const button = hero?.querySelector<HTMLElement>(".search-view__artist-play");
    const playing =
      !!this.heroArtist && this.heroArtist.id === this.activeArtistId && this.artistPlaying;
    this.artistGlow.setPlaying(playing && this.open);
    hero?.classList.toggle(
      "search-view__artist-hero--playing",
      !!this.heroArtist &&
        this.heroArtist.id === this.activeArtistId &&
        (playing || this.artistPlaybackLoading),
    );
    hero
      ?.querySelector(".reactive-outline")
      ?.classList.toggle(
        "reactive-outline--playing",
        playing ||
          (this.artistPlaybackLoading &&
            !!this.heroArtist &&
            this.heroArtist.id === this.activeArtistId),
      );
    hero?.setAttribute(
      "aria-label",
      `${t(playing ? "pause" : "playTracks")}: ${this.heroArtist?.name ?? ""}`,
    );
    button?.setAttribute("icon", playing ? pauseUrl : playUrl);
    button?.setAttribute(
      "label",
      `${t(playing ? "pause" : "play")}: ${this.heroArtist?.name ?? ""}`,
    );
    button?.toggleAttribute("toggled", playing);
    const nativeButton = button?.querySelector<HTMLButtonElement>(".icon-button");
    const spectrum = nativeButton?.querySelector<PauseSpectrum>("pause-spectrum");
    if (playing && nativeButton && !spectrum) {
      const next = document.createElement("pause-spectrum") as PauseSpectrum;
      next.setAttribute("playing", "");
      nativeButton.appendChild(next);
    } else if (!playing) {
      spectrum?.remove();
    }
  }

  private toggleArtistPlayback(): void {
    const isCurrent = this.heroArtist && this.heroArtist.id === this.activeArtistId;
    if (isCurrent && this.artistPlaying) {
      this.dispatchEvent(new CustomEvent("artist-playback-toggle", { bubbles: true }));
    } else {
      this.playArtistQueue(this.artistShuffle);
    }
  }

  markTrackUnavailable(trackId: string, reason: string): void {
    this.list?.markTrackUnavailable(trackId, reason);
    this.bestTrackList?.markTrackUnavailable(trackId, reason);
    this.popularList?.markTrackUnavailable(trackId, reason);
  }

  private setOpen(open: boolean): void {
    this.open = open;
    this.artistGlow.setPlaying(
      open && !!this.heroArtist && this.heroArtist.id === this.activeArtistId && this.artistPlaying,
    );
    if (!open) this.selectHistory(-1);
    this.viewEl?.classList.toggle("search-view--open", this.open);
    this.inputEl?.toggleAttribute("open", this.open);
    if (this.popupEl) {
      this.popupEl.hidden = !this.open;
      this.syncScrollbarRadius();
    }
  }

  private syncScrollbarRadius(): void {
    if (this.resultsEl)
      syncScrollFade(this.resultsEl, Boolean(this.popupEl && !this.popupEl.hidden));
  }

  private async runSearch(query: string): Promise<void> {
    const requestId = ++this.requestId;
    this.unlisten?.();
    this.unlisten = null;
    if (!query.trim()) {
      this.tracks = [];
      this.setStatus("");
      this.list?.clearImmediately();
      this.bestTrackList?.clearImmediately();
      this.popularList?.clearImmediately();
      if (this.inputEl?.contains(document.activeElement)) this.showHistory();
      else this.setOpen(false);
      void player.searchStream("", String(requestId)).catch(() => {});
      return;
    }
    this.viewEl?.classList.remove("search-view--history");
    const history = this.querySelector<HTMLElement>(".search-view__history");
    if (history) history.hidden = true;
    this.sourceTracks = {};
    this.best = null;
    this.heroArtist = null;
    this.popular = [];
    this.recent = [];
    this.artistLoading = { popular: false, recent: false };
    this.tracks = [];
    this.renderResults();
    this.completed = 0;
    this.yandexResolved = false;
    this.setStatus(t("loading"));
    this.setOpen(true);
    try {
      const unlisten = await listenSearch((update) => {
        if (requestId !== this.requestId || update.search_id !== String(requestId)) return;
        this.sourceTracks[update.source] = update.items;
        if (update.source === "yandex") {
          this.yandexResolved = true;
          this.rememberSearch(query);
          this.best = update.best;
          const bestTrack = update.best?.type === "track" ? update.best.value : null;
          this.heroArtist =
            update.best?.type === "artist"
              ? update.best.value
              : bestTrack?.artist_id
                ? (update.artists.find((artist) => artist.id === bestTrack.artist_id) ?? {
                    id: bestTrack.artist_id,
                    name: bestTrack.artist.split(",")[0]?.trim() || bestTrack.artist,
                    image_url: bestTrack.avatar_url ?? null,
                  })
                : null;
          if (this.heroArtist) {
            this.artistLoading = { popular: true, recent: true };
            void player
              .searchArtistPopular(this.heroArtist.id)
              .then((tracks) => {
                if (requestId !== this.requestId) return;
                this.popular = tracks;
              })
              .catch(() => {})
              .finally(() => {
                if (requestId !== this.requestId) return;
                this.artistLoading.popular = false;
                if (this.artistTrackMode === "popular") this.renderResults();
              });
            void player
              .searchArtistRecent(this.heroArtist.id)
              .then((tracks) => {
                if (requestId !== this.requestId) return;
                this.recent = tracks;
              })
              .catch(() => {})
              .finally(() => {
                if (requestId !== this.requestId) return;
                this.artistLoading.recent = false;
                if (this.artistTrackMode === "recent") this.renderResults();
              });
          }
        }
        this.completed += 1;
        if (!this.yandexResolved) return;
        const incoming = [
          ...(this.sourceTracks.yandex ?? []),
          ...(this.sourceTracks.soundcloud ?? []),
        ];
        const byId = new Map(incoming.map((track) => [track.id, track]));
        const previous = this.tracks.flatMap((track) => {
          const current = byId.get(track.id);
          byId.delete(track.id);
          return current ? [current] : [];
        });
        this.tracks = [...previous, ...byId.values()].slice(0, 10);
        this.renderResults();
        const hasResults = this.tracks.length > 0 || this.heroArtist !== null;
        this.setStatus(hasResults ? "" : t(this.completed < 2 ? "loading" : "notFound"));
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
      this.list?.setTracks([]);
      this.setStatus(t("searchUnavailable"));
    }
  }

  private setStatus(message: string): void {
    const status = this.querySelector<HTMLElement>(".search-view__status");
    if (status) status.textContent = message === t("loading") ? "" : message;
    this.searchLoading = message === t("loading");
    this.syncLoading();
  }

  private rememberSearch(query: string): void {
    const trimmed = query.trim().replace(/\s+/g, " ");
    if (!trimmed) return;
    const key = trimmed.toLocaleLowerCase();
    this.history = [
      trimmed,
      ...this.history.filter((item) => item.toLocaleLowerCase() !== key),
    ].slice(0, 3);
    this.saveHistory();
  }

  private saveHistory(): void {
    try {
      localStorage.setItem(SEARCH_HISTORY_KEY, JSON.stringify(this.history));
    } catch {
      // Keep history for this session if persistence fails.
    }
  }

  private showHistory(): void {
    const container = this.querySelector<HTMLElement>(".search-view__history");
    if (!container) return;
    this.historyIndex = -1;
    container.replaceChildren();
    for (const [index, query] of this.history.entries()) {
      const row = document.createElement("div");
      row.className = "search-view__history-row";
      row.addEventListener("pointermove", () => this.selectHistory(index));
      row.addEventListener("pointerleave", () => this.selectHistory(-1));
      const select = document.createElement("button");
      select.type = "button";
      select.className = "search-view__history-query";
      select.textContent = query;
      select.addEventListener("click", () => this.inputEl?.setQuery(query));
      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "search-view__history-remove";
      const removeLabel = t("removeQuery", { name: query });
      remove.setAttribute("aria-label", removeLabel);
      remove.dataset.tooltip = t("removeQueryTooltip");
      remove.innerHTML =
        '<svg viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M4 4L12 12M12 4L4 12" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /></svg>';
      remove.addEventListener("click", () => {
        this.history = this.history.filter((item) => item !== query);
        this.saveHistory();
        this.showHistory();
        if (!this.history.length) this.inputEl?.focus();
      });
      row.append(select, remove);
      container.append(row);
    }
    container.hidden = this.history.length === 0;
    this.viewEl?.classList.toggle("search-view--history", this.history.length > 0);
    this.setOpen(this.history.length > 0);
  }

  private selectHistory(index: number): void {
    this.historyIndex = index;
    this.querySelectorAll<HTMLElement>(".search-view__history-row").forEach((row, rowIndex) => {
      row.classList.toggle("search-view__history-row--selected", rowIndex === index);
    });
  }

  private syncLoading(): void {
    const loading =
      this.searchLoading || (!!this.heroArtist && this.artistLoading[this.artistTrackMode]);
    this.viewEl?.classList.toggle("search-view--loading", loading);
    this.viewEl?.setAttribute("aria-busy", String(loading));
  }

  private renderResults(): void {
    const bestTrack = this.best?.type === "track" ? this.best.value : null;
    const loadingArtist = !!this.heroArtist && this.artistLoading[this.artistTrackMode];
    this.syncLoading();
    this.bestTrackList?.setTracks(bestTrack ? [bestTrack] : []);
    const artistTracks = (this.heroArtist ? this.artistQueue() : this.popular)
      .filter((track) => !bestTrack || !sameTrack(track, bestTrack))
      .slice(0, 10);
    const visibleTracks: Track[] = [];
    for (const track of this.tracks) {
      if (bestTrack && sameTrack(track, bestTrack)) continue;
      if (artistTracks.some((item) => sameTrack(item, track))) continue;
      if (!visibleTracks.some((item) => sameTrack(item, track))) visibleTracks.push(track);
    }
    if (this.list) {
      this.list.hidden = loadingArtist;
      this.list.setTracks(visibleTracks);
    }
    if (this.popularList) {
      this.popularList.setTracks(artistTracks);
    }
    const heading = this.querySelector<HTMLElement>(".search-view__track-heading");
    if (heading)
      heading.textContent =
        !loadingArtist && visibleTracks.length && this.heroArtist ? t("byTitle") : "";
    this.renderBest();
    const enqueueButton = this.querySelector<HTMLButtonElement>(
      ".search-view__artist-enqueue .icon-button",
    );
    if (enqueueButton) enqueueButton.disabled = loadingArtist || this.artistQueue().length === 0;
    requestAnimationFrame(() => this.syncScrollbarRadius());
  }

  private renderBest(): void {
    const best = this.querySelector<HTMLElement>(".search-view__best");
    if (!best) return;
    const key = this.heroArtist
      ? `${this.heroArtist.id}:${this.artistTrackMode}:${this.artistShuffle}`
      : "";
    if (key === this.renderedHeroKey && (key === "" || best.firstElementChild)) return;
    this.renderedHeroKey = key;
    best.replaceChildren();
    if (!this.heroArtist) {
      return;
    }
    const artist = this.heroArtist;
    const hero = document.createElement("section");
    hero.className = "search-view__artist-hero";
    hero.tabIndex = 0;
    hero.setAttribute("role", "button");
    hero.setAttribute("aria-label", `${t("playTracks")}: ${artist.name}`);
    hero.addEventListener("click", (event) => {
      if ((event.target as Element).closest("button, icon-button")) return;
      if (event.altKey) {
        this.enqueueArtistQueue();
        return;
      }
      this.toggleArtistPlayback();
    });
    hero.addEventListener("keydown", (event) => {
      if (event.target !== hero || (event.key !== "Enter" && event.key !== " ")) return;
      event.preventDefault();
      event.stopPropagation();
      this.toggleArtistPlayback();
    });
    const reveal = document.createElement("span");
    reveal.className = "search-view__artist-reveal reveal-outline";
    reveal.setAttribute("aria-hidden", "true");
    const ring = document.createElement("span");
    ring.className = "reactive-outline";
    ring.setAttribute("aria-hidden", "true");
    const heroImage = this.artistAvatar(artist);
    const label = document.createElement("strong");
    label.className = "search-view__best-name";
    label.textContent = artist.name;
    const identity = document.createElement("div");
    identity.className = "search-view__artist-identity";
    const toolbar = document.createElement("div");
    toolbar.className = "search-view__artist-toolbar";
    const mode = document.createElement("div");
    mode.className = "search-view__artist-modes";
    for (const [id, text, shortText] of [
      ["popular", t("topTracks"), t("topTracksShort")],
      ["recent", t("recentTracks"), t("recentTracksShort")],
    ] as const) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "search-view__filter";
      button.textContent = text;
      button.dataset.fullText = text;
      button.dataset.shortText = shortText;
      button.setAttribute("aria-pressed", String(this.artistTrackMode === id));
      button.addEventListener("click", () => {
        this.artistTrackMode = id;
        this.saveArtistPreferences();
        this.renderResults();
      });
      mode.append(button);
    }
    const play = document.createElement("icon-button");
    play.className = "search-view__artist-play";
    play.addEventListener("click", () => this.toggleArtistPlayback());
    const shuffle = document.createElement("icon-button");
    shuffle.className = "search-view__artist-shuffle";
    shuffle.setAttribute("ghost", "");
    shuffle.setAttribute("icon", shuffleUrl);
    shuffle.setAttribute("label", t("shuffleTracks"));
    shuffle.setAttribute("label-active", t("disableShuffle"));
    shuffle.toggleAttribute("toggled", this.artistShuffle);
    shuffle.addEventListener("click", () => {
      this.artistShuffle = !this.artistShuffle;
      shuffle.toggleAttribute("toggled", this.artistShuffle);
      this.saveArtistPreferences();
    });
    const enqueue = document.createElement("icon-button");
    enqueue.className = "search-view__artist-enqueue";
    enqueue.setAttribute("ghost", "");
    enqueue.setAttribute("icon", sendUrl);
    enqueue.setAttribute("label", t("addTracks"));
    enqueue.addEventListener("click", () => this.enqueueArtistQueue());
    mode.append(shuffle, enqueue);
    identity.append(label, mode);
    toolbar.append(play);
    hero.append(ring, reveal, heroImage, identity, toolbar);
    best.append(hero);
    this.syncArtistPlayback();
  }

  private playArtistQueue(shuffle: boolean): void {
    const queue = this.selectedArtistQueue(shuffle);
    const track = queue[0];
    if (track)
      this.dispatchEvent(
        new CustomEvent("track-select", { detail: { track, queue }, bubbles: true }),
      );
  }

  private selectedArtistQueue(shuffle: boolean): Track[] {
    const queue = [...this.artistQueue()];
    if (shuffle) {
      for (let i = queue.length - 1; i > 0; i -= 1) {
        const j = Math.floor(Math.random() * (i + 1));
        [queue[i], queue[j]] = [queue[j]!, queue[i]!];
      }
    }
    return queue;
    const hero = this.querySelector<HTMLElement>(".search-view__artist-hero");
    if (hero) requestAnimationFrame(() => this.syncArtistModeLabels());
  }

  private syncArtistModeLabels(): void {
    const hero = this.querySelector<HTMLElement>(".search-view__artist-hero");
    if (!hero) return;
    const buttons = Array.from(
      hero.querySelectorAll<HTMLButtonElement>(".search-view__artist-modes .search-view__filter"),
    );
    if (buttons.length < 2) return;
    for (const button of buttons) {
      if (button.dataset.fullText) button.textContent = button.dataset.fullText;
    }
    const mode = hero.querySelector<HTMLElement>(".search-view__artist-modes");
    const nameEl = hero.querySelector<HTMLElement>(".search-view__best-name");
    const overflow =
      Boolean(mode && mode.scrollWidth > mode.clientWidth + 1) ||
      Boolean(nameEl && nameEl.scrollWidth > nameEl.clientWidth + 1);
    if (overflow) {
      for (const button of buttons) {
        if (button.dataset.shortText) button.textContent = button.dataset.shortText;
      }
    }
  }

  private enqueueArtistQueue(): void {
    if (this.artistLoading[this.artistTrackMode]) return;
    const tracks = this.artistQueue();
    if (!tracks.length) return;
    const added = this.dispatchEvent(
      new CustomEvent("track-enqueue", {
        detail: { tracks, shuffle: this.artistShuffle },
        bubbles: true,
        composed: true,
        cancelable: true,
      }),
    );
    this.querySelector(".search-view__artist-enqueue")?.setAttribute(
      "label",
      t(added ? "tracksAdded" : "radioUnavailable"),
    );
  }

  private saveArtistPreferences(): void {
    try {
      localStorage.setItem(
        ARTIST_PREFERENCES_KEY,
        JSON.stringify({ mode: this.artistTrackMode, shuffle: this.artistShuffle }),
      );
    } catch {
      // The current selection remains usable if local storage is unavailable.
    }
  }

  private artistAvatar(artist: SearchArtist): HTMLElement {
    const avatar = document.createElement("author-avatar");
    avatar.classList.add("search-view__artist-avatar");
    {
      void getCachedAvatarUrl({
        id: `ym:artist:${artist.id}`,
        title: artist.name,
        artist: artist.name,
        duration_ms: 0,
        avatar_url: artist.image_url ?? undefined,
        artist_id: artist.id,
      }).then((url) => {
        if (!url) return;
        avatar.setAttribute("src", url);
        avatar
          .closest<HTMLElement>(".search-view__artist-hero")
          ?.style.setProperty("--artist-image", `url("${url}")`);
      });
    }
    return avatar;
  }
}

if (!customElements.get("search-view")) {
  customElements.define("search-view", SearchView);
}
