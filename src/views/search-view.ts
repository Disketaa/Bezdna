import { Component } from "../core/component";
import { listenSearch, player, type SearchAlbum, type SearchArtist, type SearchItem, type Track } from "../core/ipc";
import { getCachedAvatarUrl } from "../core/cover";
import "../components/search-input";
import type { SearchInput } from "../components/search-input";
import "../components/track-list";
import "../components/author-avatar";
import type { TrackList } from "../components/track-list";
import "./search-view.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="search-view reveal-outline">
    <search-input></search-input>
    <div class="search-view__popup" hidden>
      <div class="search-view__results">
        <div class="search-view__status" role="status"></div>
        <div class="search-view__filters" aria-label="Фильтры поиска"></div>
        <div class="search-view__best"></div>
        <track-list class="search-view__popular"></track-list>
        <div class="search-view__track-heading"></div>
        <track-list class="search-view__tracks"></track-list>
        <div class="search-view__catalog"></div>
      </div>
    </div>
  </div>
`;

export class SearchView extends Component {
  private viewEl: HTMLDivElement | null = null;
  private inputEl: SearchInput | null = null;
  private popupEl: HTMLDivElement | null = null;
  private resultsEl: HTMLDivElement | null = null;
  private list: TrackList | null = null;
  private popularList: TrackList | null = null;
  private popular: Track[] = [];
  private requestId = 0;
  private rendered = false;
  private open = false;
  private tracks: Track[] = [];
  private artists: SearchArtist[] = [];
  private albums: SearchAlbum[] = [];
  private best: SearchItem | null = null;
  private filter: "all" | "tracks" | "artists" | "albums" = "all";
  private sourceTracks: Record<string, Track[]> = {};
  private errors: string[] = [];
  private completed = 0;
  private unlisten: (() => void) | null = null;
  private resizeObserver: ResizeObserver | null = null;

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
      this.popularList = this.querySelector<TrackList>(".search-view__popular");
      this.renderFilters();

      this.addEventListener("search", (event) => {
        const detail = (event as CustomEvent<{ query: string }>).detail;
        void this.runSearch(detail.query);
      });

      this.addEventListener("search-input-changed", () => {
        ++this.requestId;
        this.tracks = [];
        this.list?.setTracks([]);
        this.setOpen(false);
        void player.searchStream("", String(this.requestId)).catch(() => {});
      });

      this.inputEl?.addEventListener("focusin", () => {
        if (!this.open && this.tracks.length > 0 && this.inputEl?.getValue().trim()) {
          this.setOpen(true);
        }
      });

      this.addEventListener("keydown", (event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          this.inputEl?.clear();
          this.inputEl?.blur();
        } else if (event.key === "Enter") {
          const track = this.best?.type === "track" ? this.best.value : this.best?.type === "artist" ? this.popular.find((item) => item.playable !== false) : undefined;
          if (track && track.playable !== false) {
            event.preventDefault();
            this.dispatchEvent(new CustomEvent("track-select", { detail: { track }, bubbles: true }));
          }
        }
      });

      if (this.resultsEl && typeof ResizeObserver !== "undefined") {
        this.resizeObserver = new ResizeObserver(() => this.syncScrollbarRadius());
        this.resizeObserver.observe(this.resultsEl);
      }
    }
    document.addEventListener("pointerdown", this.onDocumentPointerDown);
  }

  disconnectedCallback(): void {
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

  getTracks(): Track[] {
    return [...this.popular, ...(this.list?.getTracks() ?? []).filter((track) => !this.popular.some((item) => item.id === track.id))];
  }

  setActiveTrackId(trackId: string | null): void {
    this.list?.setActiveTrackId(trackId);
    this.popularList?.setActiveTrackId(trackId);
  }

  markTrackUnavailable(trackId: string, reason: string): void {
    this.list?.markTrackUnavailable(trackId, reason);
    this.popularList?.markTrackUnavailable(trackId, reason);
  }

  private setOpen(open: boolean): void {
    this.open = open;
    this.viewEl?.classList.toggle("search-view--open", this.open);
    if (this.popupEl) {
      this.popupEl.hidden = !this.open;
      this.syncScrollbarRadius();
    }
  }

  private syncScrollbarRadius(): void {
    if (!this.popupEl || !this.resultsEl || this.popupEl.hidden) {
      this.resultsEl?.classList.remove("search-view__results--scrollable");
      return;
    }
    const hasScrollbar = this.resultsEl.scrollHeight > this.resultsEl.clientHeight;
    this.resultsEl.classList.toggle("search-view__results--scrollable", hasScrollbar);
  }

  private async runSearch(query: string): Promise<void> {
    const requestId = ++this.requestId;
    this.unlisten?.();
    this.unlisten = null;
    if (!query.trim()) {
      this.tracks = [];
      this.list?.setTracks([]);
      this.setOpen(false);
      void player.searchStream("", String(requestId)).catch(() => {});
      return;
    }
    this.sourceTracks = {};
    this.artists = [];
    this.albums = [];
    this.best = null;
    this.popular = [];
    this.renderResults();
    this.errors = [];
    this.completed = 0;
    this.tracks = [];
    this.list?.setTracks([]);
    this.setStatus("Загрузка...");
    this.setOpen(true);
    try {
      const unlisten = await listenSearch((update) => {
        if (requestId !== this.requestId || update.search_id !== String(requestId)) return;
        this.sourceTracks[update.source] = update.items;
        if (update.source === "yandex") {
          this.artists = update.artists;
          this.albums = update.albums;
          this.best = update.best;
          if (update.best?.type === "artist") {
            void player.searchArtistPopular(update.best.value.id).then((tracks) => {
              if (requestId !== this.requestId) return;
              this.popular = tracks;
              this.renderResults();
            }).catch(() => {});
          }
        }
        if (update.error) this.errors.push(update.source === "soundcloud" ? "SoundCloud не ответил" : "Яндекс не ответил");
        this.completed += 1;
        const incoming = [...(this.sourceTracks.yandex ?? []), ...(this.sourceTracks.soundcloud ?? [])];
        const byId = new Map(incoming.map((track) => [track.id, track]));
        const previous = this.tracks.flatMap((track) => {
          const current = byId.get(track.id);
          byId.delete(track.id);
          return current ? [current] : [];
        });
        this.tracks = [...previous, ...byId.values()];
        this.renderResults();
        const status = this.errors.join(" · ") || (this.completed < 2 ? "Загрузка..." : this.tracks.length ? "" : "Ничего не найдено");
        this.setStatus(status);
      });
      if (requestId !== this.requestId) { unlisten(); return; }
      this.unlisten = unlisten;
      await player.searchStream(query, String(requestId));
    } catch (error) {
      if (requestId !== this.requestId) return;
      console.error("search failed", error);
      this.tracks = [];
      this.list?.setTracks([]);
      this.setStatus("Поиск недоступен");
    }
  }

  private setStatus(message: string): void {
    const status = this.querySelector<HTMLElement>(".search-view__status");
    if (status) status.textContent = message;
  }

  private renderFilters(): void {
    const filters = this.querySelector<HTMLElement>(".search-view__filters");
    if (!filters) return;
    filters.replaceChildren();
    for (const [id, label] of [["all", "Все"], ["tracks", "Треки"], ["artists", "Артисты"], ["albums", "Альбомы"]] as const) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = label;
      button.setAttribute("aria-pressed", String(this.filter === id));
      button.addEventListener("click", () => { this.filter = id; this.renderFilters(); this.renderResults(); });
      filters.append(button);
    }
  }

  private renderResults(): void {
    if (this.list) {
      this.list.hidden = this.filter === "artists" || this.filter === "albums";
      this.list.setTracks(this.tracks);
    }
    if (this.popularList) {
      this.popularList.hidden = this.filter !== "all" && this.filter !== "tracks";
      this.popularList.setTracks(this.popular);
    }
    const heading = this.querySelector<HTMLElement>(".search-view__track-heading");
    if (heading) heading.textContent = this.tracks.length ? (this.best?.type === "artist" ? "Треки с таким названием · Трек" : "Треки · Трек") : "";
    const best = this.querySelector<HTMLElement>(".search-view__best");
    if (best) {
      best.replaceChildren();
      if (this.filter === "all" && this.best?.type === "artist") {
        const artist = this.best.value;
        const avatar = this.artistAvatar(artist);
        const label = document.createElement("strong");
        label.textContent = artist.name;
        const badge = document.createElement("small");
        badge.textContent = "Артист";
        const play = document.createElement("button");
        play.type = "button";
        play.textContent = "Играть";
        play.disabled = !this.popular.some((track) => track.playable !== false);
        play.addEventListener("click", () => {
          const track = this.popular.find((item) => item.playable !== false);
          if (track) this.dispatchEvent(new CustomEvent("track-select", { detail: { track }, bubbles: true }));
        });
        const soon = document.createElement("span");
        soon.textContent = "Открыть: скоро";
        best.append(avatar, label, badge, play, soon);
      }
    }
    const catalog = this.querySelector<HTMLElement>(".search-view__catalog");
    if (!catalog) return;
    catalog.replaceChildren();
    const add = (heading: string, labels: string[]): void => {
      if (!labels.length) return;
      const title = document.createElement("strong");
      title.textContent = heading;
      catalog.append(title);
      for (const text of labels) {
        const row = document.createElement("div");
        row.textContent = text;
        catalog.append(row);
      }
    };
    if ((this.filter === "all" || this.filter === "artists") && this.artists.length) {
      const title = document.createElement("strong");
      title.textContent = "Артисты";
      catalog.append(title);
      for (const artist of this.artists) {
        const row = document.createElement("div");
        row.className = "search-view__artist-row";
        const name = document.createElement("span");
        name.textContent = artist.name;
        const badge = document.createElement("small");
        badge.textContent = "Артист";
        row.append(this.artistAvatar(artist), name, badge);
        catalog.append(row);
      }
    }
    if (this.filter === "all" || this.filter === "albums") add("Альбомы", this.albums.map((album) => `${album.title} · ${album.artist}`));
  }

  private artistAvatar(artist: SearchArtist): HTMLElement {
    const avatar = document.createElement("author-avatar");
    avatar.classList.add("search-view__artist-avatar");
    if (artist.image_url) {
      void getCachedAvatarUrl({ id: `ym:artist:${artist.id}`, title: artist.name, artist: artist.name, duration_ms: 0, avatar_url: artist.image_url })
        .then((url) => { if (url) avatar.setAttribute("src", url); });
    }
    return avatar;
  }
}

if (!customElements.get("search-view")) {
  customElements.define("search-view", SearchView);
}
